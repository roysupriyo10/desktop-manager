//! How things are now, for the words beside each entry of the menu. Each part is asked at the same
//! time, and one that can't answer is left blank: the menu must open whatever is broken.

use std::collections::HashMap;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::apps::{self, App};
use crate::audio::{self, Device, Kind};
use crate::awake;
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

#[derive(Default)]
pub struct State {
    pub apps: Vec<App>,
    pub speakers: Vec<Device>,
    pub mics: Vec<Device>,
    pub awake: Option<String>,
    pub reminders: Vec<Reminder>,
    pub notices: Vec<Notice>,
    pub network: String,
    pub bluetooth: String,
    /// Every screen, the one in use first, and its level.
    pub screens: Vec<(Screen, Option<u8>)>,
    pub battery: String,
    /// Commands run in the shell, the latest first.
    pub history: Vec<String>,
}

fn system() -> Result<Connection> {
    Ok(Builder::system()?
        .method_timeout(Duration::from_millis(400))
        .build()?)
}

fn network() -> Result<String> {
    let bus = system()?;
    let get = |path: &str, interface: &str, name: &str| -> Result<OwnedValue> {
        let service = Some("org.freedesktop.NetworkManager");
        let properties = Some("org.freedesktop.DBus.Properties");
        let reply = bus.call_method(service, path, properties, "Get", &(interface, name))?;
        Ok(reply.body().deserialize()?)
    };
    let manager = "org.freedesktop.NetworkManager";
    let root = "/org/freedesktop/NetworkManager";
    let path: OwnedObjectPath = get(root, manager, "PrimaryConnection")?.try_into()?;
    if path.as_str() == "/" {
        return Ok("not connected".into());
    }
    let active = format!("{manager}.Connection.Active");
    Ok(get(path.as_str(), &active, "Id")?.try_into()?)
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn bluetooth() -> Result<String> {
    let reply = system()?.call_method(
        Some("org.bluez"),
        "/",
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    )?;
    let objects: Objects = reply.body().deserialize()?;
    let mut names: Vec<String> = objects
        .into_values()
        .filter_map(|mut object| object.remove("org.bluez.Device1"))
        .filter(|device| {
            device
                .get("Connected")
                .is_some_and(|on| bool::try_from(on).unwrap_or(false))
        })
        .filter_map(|mut device| String::try_from(device.remove("Alias")?).ok())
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
fn notices() -> Result<Vec<Notice>> {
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
            let network = scope.spawn(|| network().unwrap_or_default());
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
