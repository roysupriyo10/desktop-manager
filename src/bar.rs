//! The line of Sway's bar, and what a click in it does: each part opens its place in the menu.
//!
//! Sway stops this whole process while the bar is hidden, and lets it go on when the bar shows.
//! So it only ever looks at how things are while someone can see them. What has to run all the
//! time is in `dm watch`.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::thread::{self, sleep};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::audio::{self, Kind};
use crate::menu::network_words;
use crate::record;
use crate::reminders;
use crate::run::{output, start, words};
use crate::state::{self, State};
use crate::{brightness, network, pam, tray};

/// How often it looks while it is shown.
const EACH: Duration = Duration::from_secs(1);
/// How many letters of a name fit.
const NAME: usize = 24;
const LEFT: u32 = 1;
const RIGHT: u32 = 3;

/// One part of the line, in the words of Sway's bar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    /// The part of the menu that it opens, or "app".
    pub name: &'static str,
    /// The app in the tray.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instance: String,
    pub full_text: String,
    separator: bool,
    separator_block_width: u8,
}

fn part(name: &'static str, instance: &str, text: &str) -> Part {
    Part {
        name,
        instance: instance.into(),
        full_text: text.into(),
        separator: false,
        separator_block_width: 0,
    }
}

/// What the bar shows beside the state that the menu knows.
#[derive(Default)]
pub struct Extra {
    /// Everything that keeps the laptop awake.
    pub awake: String,
    /// Who is logged in: each profile is a user of its own.
    pub person: String,
    /// How many notifications came since their list was last opened.
    pub new: usize,
}

fn short(name: &str) -> String {
    if name.chars().count() <= NAME {
        return name.into();
    }
    let kept: String = name.chars().take(NAME - 1).collect();
    format!("{}…", kept.trim_end())
}

/// "25m", "1h 12m".
fn left(due: DateTime<Local>, now: DateTime<Local>) -> String {
    let minutes = ((due - now).num_seconds().max(0) + 59) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// The line, from left to right. A recording, the tray, reminders, what keeps it awake and new notifications
/// are there only when there are any.
pub fn parts(state: &State, extra: &Extra, now: DateTime<Local>) -> Vec<Part> {
    let recording = state.recording.map(|since| {
        let length = record::length(since, now);
        part("recording", "", &format!("Recording: {length}"))
    });
    let mut line: Vec<Part> = recording.into_iter().collect();
    let app = |app: &tray::App| part("app", &app.address(), &short(&app.name));
    line.extend(state.tray.iter().map(app));
    let mut add = |name, text: String| line.push(part(name, "", &text));
    if let Some(next) = state.reminders.iter().map(|reminder| reminder.due).min() {
        add("remind", format!("Reminder: {}", left(next, now)));
    }
    if !extra.awake.is_empty() {
        add("awake", format!("Awake: {}", extra.awake));
    }
    if extra.new > 0 {
        add("notifications", format!("Notifications: {}", extra.new));
    }
    let network = network_words(&state.network);
    if !network.is_empty() {
        add("network", format!("Network: {network}"));
    }
    for (kind, devices) in [(Kind::Mic, &state.mics), (Kind::Speaker, &state.speakers)] {
        if let Some(device) = devices.iter().find(|device| device.current) {
            let level = if device.muted {
                "(Muted)".into()
            } else {
                format!("{}%", device.level)
            };
            let name = short(&device.label);
            add("sound", format!("{}: {name} {level}", kind.word()));
        }
    }
    if let Some((_, Some(level))) = state.screens.first() {
        add("light", format!("Light: {level}%"));
    }
    if let Some(battery) = state.battery {
        let charging = if battery.charging { "+" } else { "" };
        add("system", format!("BAT: {}%{charging}", battery.level));
    }
    if !extra.person.is_empty() {
        add("system", extra.person.clone());
    }
    add("remind", now.format("%a %-d %b %I:%M %p").to_string());

    let mut spaced = Vec::new();
    for one in line {
        if !spaced.is_empty() {
            spaced.push(part("", "", "|"));
        }
        let full_text = format!(" {} ", one.full_text);
        spaced.push(Part { full_text, ..one });
    }
    spaced
}

/// What `keep-awake`, agents and the shortcut hold, by their names. The script also lets go of
/// what was left behind.
fn awake() -> Result<String> {
    let home = dirs::home_dir().context("no home folder")?;
    let script = home.join(".config/sway/scripts/idle-inhibit.sh");
    let held = output(&script.to_string_lossy(), &["status"])?;
    // A recording has its own place in the line.
    let held = held.trim().split(',').filter(|one| *one != "recording");
    Ok(held.collect::<Vec<_>>().join(", "))
}

fn read() -> (State, Extra) {
    thread::scope(|scope| {
        let speakers = scope.spawn(|| audio::list(Kind::Speaker).unwrap_or_default());
        let mics = scope.spawn(|| audio::list(Kind::Mic).unwrap_or_default());
        let reminders = scope.spawn(|| reminders::list().unwrap_or_default());
        let notices = scope.spawn(|| state::notices().unwrap_or_default());
        let tray = scope.spawn(|| tray::list().unwrap_or_default());
        let network = scope.spawn(network::now);
        let awake = scope.spawn(|| awake().unwrap_or_default());
        let extra = Extra {
            new: state::new_notices(&notices.join().unwrap_or_default()),
            awake: awake.join().unwrap_or_default(),
            person: pam::person().unwrap_or_default(),
        };
        let state = State {
            screens: brightness::all().unwrap_or_default(),
            battery: state::battery(),
            recording: record::since(),
            speakers: speakers.join().unwrap_or_default(),
            mics: mics.join().unwrap_or_default(),
            reminders: reminders.join().unwrap_or_default(),
            tray: tray.join().unwrap_or_default(),
            network: network.join().unwrap_or_default(),
            ..State::default()
        };
        (state, extra)
    })
}

#[derive(Deserialize)]
pub struct Click {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub instance: String,
    pub button: u32,
}

impl Click {
    /// Reads a line from the bar: an endless list, of which each line is one more.
    pub fn read(line: &str) -> Option<Self> {
        serde_json::from_str(line.trim_start_matches(['[', ',', ' ']).trim_end()).ok()
    }

    /// The words after `dm` that do it.
    pub fn command(&self) -> Option<Vec<&str>> {
        match (self.button, self.name.as_str()) {
            (_, "") => None,
            (LEFT, "app") => Some(vec!["click", &self.instance]),
            (RIGHT, "app") => Some(vec!["menu", "tray", "--app", &self.instance]),
            (LEFT, "recording") => Some(vec!["record"]),
            (LEFT, place) => Some(vec!["menu", place]),
            _ => None,
        }
    }
}

/// Does what is clicked, until the bar is gone.
fn clicks() -> Result<()> {
    // By its path, which a newer one may have taken by now.
    let dm = std::env::args().next().context("started without a name")?;
    for line in io::stdin().lock().lines() {
        let line = line?;
        if let Some(command) = Click::read(&line).as_ref().and_then(Click::command) {
            // On its own, so that it goes on when the bar hides.
            match start(&words(&[&[dm.as_str()], &command[..]].concat()), None) {
                Ok(mut started) => drop(thread::spawn(move || started.wait())),
                Err(error) => eprintln!("a click on the bar: {error:#}"),
            }
        }
    }
    Ok(())
}

pub fn feed() -> Result<()> {
    thread::spawn(|| {
        let ended = clicks();
        std::process::exit(i32::from(ended.is_err()));
    });
    let mut out = io::stdout().lock();
    writeln!(out, r#"{{"version":1,"click_events":true}}"#)?;
    writeln!(out, "[")?;
    let mut last = Vec::new();
    let mut asked = HashSet::new();
    loop {
        let (state, extra) = read();
        let line = parts(&state, &extra, Local::now());
        if line != last {
            writeln!(out, "{},", serde_json::to_string(&line)?)?;
            out.flush()?;
            last = line;
        }
        // A monitor whose level nobody has set or asked yet is asked, once.
        for (screen, level) in state.screens {
            if level.is_none() && asked.insert(screen.connector.clone()) {
                thread::spawn(move || brightness::ask(&screen));
            }
        }
        sleep(EACH);
    }
}
