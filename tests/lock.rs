use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A place without a screen, where the lock screen can only fail, and a swaylock of our own.
fn desk(spare: &str) -> PathBuf {
    let name = format!("dm-lock-{}-{}", std::process::id(), spare.len());
    let place = std::env::temp_dir().join(name);
    fs::create_dir_all(&place).unwrap();
    let path = place.join("swaylock");
    fs::write(&path, format!("#!/bin/sh\n{spare}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    place
}

fn lock(place: &Path) -> (bool, Duration) {
    let path = format!("{}:{}", place.display(), std::env::var("PATH").unwrap());
    let start = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_dm"))
        .arg("lock")
        .env("PATH", path)
        .env("XDG_RUNTIME_DIR", place)
        .env_remove("WAYLAND_DISPLAY")
        .status()
        .unwrap();
    (status.success(), start.elapsed())
}

#[test]
fn swaylock_takes_over_when_the_lock_screen_fails() {
    let place = desk("sleep 0.3; echo; exec >&-; sleep 2");
    let (locked, took) = lock(&place);
    assert!(locked);
    assert!(took >= Duration::from_millis(300), "too early: {took:?}");
    assert!(
        took < Duration::from_millis(1500),
        "waited for the unlock: {took:?}"
    );
    // It is there still, though nobody listens to it any more.
    std::thread::sleep(Duration::from_millis(300));
    let (again, took) = lock(&place);
    assert!(again && took < Duration::from_millis(250), "locked already");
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
