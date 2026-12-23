use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use chrono::Local;
use desktop_manager::copies::add;
use desktop_manager::menu::{Action, Menu};
use desktop_manager::state::State;

#[test]
fn the_latest_is_first_and_each_is_there_once() {
    let mut copies = vec![];
    for text in ["one", "two", "one"] {
        add(&mut copies, text.into());
    }
    assert_eq!(copies, ["one", "two"]);
    for number in 0..500 {
        add(&mut copies, number.to_string());
    }
    assert_eq!(copies.len(), 200);
    assert_eq!(copies[0], "499");
    add(&mut copies, "x".repeat(3 << 20));
    add(&mut copies, "y".repeat(3 << 20));
    assert_eq!(copies.len(), 199, "both together are too long");
    assert!(copies[0].starts_with('y'));
}

fn copied(home: &Path, state: &str, text: &[u8]) {
    let mut dm = Command::new(env!("CARGO_BIN_EXE_dm"))
        .arg("copied")
        .env("XDG_STATE_HOME", home)
        .env("CLIPBOARD_STATE", state)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // One that isn't kept is not read either.
    let _ = dm.stdin.take().unwrap().write_all(text);
    assert!(dm.wait().unwrap().success());
}

#[test]
fn text_is_kept_where_only_its_owner_reads_it_and_secrets_are_not() {
    let home = std::env::temp_dir().join(format!("dm-copies-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    copied(&home, "data", "first\n".as_bytes());
    copied(&home, "sensitive", b"hunter2");
    copied(&home, "nil", b"");
    copied(&home, "data", b" \n");
    copied(&home, "data", b"\xff\xfe");
    copied(&home, "data", "sécond \"line\"\n\tof two".as_bytes());
    let place = home.join("desktop-manager/copies.json");
    let kept: Vec<String> = serde_json::from_slice(&fs::read(&place).unwrap()).unwrap();
    assert_eq!(kept, ["sécond \"line\"\n\tof two", "first\n"]);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&place), 0o600);
    assert_eq!(fs::read_dir(place.parent().unwrap()).unwrap().count(), 1);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn each_is_a_line_that_copies_the_whole_of_it() {
    let long = format!("  fn main() {{\n\tlet it = 1;\n}}{}", "x".repeat(1000));
    let state = State {
        copies: vec![long.clone(), "plain".into()],
        ..State::default()
    };
    let rows = Menu::Clipboard.rows(&state, Local::now());
    assert!(rows[0]
        .label
        .starts_with("fn main() { ↳  let it = 1; ↳ }xxx"));
    assert!(rows[0].label.len() < 500);
    assert_eq!(rows[0].action, Action::Copy(long));
    assert_eq!(rows[1].label, "plain");
    assert_eq!(rows.len(), 2, "nothing but what was copied");
    let none = Menu::Clipboard.rows(&State::default(), Local::now());
    assert_eq!(none[0].action, Action::Nothing);
    let main = Menu::Main.rows(&state, Local::now());
    assert!(!main.iter().any(|row| row.label == "plain"), "only there");
}
