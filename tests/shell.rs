use std::collections::HashMap;

use chrono::Local;
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu};
use desktop_manager::shell::{line, parse};
use desktop_manager::state::State;

#[test]
fn history_is_read_as_zsh_writes_it() {
    let file = b": 1798019207:0;git status\n: 1798019352:12;echo a; echo b\nplain line\n\
: 1798019710:0;for x in 1 2; do\\\necho $x\\\ndone\n: 1798019727:0;git status\n: 1:0;echo \x83\xa3\n";
    let commands = parse(file);
    assert_eq!(commands[1], "git status", "the latest first, and each once");
    assert_eq!(commands[2], "for x in 1 2; do\necho $x\ndone");
    assert_eq!(commands[3..], ["plain line", "echo a; echo b"]);
}

fn shell() -> Browser {
    let history = [
        "git push origin master",
        "cargo test",
        "git pull",
        "ssh eos",
    ]
    .map(String::from);
    let mut menu = Browser::new(
        Menu::Main,
        State {
            history: history.into(),
            ..State::default()
        },
        Local::now(),
        HashMap::new(),
    );
    menu.set_room(8);
    menu.type_text("!");
    menu
}

fn shown(menu: &Browser) -> Vec<&str> {
    menu.view().map(|(_, row)| row.label.as_str()).collect()
}

fn fzf() -> bool {
    std::process::Command::new("fzf")
        .arg("--version")
        .output()
        .is_ok()
}

#[test]
fn an_exclamation_mark_turns_the_prompt_into_a_shell() {
    let mut menu = shell();
    assert!(menu.in_shell());
    assert_eq!(
        shown(&menu)[0],
        "git push origin master",
        "the history, the latest first"
    );
    menu.backspace();
    assert!(!menu.in_shell(), "back to the search");
    menu.type_text("a!");
    assert!(!menu.in_shell(), "only as the first letter");
}

#[test]
fn what_is_typed_runs_as_it_is_and_the_history_is_below() {
    let mut menu = shell();
    menu.type_text("git p");
    assert_eq!(shown(&menu)[0], "git p");
    assert_eq!(menu.enter(), Step::Run(Action::Shell("git p".into(), true)));
    if !fzf() {
        return;
    }
    assert_eq!(shown(&menu).len(), 3, "both of the history that fit");
    menu.turn(1);
    let chosen = menu
        .view()
        .find(|(chosen, _)| *chosen)
        .unwrap()
        .1
        .label
        .clone();
    menu.take();
    assert_eq!(menu.typed(), chosen, "Tab puts it in the prompt");
    assert_eq!(shown(&menu)[0], chosen);
    assert_eq!(
        shown(&menu)
            .iter()
            .filter(|label| **label == chosen)
            .count(),
        1
    );
}

#[test]
fn a_command_keeps_its_quotes_and_the_terminal_stays_open() {
    let terminal = vec!["foot".to_string()];
    let words = line("echo \"it's\" $HOME", true, "/bin/zsh", &terminal);
    assert_eq!(words[..3], ["foot", "/bin/zsh", "-ic"]);
    assert!(words[3].ends_with("exec \"$0\" -i"));
    assert_eq!(words[4..], ["/bin/zsh", "echo \"it's\" $HOME"]);
    let quiet = line("true", false, "/bin/bash", &terminal);
    assert_eq!(
        quiet,
        ["/bin/bash", "-ic", "eval \"$1\"", "/bin/bash", "true"]
    );
}
