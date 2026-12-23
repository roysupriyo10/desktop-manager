//! The small pop-ups, drawn by mako. `[app-name=dm]` in its config is their look.

use std::collections::HashMap;

use anyhow::{Context, Result};
use zbus::zvariant::Value;

use crate::config::Config;

pub const APP: &str = "dm";
/// Whose the ordinary ones are.
pub const DESKTOP: &str = "Desktop";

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
    notify(
        APP,
        &line(word, name, level, config.popup_columns),
        "",
        hints,
        0,
    )
    .map(drop)
}

/// An ordinary notification. An urgent one stays until it is dismissed.
pub fn message(title: &str, text: &str, urgent: bool) -> Result<()> {
    let urgency = Value::from(if urgent { 2u8 } else { 1u8 });
    notify(
        DESKTOP,
        title,
        text,
        HashMap::from([("urgency", urgency)]),
        0,
    )
    .map(drop)
}

/// Shows that something has begun, does it, and shows in the same place what came of it.
pub fn during(title: &str, begun: &str, work: impl FnOnce() -> Result<String>) -> Result<()> {
    let shown = notify(DESKTOP, title, begun, HashMap::new(), 0)?;
    let end = work().unwrap_or_else(|error| format!("{error:#}"));
    notify(DESKTOP, title, &end, HashMap::new(), shown).map(drop)
}

/// Shows it for as long as something takes, and takes it away again.
pub fn meanwhile<T>(title: &str, text: &str, work: impl FnOnce() -> T) -> Result<T> {
    let hints = HashMap::from([("transient", Value::from(true))]);
    let shown = notify(DESKTOP, title, text, hints, 0)?;
    let done = work();
    zbus::blocking::Connection::session()?.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "CloseNotification",
        &shown,
    )?;
    Ok(done)
}

/// Shows it in place of the notification `last`, and returns the number of this one.
fn notify(
    app: &str,
    title: &str,
    text: &str,
    hints: HashMap<&str, Value>,
    last: u32,
) -> Result<u32> {
    let reply = zbus::blocking::Connection::session()?
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(app, last, "", title, text, Vec::<&str>::new(), hints, -1i32),
        )
        .context("showing the notification")?;
    Ok(reply.body().deserialize()?)
}
