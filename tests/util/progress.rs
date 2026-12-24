use super::*;

fn task(terminal: bool, seconds: u64) -> Open {
    Open {
        name: "immich".into(),
        doing: "starting it".into(),
        started: Instant::now() - Duration::from_secs(seconds),
        heard: VecDeque::new(),
        drawn: 0,
        style: Style {
            terminal,
            color: false,
        },
    }
}

#[test]
fn a_result_ends_with_its_time_only_on_a_terminal() {
    let result = |task: Open| task.result(task.style.done(), "updated");
    assert_eq!(result(task(false, 92)), "  ✓ immich          updated\n");
    assert_eq!(result(task(true, 0)), "  ✓ immich          updated\n");
    let timed = result(task(true, 92));
    assert!(timed.ends_with(" 1m 32s\n"), "{timed}");
}

#[test]
fn a_failure_shows_the_last_output_then_the_reason() {
    let mut task = task(false, 0);
    task.heard = ["pulling", "refused"].map(str::to_owned).into();
    assert_eq!(
        task.failure("rolled back", "it crashed"),
        "  ✗ immich          rolled back\n                    pulling\n                    refused\n\
         \x20                   it crashed\n"
    );
}

#[test]
fn redrawing_goes_up_only_over_what_was_drawn() {
    assert_eq!(up(0), "");
    assert_eq!(up(2), "\x1b[2A\r\x1b[J");
}
