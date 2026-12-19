use anyhow::Result;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread::{self, ScopedJoinHandle},
};

pub fn join<T>(handle: ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

pub fn map<T: Sync, U: Send>(items: &[T], load: impl Fn(&T) -> Result<U> + Sync) -> Result<Vec<U>> {
    map_with(items, || (), |_, item| load(item))
}

pub fn map_with<T: Sync, S, U: Send>(
    items: &[T],
    init: impl Fn() -> S + Sync,
    load: impl Fn(&mut S, &T) -> Result<U> + Sync,
) -> Result<Vec<U>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let threads = thread::available_parallelism()
        .map_or(4, usize::from)
        .min(items.len());
    let batch = (items.len() / (threads * 8)).clamp(1, 16);
    let next = AtomicUsize::new(0);
    let init = &init;
    let load = &load;
    let next = &next;
    let parts = thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(move || {
                    let mut state = init();
                    let mut local = Vec::new();
                    loop {
                        let start = next.fetch_add(batch, Ordering::Relaxed);
                        if start >= items.len() {
                            break;
                        }
                        let end = (start + batch).min(items.len());
                        for (i, item) in items[start..end].iter().enumerate() {
                            local.push((start + i, load(&mut state, item)?));
                        }
                    }
                    Ok::<_, anyhow::Error>(local)
                })
            })
            .collect();
        handles.into_iter().map(join).collect::<Result<Vec<_>>>()
    })?;
    let mut slots: Vec<Option<U>> = (0..items.len()).map(|_| None).collect();
    for part in parts {
        for (i, value) in part {
            slots[i] = Some(value);
        }
    }
    Ok(slots
        .into_iter()
        .map(|slot| slot.expect("every item was processed"))
        .collect())
}
