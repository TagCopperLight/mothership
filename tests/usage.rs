use super::*;
use crate::support::PLAIN;

#[test]
fn the_help_lists_every_grouped_command_on_its_own_line() {
    let text = text(PLAIN);
    for command in COMMANDS.iter().filter(|command| command.group.is_some()) {
        assert!(
            text.lines().any(|line| {
                line.trim_start().starts_with(command.name) && line.ends_with(command.about)
            }),
            "{}",
            command.name
        );
    }
    assert!(text.lines().all(|line| line.chars().count() <= 80));
}

#[test]
fn a_wrong_use_shows_the_options_the_help_leaves_out() {
    assert_eq!(of("scan"), "sudo mothership scan [--json]");
    assert_eq!(of("review"), "sudo mothership review [--answers <file>]");
    assert_eq!(of("retire"), "sudo mothership retire <host>");
    assert_eq!(of("apply"), "sudo mothership apply");
}

#[test]
fn fish_completes_commands_and_install_values() {
    let fish = fish();
    assert!(fish.contains("-n __fish_use_subcommand -a review -d"));
    assert!(fish.contains("-l layout -x -a 'wipe beside'"));
    assert!(fish.contains("-l fleet -x\n"));
    assert!(fish.contains("-l skip-restore\n"));
    assert!(install(PLAIN).contains("  --skip-restore\n"));
    assert!(fish.contains("-d 'bring in the fleet\\'s changes'"));
}
