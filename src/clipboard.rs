//! Putting a file on the clipboard so that each program takes what it can: a chat or a file
//! manager the file itself, a terminal its path. And reading the text that is there.

use std::fmt::Write;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{ensure, Context, Result};
use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
use wl_clipboard_rs::paste::{self, ClipboardType, Seat};

/// More than anyone types. The rest of a longer text is left out.
const MOST: u64 = 64 * 1024;

/// "file:///home/a%20b.mp4".
pub fn address(path: &Path) -> String {
    let mut address = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            address.push(byte.into());
        } else {
            // Writing to a string does not fail.
            let _ = write!(address, "%{byte:02X}");
        }
    }
    address
}

/// Each kind it can be taken as, and what is given then.
pub fn kinds(path: &Path) -> [(&'static str, String); 3] {
    let address = address(path);
    [
        ("text/uri-list", format!("{address}\r\n")),
        ("x-special/gnome-copied-files", format!("copy\n{address}")),
        ("text/plain;charset=utf-8", path.to_string_lossy().into()),
    ]
}

/// Copies a file, and stays until something else is copied: Wayland asks whoever copied for it
/// each time it is pasted.
pub fn hold(path: &Path) -> Result<()> {
    let mut sources: Vec<MimeSource> = kinds(path)
        .into_iter()
        .map(|(kind, text)| MimeSource {
            source: Source::Bytes(text.into_bytes().into()),
            mime_type: MimeType::Specific(kind.into()),
        })
        .collect();
    // The other names that programs ask for text by.
    sources.push(MimeSource {
        source: Source::Bytes(path.to_string_lossy().into_owned().into_bytes().into()),
        mime_type: MimeType::Text,
    });
    let mut options = Options::new();
    options.foreground(true);
    options.copy_multi(sources).context("copying the file")
}

/// Copies text. It goes in where others can't see it: anyone can read the words a program was
/// started with, and wl-copy stays until something else is copied.
pub fn copy(text: &str) -> Result<()> {
    let mut holder = Command::new("wl-copy")
        .args(["--type", "text/plain"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("running wl-copy")?;
    let input = holder.stdin.take();
    std::io::Write::write_all(
        &mut input.context("wl-copy takes nothing")?,
        text.as_bytes(),
    )?;
    ensure!(holder.wait()?.success(), "wl-copy failed");
    Ok(())
}

/// The text that was copied. It comes from the program that has it, which can take its time.
pub fn text() -> Result<String> {
    let (place, kind) = (ClipboardType::Regular, paste::MimeType::Text);
    let (text, _) = paste::get_contents(place, Seat::Unspecified, kind)?;
    let mut bytes = Vec::new();
    text.take(MOST).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
