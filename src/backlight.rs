//! The laptop's own panel. logind sets it for the person at the machine, so no root and no helper.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

pub struct Backlight {
    name: String,
    max: u32,
    now: u32,
}

fn number(path: PathBuf) -> Result<u32> {
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    Ok(text.trim().parse()?)
}

impl Backlight {
    pub fn find() -> Result<Self> {
        let entry = fs::read_dir("/sys/class/backlight")?
            .flatten()
            .next()
            .context("this machine has no backlight")?;
        Ok(Self {
            name: entry.file_name().to_string_lossy().into_owned(),
            max: number(entry.path().join("max_brightness"))?,
            now: number(entry.path().join("brightness"))?,
        })
    }

    pub fn level(&self) -> u8 {
        percent(self.now, self.max)
    }

    pub fn set(&self, level: u8) -> Result<()> {
        let raw = raw(level, self.max);
        zbus::blocking::Connection::system()?.call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1/session/auto",
            Some("org.freedesktop.login1.Session"),
            "SetBrightness",
            &("backlight", self.name.as_str(), raw),
        )?;
        Ok(())
    }
}

pub fn percent(now: u32, max: u32) -> u8 {
    ((now * 100 + max / 2) / max.max(1)).min(100) as u8
}

/// Never 0: a panel at 0 is black, and nothing on it says how to come back.
pub fn raw(level: u8, max: u32) -> u32 {
    (u32::from(level) * max / 100).max(1)
}
