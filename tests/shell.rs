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
    assert_eq!(
        menu.enter(),
        Step::Run(Action::Shell("git p".into(), false))
    );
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
    let command = "DM_COMMAND=echo \"it's\" $HOME";
    assert_eq!(words[..5], ["foot", "env", command, "/bin/zsh", "-ic"]);
    assert!(words[5].ends_with("exec \"$0\" -i"));
    assert_eq!(words[6..], ["/bin/zsh"], "no arguments for .zshrc to see");
    let quiet = line("true", false, "/bin/bash", &terminal);
    assert_eq!(quiet[..4], ["env", "DM_COMMAND=true", "/bin/bash", "-ic"]);
    assert!(!quiet[4].contains("exec"));
}

#[test]
fn a_command_runs_as_if_it_had_been_typed() {
    let typed = "for word in \"it's\" two; do\nprintf '%s,' \"$word\"\ndone; printf '%s' \"$#${DM_COMMAND-gone}\"";
    let words = line(typed, false, "/bin/bash", &[]);
    let output = std::process::Command::new(&words[0])
        .args(&words[1..])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "it's,two,0gone");
}

#[test]
fn what_is_pasted_stays_on_one_line_and_waits_for_enter() {
    let mut menu = shell();
    menu.type_text("sudo ");
    menu.paste("pacman -S \\\r\n\tfoot\r\necho done\n");
    assert_eq!(menu.typed(), "sudo pacman -S  foot; echo done");
    menu.clear();
    menu.backspace();
    menu.paste("!uname\nid\n");
    assert!(menu.in_shell(), "as if it had been typed");
    assert_eq!(menu.typed(), "uname; id");
    menu.clear();
    menu.backspace();
    menu.paste("two\nwords\n");
    assert!(!menu.in_shell());
    assert_eq!(menu.typed(), "two words");
}
