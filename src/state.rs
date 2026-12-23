//! How things are now, for the words beside each entry of the menu. Each part is asked at the same
//! time, and one that can't answer is left blank: the menu must open whatever is broken.

use std::thread;
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

use crate::apps::{self, App};
use crate::attention::WANTS;
use crate::audio::{self, Device, Kind};
use crate::awake;
use crate::bus::{self, Objects};
use crate::network::{self, Network};
use crate::reminders::{self, Reminder};
use crate::run::output;
use crate::screen::Screen;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Notice {
    #[serde(default)]
    pub id: u32,
    /// Still on the screen, waiting.
    #[serde(skip)]
    pub waiting: bool,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub body: String,
}

impl Notice {
    /// Whose it is and its title. `dm watch` speaks for a window, whose app is the one to name.
    pub fn head(&self) -> (&str, &str) {
        let title = self.summary.trim();
        let window = title.strip_suffix(WANTS);
        let app = window.unwrap_or(&self.app_name).trim();
        let app = if app.is_empty() { "App" } else { app };
        (app, window.map_or(title, |_| WANTS.trim()))
    }
}

#[derive(Default)]
pub struct State {
    pub apps: Vec<App>,
    pub speakers: Vec<Device>,
    pub mics: Vec<Device>,
    pub awake: Option<String>,
    pub reminders: Vec<Reminder>,
    pub notices: Vec<Notice>,
    pub network: Network,
    pub bluetooth: String,
    /// Every screen, the one in use first, and its level.
    pub screens: Vec<(Screen, Option<u8>)>,
    pub battery: String,
    /// Commands run in the shell, the latest first.
    pub history: Vec<String>,
}

fn bluetooth() -> Result<String> {
    let device = "org.bluez.Device1";
    let bus = bus::system(Duration::from_millis(400))?;
    let objects = Objects::read(&bus, "org.bluez", "/")?;
    let mut names: Vec<String> = objects
        .with(device)
        .filter(|path| objects.get(path, device, "Connected") == Some(true))
        .filter_map(|path| objects.get(path, device, "Alias"))
        .collect();
    names.sort();
    Ok(if names.is_empty() {
        "nothing connected".into()
    } else {
        names.join(", ")
    })
}

fn battery() -> Option<String> {
    let supplies = std::fs::read_dir("/sys/class/power_supply").ok()?;
    let supply = supplies.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("BAT"))
    })?;
    let level = std::fs::read_to_string(supply.join("capacity")).ok()?;
    let charging = std::fs::read_to_string(supply.join("status")).ok()?.trim() == "Charging";
    let word = if charging { ", charging" } else { "" };
    Some(format!("battery {}%{word}", level.trim()))
}

/// What waits on the screen, and then what has been shown and gone, the newest first.
pub fn notices() -> Result<Vec<Notice>> {
    let read = |list: &str, waiting: bool| -> Result<Vec<Notice>> {
        let mut notices: Vec<Notice> = serde_json::from_str(&output("makoctl", &[list, "-j"])?)?;
        notices.retain(|notice| notice.app_name != crate::popup::APP);
        notices
            .iter_mut()
            .for_each(|notice| notice.waiting = waiting);
        Ok(notices)
    };
    let mut notices = read("list", true)?;
    notices.extend(read("history", false)?);
    Ok(notices)
}

impl State {
    pub fn read() -> Self {
        thread::scope(|scope| {
            let apps = scope.spawn(apps::list);
            let speakers = scope.spawn(|| audio::list(Kind::Speaker).unwrap_or_default());
            let mics = scope.spawn(|| audio::list(Kind::Mic).unwrap_or_default());
            let awake = scope.spawn(awake::now);
            let reminders = scope.spawn(|| reminders::list().unwrap_or_default());
            let notices = scope.spawn(|| notices().unwrap_or_default());
            let network = scope.spawn(|| network::now().unwrap_or_default());
            let history = scope.spawn(crate::shell::history);
            let bluetooth = scope.spawn(|| bluetooth().unwrap_or_default());
            State {
                screens: crate::brightness::all().unwrap_or_default(),
                battery: battery().unwrap_or_default(),
                apps: apps.join().unwrap_or_default(),
                history: history.join().unwrap_or_default(),
                speakers: speakers.join().unwrap_or_default(),
                mics: mics.join().unwrap_or_default(),
                awake: awake.join().unwrap_or_default(),
                reminders: reminders.join().unwrap_or_default(),
                notices: notices.join().unwrap_or_default(),
                network: network.join().unwrap_or_default(),
                bluetooth: bluetooth.join().unwrap_or_default(),
            }
        })
    }
}
