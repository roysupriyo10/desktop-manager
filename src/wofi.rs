//! wofi draws the list and takes the typing. It runs only while a menu is open.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

const STYLE: &str = include_str!("../style/full.css");
const COLUMN: usize = 28;

/// One line of the list: a name, and how it is now.
pub struct Line<'a> {
    pub label: &'a str,
    pub hint: &'a str,
}

pub enum Answer {
    /// The place of the chosen line.
    Line(usize),
    /// Words typed that are no line of the list.
    Typed(String),
    /// Escape.
    Left,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', " ")
}

fn cut(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.into();
    }
    text.chars().take(room - 1).chain(['…']).collect()
}

pub fn markup(line: &Line) -> String {
    let label = cut(
        line.label,
        if line.hint.is_empty() { 80 } else { COLUMN - 1 },
    );
    if line.hint.is_empty() {
        return escape(&label);
    }
    let gap = " ".repeat(COLUMN - label.chars().count());
    format!(
        "{}{gap}<span alpha=\"65%\">{}</span>",
        escape(&label),
        escape(&cut(line.hint, 60))
    )
}

fn runtime() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from)
}

pub fn ask(prompt: &str, lines: &[Line]) -> Result<Answer> {
    let style_file = runtime().join("dm-menu.css");
    std::fs::write(&style_file, STYLE).context("writing the menu's style")?;
    // wofi answers with the line itself, so two that read the same are told apart unseen.
    let mut sent: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        let mut text = markup(line);
        while sent.contains(&text) {
            text.push('\u{200b}');
        }
        sent.push(text);
    }
    let mut child = Command::new("wofi")
        .args([
            "--conf",
            "/dev/null",
            "--cache-file",
            "/dev/null",
            "--dmenu",
        ])
        .args([
            "--allow-markup",
            "--insensitive",
            "--matching",
            "multi-contains",
        ])
        .args([
            "--define",
            "parse_search=true",
            "--define",
            "hide_scroll=true",
        ])
        .args([
            "--width",
            "100%",
            "--height",
            "100%",
            "--location",
            "center",
        ])
        .args(["--prompt", prompt, "--style"])
        .arg(&style_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("starting wofi")?;
    let mut input = child.stdin.take().context("wofi takes no lines")?;
    // wofi may be closed before it has read them all: what it answers says so.
    let _ = input.write_all(sent.join("\n").as_bytes());
    drop(input);
    let answer = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&answer.stdout);
    let text = text.trim_end_matches('\n');
    if !answer.status.success() || text.is_empty() {
        return Ok(Answer::Left);
    }
    Ok(match sent.iter().position(|line| line == text) {
        Some(place) => Answer::Line(place),
        None => Answer::Typed(text.into()),
    })
}
