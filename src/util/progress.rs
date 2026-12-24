use super::{
    style::{self, Paint, Style},
    time,
};
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME: Duration = Duration::from_millis(100);
const NAME: usize = 14;
const TEXT: usize = NAME + 6;
const TIMES_END: usize = 80;
const TAIL: usize = 8;

struct Open {
    name: String,
    doing: String,
    started: Instant,
    heard: VecDeque<String>,
    drawn: usize,
    style: Style,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open() -> MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Task {
    owns_line: bool,
}

pub fn start(name: impl Into<String>, doing: impl Into<String>) -> Task {
    let mut open = open();
    if let Some(outer) = open.as_mut() {
        outer.doing = doing.into();
        return Task { owns_line: false };
    }
    let style = Style::stdout();
    let task = open.insert(Open {
        name: style::clean(&name.into()),
        doing: doing.into(),
        started: Instant::now(),
        heard: VecDeque::new(),
        drawn: 0,
        style,
    });
    if style.terminal {
        task.draw();
        let started = task.started;
        thread::spawn(move || keep_drawing(started));
    }
    Task { owns_line: true }
}

fn keep_drawing(started: Instant) {
    loop {
        thread::sleep(FRAME);
        match open().as_mut() {
            Some(task) if task.started == started => task.draw(),
            _ => return,
        }
    }
}

pub fn now(doing: &str) {
    match open().as_mut() {
        Some(task) if task.style.terminal => {
            task.doing = doing.to_owned();
            task.draw();
        }
        Some(task) => println!("  {}: {}…", task.name, style::clean(doing)),
        None => println!("{}…", style::capitalize(&style::clean(doing))),
    }
}

pub fn note(text: &str) {
    let mut open = open();
    let style = Style::stdout();
    let line = format!("{}{}", " ".repeat(TEXT), style.paint(text, &[Paint::Dim]));
    match open.as_mut() {
        Some(task) if task.style.terminal => {
            task.erase();
            println!("{line}");
            task.draw();
        }
        _ => println!("{line}"),
    }
}

pub fn hides_output() -> bool {
    open().as_ref().is_some_and(|task| task.style.terminal)
}

pub fn heard(text: &str) {
    if let Some(task) = open().as_mut() {
        for line in text.split(['\n', '\r']) {
            let line = style::clean(line);
            if !line.trim().is_empty() {
                task.heard.push_back(line.trim().to_owned());
            }
        }
        let extra = task.heard.len().saturating_sub(TAIL);
        task.heard.drain(..extra);
    }
}

impl Task {
    pub fn done(self, text: impl AsRef<str>) {
        self.close(|task| task.result(task.style.done(), text.as_ref()));
    }

    pub fn failed(self, text: impl AsRef<str>, why: &str) {
        self.close(|task| task.failure(text.as_ref(), why));
    }

    pub fn clear(self) {
        self.close(|_| String::new());
    }

    fn close(mut self, last: impl FnOnce(&Open) -> String) {
        self.finish(last);
    }

    fn finish(&mut self, last: impl FnOnce(&Open) -> String) {
        if !std::mem::take(&mut self.owns_line) {
            return;
        }
        if let Some(mut task) = open().take() {
            task.erase();
            print!("{}", last(&task));
            drop(io::stdout().flush());
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.finish(|task| task.failure(&task.doing, ""));
    }
}

impl Open {
    fn line(&self, sign: &str, text: &str) -> String {
        let name = style::pad(&self.name, NAME);
        format!("  {sign} {name}  {}", style::clean(text))
    }

    fn timed(&self, line: String, width: usize) -> String {
        let lasted = self.started.elapsed();
        if !self.style.terminal || lasted < Duration::from_secs(1) {
            return line;
        }
        let lasted = time::lasted(lasted);
        let end = TIMES_END.min(width);
        let used = style::visible(&line) + lasted.len();
        let gap = end.saturating_sub(used).max(2);
        let time = self.style.paint(lasted, &[Paint::Dim]);
        format!("{line}{}{time}", " ".repeat(gap))
    }

    fn result(&self, sign: String, text: &str) -> String {
        format!("{}\n", self.timed(self.line(&sign, text), style::width()))
    }

    fn failure(&self, text: &str, why: &str) -> String {
        let mut out = self.result(self.style.failed(), text);
        let heard = self.heard.iter().map(String::as_str);
        let room = style::width().saturating_sub(TEXT);
        for line in heard.chain(why.lines()) {
            let rows = match self.style.terminal {
                true => style::wrap(&style::clean(line), room),
                false => vec![style::clean(line)],
            };
            for row in rows {
                let row = self.style.paint(row, &[Paint::Dim]);
                out.push_str(&format!("{}{row}\n", " ".repeat(TEXT)));
            }
        }
        out
    }

    fn draw(&mut self) {
        let width = style::width();
        let frame = self.started.elapsed().as_millis() / FRAME.as_millis();
        let frame = FRAMES[frame as usize % FRAMES.len()];
        let sign = self.style.paint(frame, &[Paint::Cyan]);
        let doing = style::shorten(&style::clean(&self.doing), width.saturating_sub(TEXT + 10));
        let mut lines = vec![self.timed(self.line(&sign, &doing), width)];
        if let Some(heard) = self.heard.back() {
            let heard = style::shorten(heard, width.saturating_sub(TEXT + 1));
            let heard = self.style.paint(heard, &[Paint::Dim]);
            lines.push(format!("{}{heard}", " ".repeat(TEXT)));
        }
        let mut stdout = io::stdout().lock();
        let up = up(self.drawn);
        drop(writeln!(stdout, "{up}{}", lines.join("\n")));
        self.drawn = lines.len();
    }

    fn erase(&mut self) {
        print!("{}", up(std::mem::take(&mut self.drawn)));
    }
}

fn up(lines: usize) -> String {
    match lines {
        0 => String::new(),
        n => format!("\x1b[{n}A\r\x1b[J"),
    }
}

#[cfg(test)]
#[path = "../../tests/util/progress.rs"]
mod tests;
