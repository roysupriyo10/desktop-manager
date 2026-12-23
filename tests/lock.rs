use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

/// A swaylock that says it is ready after a moment and is unlocked a while later, and a swaymsg.
fn desk(locker: &str) -> std::path::PathBuf {
    let place =
        std::env::temp_dir().join(format!("dm-lock-{}-{}", std::process::id(), locker.len()));
    fs::create_dir_all(&place).unwrap();
    for (name, script) in [
        ("swaylock", locker),
        ("swaymsg", "echo '[{\"repeat_rate\": 25}]'"),
    ] {
        let path = place.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    place
}

fn lock(place: &std::path::Path) -> (bool, Duration) {
    let path = format!("{}:{}", place.display(), std::env::var("PATH").unwrap());
    let start = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_dm"))
        .arg("lock")
        .env("PATH", path)
        .env("SWAYSOCK", place.join("none"))
        .status()
        .unwrap();
    (status.success(), start.elapsed())
}

#[test]
fn it_returns_when_the_screen_is_covered_and_not_before() {
    let place = desk("sleep 0.3; echo; exec >&-; sleep 2");
    let (locked, took) = lock(&place);
    assert!(locked);
    assert!(took >= Duration::from_millis(300), "too early: {took:?}");
    assert!(
        took < Duration::from_millis(1500),
        "waited for the unlock: {took:?}"
    );
    fs::remove_dir_all(place).unwrap();
}

#[test]
fn it_fails_when_the_screen_was_never_covered() {
    let place = desk("exit 1");
    let (locked, _) = lock(&place);
    assert!(
        !locked,
        "what asked for the lock must be able to lock another way"
    );
    fs::remove_dir_all(place).unwrap();
}
