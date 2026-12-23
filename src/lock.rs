//! Locking the screen: starts the lock screen, and stands by for it. Should it fail, Sway keeps
//! the screens covered with nothing to type a password in, so swaylock takes its place.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use crate::run::Turn;

const TURN: &str = "lock";
const SPARE: [&str; 5] = ["swaylock", "--color", "111111", "--ready-fd", "1"];

/// Locks, and returns once the screen is covered: what waits for it may then let the laptop sleep.
pub fn lock() -> Result<()> {
    if Turn::taken(TURN).is_some() {
        return Ok(());
    }
    let mut hold = Command::new(std::env::current_exe()?);
    hold.args(["lock", "--hold"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    // SAFETY: setsid is safe between fork and exec: the hold outlives whatever asked for the lock.
    unsafe {
        hold.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut hold = hold.spawn().context("starting the lock")?;
    let mut ready = [0];
    let told = hold
        .stdout
        .take()
        .context("the lock says nothing")?
        .read(&mut ready)?;
    if told == 0 {
        bail!("it ended before the screen was locked");
    }
    Ok(())
}

/// Stays while the screen is locked.
pub fn hold() -> Result<()> {
    let Some(_turn) = Turn::take(TURN, "")? else {
        // Another was faster, and the screen is locked or about to be.
        println!();
        return Ok(());
    };
    let screen = Command::new(std::env::current_exe()?)
        .args(["lock", "--screen"])
        .status();
    if screen.is_ok_and(|end| end.success()) {
        return Ok(());
    }
    let mut spare = Command::new(SPARE[0])
        .args(&SPARE[1..])
        .stdout(Stdio::piped())
        .spawn()
        .context("starting swaylock")?;
    // Its word that the screen is covered is passed on, to whoever may be gone by now: swaylock
    // itself would end over that.
    let mut ready = [0];
    let mut said = spare.stdout.take().context("swaylock says nothing")?;
    if said.read(&mut ready)? > 0 {
        let mut output = std::io::stdout();
        let _ = output.write_all(&ready).and_then(|()| output.flush());
    }
    let end = spare.wait()?;
    if !end.success() {
        bail!("swaylock ended without the password");
    }
    Ok(())
}
