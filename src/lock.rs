//! Locking the screen. swaylock does it; what is added is that no key counts twice while it is up.
//!
//! A held key is counted again by each app itself, until Sway says that it was let go. Sway can't
//! say so while it turns the screens on, so the one tap that wakes them would fill the password
//! with dozens of that letter.

use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use swayipc::Connection;

use crate::run::output;

const LOCKER: [&str; 5] = ["swaylock", "--color", "000000", "--ready-fd", "1"];

fn locked() -> bool {
    // SAFETY: getuid takes nothing and can't fail.
    let me = unsafe { libc::getuid() };
    let mine = |entry: &std::fs::DirEntry| entry.metadata().is_ok_and(|about| about.uid() == me);
    let name = |entry: &std::fs::DirEntry| std::fs::read_to_string(entry.path().join("comm"));
    std::fs::read_dir("/proc").is_ok_and(|all| {
        all.flatten()
            .any(|one| mine(&one) && name(&one).is_ok_and(|name| name.trim() == LOCKER[0]))
    })
}

/// Locks, and returns once the screen is covered: what waits for it may then let the laptop sleep.
pub fn lock() -> Result<()> {
    if locked() {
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
        bail!("swaylock ended before the screen was locked");
    }
    Ok(())
}

/// How often a held key counts, in a second. None where Sway can't be asked.
fn repeat_rate() -> Option<i64> {
    let inputs = output("swaymsg", &["-t", "get_inputs", "-r"]).ok()?;
    let inputs: Vec<serde_json::Value> = serde_json::from_str(&inputs).ok()?;
    inputs
        .iter()
        .find_map(|input| input.get("repeat_rate")?.as_i64())
        .filter(|rate| *rate > 0)
}

/// Stays while the screen is locked. The lock matters most: whatever else fails, it goes on.
pub fn hold() -> Result<()> {
    let mut sway = Connection::new().ok();
    let rate = repeat_rate().unwrap_or(25);
    let mut set = |rate: i64| {
        if let Some(sway) = &mut sway {
            let _ = sway.run_command(format!("input type:keyboard repeat_rate {rate}"));
        }
    };
    set(0);
    let ended = Command::new(LOCKER[0]).args(&LOCKER[1..]).status();
    set(rate);
    ended.context("starting swaylock").map(drop)
}
