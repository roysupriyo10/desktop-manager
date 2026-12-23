//! The small pop-ups, drawn by mako. `[app-name=dm]` in its config is their look.

use std::collections::HashMap;

use anyhow::{Context, Result};
use zbus::zvariant::Value;

use crate::config::Config;

pub const APP: &str = "dm";

/// "Vol: Headphones" on the left and "40%" on the right, `columns` wide in a monospace font.
pub fn line(word: &str, name: &str, level: Option<u8>, columns: usize) -> String {
    let right = level.map_or_else(|| "Muted".to_string(), |level| format!("{level}%"));
    let room = columns.saturating_sub(right.chars().count() + 1);
    let mut left = format!("{word}: {name}");
    if left.chars().count() > room {
        left = left
            .chars()
            .take(room.saturating_sub(1))
            .chain(['…'])
            .collect();
    }
    let gap = columns.saturating_sub(left.chars().count() + right.chars().count());
    format!("{left}{}{right}", " ".repeat(gap))
}

/// Shows a level, in place of the last one shown for the same word.
pub fn level(word: &str, name: &str, level: Option<u8>, config: &Config) -> Result<()> {
    let hints = HashMap::from([
        ("x-canonical-private-synchronous", Value::from(word)),
        ("value", Value::from(i32::from(level.unwrap_or(0)))),
        ("transient", Value::from(true)),
    ]);
    let text = line(word, name, level, config.popup_columns);
    zbus::blocking::Connection::session()?
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                APP,
                0u32,
                "",
                text.as_str(),
                "",
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )
        .context("showing the pop-up")?;
    Ok(())
}
