use anyhow::{bail, Result};

use crate::backlight::Backlight;
use crate::config::Config;
use crate::ddc::{Monitor, BRIGHTNESS};
use crate::level::Change;
use crate::screen;

/// Changes the focused screen. Returns its name and new level, or nothing when a monitor is still
/// busy with the press before: a held key sends more than a monitor can take.
pub fn change(change: Change, config: &Config) -> Result<Option<(String, u8)>> {
    if change == Change::Mute {
        bail!("a screen can't be muted; use a percentage");
    }
    let screen = screen::focused()?;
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
    let now = crate::backlight::percent(u32::from(value.now), max);
    let level = change.apply(now, config.light_step);
    if level != now {
        monitor.set(BRIGHTNESS, (u32::from(level) * max / 100) as u16)?;
    }
    Ok(Some((screen.label, level)))
}
