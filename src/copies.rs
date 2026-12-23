//! What was copied, to be found and copied again. Only text: `dm watch` has wl-paste hand over
//! each as it is copied, with word of those that a password manager marks as secret.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};

const MANY: usize = 200;
/// In bytes, of all together.
const MOST: usize = 4 * 1024 * 1024;
/// What every program offers for text. Others are for text with a form, such as a web page's.
const PLAIN: &str = "text/plain;charset=utf-8";

fn place() -> Result<PathBuf> {
    let state = dirs::state_dir().context("no state folder")?;
    Ok(state.join("desktop-manager/copies.json"))
}

/// All that is kept, the latest first.
pub fn list() -> Vec<String> {
    let read = || Some(serde_json::from_slice(&fs::read(place().ok()?).ok()?).ok()?);
    read().unwrap_or_default()
}

/// Puts one first, and leaves out the oldest where there are too many or they are too long.
pub fn add(copies: &mut Vec<String>, text: String) {
    copies.retain(|copy| *copy != text);
    copies.insert(0, text);
    copies.truncate(MANY);
    let mut room = MOST;
    copies.retain(|copy| {
        let left = room.checked_sub(copy.len());
        room = left.unwrap_or(room);
        left.is_some()
    });
}

/// Keeps what was just copied, from the standard input.
pub fn keep() -> Result<()> {
    if std::env::var("CLIPBOARD_STATE").as_deref() != Ok("data") {
        return Ok(());
    }
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MOST as u64 + 1)
        .read_to_end(&mut bytes)?;
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(());
    };
    if text.trim().is_empty() {
        return Ok(());
    }
    let mut copies = list();
    add(&mut copies, text);
    let place = place()?;
    let folder = place.parent().context("no folder")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // Whoever reads it meanwhile gets the old one, and nobody else gets either.
    let new = place.with_extension(std::process::id().to_string());
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?
        .write_all(&serde_json::to_vec(&copies)?)?;
    Ok(fs::rename(new, place)?)
}

pub fn forget() -> Result<()> {
    fs::remove_file(place()?).context("forgetting what was copied")
}

/// Has each kept as it is copied, for as long as there is a screen.
pub fn watch() -> Result<()> {
    let own = std::env::current_exe()?;
    Command::new("wl-paste")
        .args(["--type", PLAIN, "--watch"])
        .arg(own)
        .arg("copied")
        .status()
        .context("running wl-paste")?;
    Ok(())
}
