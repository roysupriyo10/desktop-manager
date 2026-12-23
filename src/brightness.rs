use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{bail, Result};

use crate::backlight::{percent, Backlight};
use crate::config::Config;
use crate::ddc::{Monitor, BRIGHTNESS};
use crate::level::Change;
use crate::screen::{self, Screen};

/// Changes a screen, or the one in use. Returns its name and new level, or nothing when a monitor
/// is still busy with the press before: a held key sends more than a monitor can take.
pub fn change(
    screen: Option<Screen>,
    change: Change,
    config: &Config,
) -> Result<Option<(String, u8)>> {
    if change == Change::Mute {
        bail!("a screen can't be muted; use a percentage");
    }
    let screen = screen.map_or_else(screen::focused, Ok)?;
    if screen.is_laptop() {
        let panel = Backlight::find()?;
        let level = change.apply(panel.level(), config.light_step);
        panel.set(level)?;
        return Ok(Some((screen.label, level)));
    }
    let mut monitor = Monitor::on(&screen.connector)?;
    if !monitor.try_lock() {
        return Ok(None);
    }
    let value = monitor.get(BRIGHTNESS)?;
    let max = u32::from(value.max.max(1));
    let now = percent(u32::from(value.now), max);
    let level = change.apply(now, config.light_step);
    if level != now {
        monitor.set(BRIGHTNESS, (u32::from(level) * max / 100) as u16)?;
    }
    remember(&screen, level);
    Ok(Some((screen.label, level)))
}

/// Where the monitors' last levels are kept. A monitor takes 60 ms to say its level, which is
/// longer than the menu takes to open.
fn kept() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("dm-light.json"))
}

fn levels() -> BTreeMap<String, u8> {
    kept()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn remember(screen: &Screen, level: u8) {
    let mut levels = levels();
    levels.insert(screen.connector.clone(), level);
    if let (Some(path), Ok(text)) = (kept(), serde_json::to_string(&levels)) {
        // Only the menu's words depend on it.
        let _ = std::fs::write(path, text);
    }
}

/// Asks a monitor for its level, for the words that show it.
pub fn ask(screen: &Screen) -> Result<()> {
    let mut monitor = Monitor::on(&screen.connector)?;
    if monitor.try_lock() {
        let value = monitor.get(BRIGHTNESS)?;
        remember(
            screen,
            percent(value.now.into(), u32::from(value.max.max(1))),
        );
    }
    Ok(())
}

/// Every screen, the one in use first, with its level where that is known.
pub fn all() -> Result<Vec<(Screen, Option<u8>)>> {
    let levels = levels();
    let level = |screen: &Screen| {
        if screen.is_laptop() {
            Backlight::find().ok().map(|panel| panel.level())
        } else {
            levels.get(&screen.connector).copied()
        }
    };
    Ok(screen::all()?
        .into_iter()
        .map(|screen| (level(&screen), screen))
        .map(|(l, s)| (s, l))
        .collect())
}
