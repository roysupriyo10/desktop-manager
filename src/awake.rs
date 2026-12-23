//! Keeping the laptop from sleeping for a while. `keep-awake` holds it; systemd ends the hold.

use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, TimeDelta};

use crate::run::output;

const UNIT: &str = "dm-awake.service";

/// "until 3:30 PM" while it holds, or nothing.
pub fn now() -> Option<String> {
    let shown = output(
        "systemctl",
        &[
            "--user",
            "show",
            UNIT,
            "-p",
            "ActiveState",
            "-p",
            "Description",
        ],
    )
    .ok()?;
    let value = |key: &str| shown.lines().find_map(|line| line.strip_prefix(key));
    (value("ActiveState=")? == "active").then(|| value("Description=").unwrap_or("on").to_string())
}

pub fn until(minutes: Option<u32>, now: DateTime<Local>) -> String {
    match minutes {
        Some(minutes) => {
            let end = now + TimeDelta::minutes(i64::from(minutes));
            format!("until {}", end.format("%-I:%M %p"))
        },
        None => "until turned off".into(),
    }
}

/// Holds it for as long as this process does something, the way `keep-awake` does. It ends with
/// this, or with the process.
pub struct Hold(PathBuf);

impl Hold {
    pub fn new(label: &str) -> Result<Self> {
        let me = std::process::id();
        let stat = std::fs::read_to_string(format!("/proc/{me}/stat"))?;
        // The program's name before it can have spaces of its own.
        let after = stat.rsplit(") ").next().unwrap_or_default();
        let began = after.split(' ').nth(19).context("no start time")?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("no runtime folder")?;
        let folder = PathBuf::from(runtime).join("keep-awake");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(me.to_string());
        std::fs::write(&path, format!("{began} {label}\n"))?;
        Ok(Self(path))
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn stop() -> Result<()> {
    if now().is_some() {
        output("systemctl", &["--user", "stop", UNIT])?;
    }
    Ok(())
}

/// Holds it for that many minutes, or until it is stopped.
pub fn start(minutes: Option<u32>) -> Result<String> {
    stop()?;
    let words = until(minutes, Local::now());
    let seconds = minutes.map_or("infinity".into(), |minutes| (minutes * 60).to_string());
    let home = dirs::home_dir().context("no home folder")?;
    let hold = home.join(".local/bin/keep-awake");
    let args = [
        "--user",
        "--quiet",
        "--collect",
        "--unit",
        UNIT,
        "--description",
        &words,
        "--",
    ];
    let command = [
        &hold.to_string_lossy(),
        "--label",
        &words,
        "--",
        "sleep",
        &seconds,
    ];
    output("systemd-run", &[&args[..], &command[..]].concat())?;
    Ok(words)
}
