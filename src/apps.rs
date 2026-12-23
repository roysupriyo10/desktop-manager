//! Installed apps, from their .desktop files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::config::Config;
use crate::run;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    pub terminal: bool,
    pub folder: Option<String>,
    /// Other words it is found by: its kind and its keywords.
    pub tags: String,
}

/// The app a .desktop file describes; none when it is hidden, or not for this desktop.
pub fn parse(id: &str, text: &str, desktop: &str) -> Option<App> {
    let keys: HashMap<&str, &str> = text
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect();
    let on = |key: &str| keys.get(key) == Some(&"true");
    let names = |key: &str| {
        keys.get(key).map(|list| {
            list.split(';')
                .any(|name| name.eq_ignore_ascii_case(desktop))
        })
    };
    if on("NoDisplay")
        || on("Hidden")
        || keys.get("Type").is_some_and(|kind| *kind != "Application")
        || names("OnlyShowIn") == Some(false)
        || names("NotShowIn") == Some(true)
    {
        return None;
    }
    let command = command(keys.get("Exec")?);
    if command.is_empty() {
        return None;
    }
    let tags = ["GenericName", "Keywords"].map(|key| keys.get(key).copied().unwrap_or_default());
    Some(App {
        id: id.into(),
        tags: tags.join(" ").replace(';', " "),
        name: keys.get("Name")?.to_string(),
        command,
        terminal: on("Terminal"),
        folder: keys
            .get("Path")
            .filter(|path| !path.is_empty())
            .map(|path| path.to_string()),
    })
}

/// The words of an Exec line, without the places for files and links.
fn command(exec: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut letters = exec.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => {
                quoted = !quoted;
                started = true;
            },
            '\\' if quoted => word.extend(letters.next()),
            '%' => {
                if letters.next() == Some('%') {
                    word.push('%');
                }
            },
            ' ' | '\t' if !quoted => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            },
            _ => word.push(letter),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    words
}

/// The folders apps are described in, the person's own first: the first of a name wins.
fn folders() -> Vec<PathBuf> {
    let shared = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty());
    let shared = shared.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs::data_dir()
        .into_iter()
        .chain(shared.split(':').map(PathBuf::from))
        .map(|dir| dir.join("applications"))
        .collect()
}

fn read(folder: &Path, seen: &mut HashSet<String>, desktop: &str, apps: &mut Vec<App>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if !id.ends_with(".desktop") || !seen.insert(id.clone()) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            apps.extend(parse(&id, &text, desktop));
        }
    }
}

/// Every app, the most used first and the rest by name.
pub fn list() -> Vec<App> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "sway".into());
    let (mut seen, mut apps) = (HashSet::new(), Vec::new());
    for folder in folders() {
        read(&folder, &mut seen, &desktop, &mut apps);
    }
    let used = uses();
    let times = |app: &App| std::cmp::Reverse(used.get(&app.id).copied().unwrap_or(0));
    apps.sort_by_cached_key(|app| (times(app), app.name.to_lowercase()));
    apps
}

fn uses_file() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("desktop-manager").join("apps.json"))
}

fn uses() -> BTreeMap<String, u32> {
    uses_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn open(app: &App, config: &Config) -> Result<()> {
    let mut command = if app.terminal {
        config.terminal.clone()
    } else {
        Vec::new()
    };
    command.extend(app.command.iter().cloned());
    run::detached(&command, app.folder.as_deref())?;
    // Only the order of the list depends on this, so a failure to save it is not one of opening.
    if let Some(path) = uses_file() {
        let mut used = uses();
        *used.entry(app.id.clone()).or_default() += 1;
        if let (Some(folder), Ok(text)) = (path.parent(), serde_json::to_string(&used)) {
            let _ = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, text));
        }
    }
    Ok(())
}
