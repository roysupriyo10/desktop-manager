//! The apps in the tray, and their own menus. `watcher` keeps the list; each app answers for
//! itself, and hands over its menu a level at a time.

use std::collections::HashMap;
use std::thread::{self, sleep};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::attention::app_name;
use crate::bus::{self, property};
use crate::run::Turn;

pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const APP: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
/// The whole menu, which every other item is a part of.
pub const WHOLE: i32 = 0;
/// The app whose windows may come to the front, by the number of its process.
const TURN: &str = "tray";
/// How long an app has to answer before the menu goes on without it.
const PATIENCE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct App {
    pub service: String,
    pub path: String,
    pub name: String,
    /// What it says of itself, such as "You have 3 notifications".
    pub note: String,
    /// Where its menu is, when it has one.
    pub menu: Option<String>,
    /// It has a menu and nothing else.
    pub only_menu: bool,
}

/// A line of an app's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: i32,
    pub label: String,
    /// Whether it can be chosen now.
    pub ready: bool,
    /// Whether it opens a menu of its own.
    pub opens: bool,
    /// Whether it is on, for one that is switched.
    pub on: Option<bool>,
}

/// An item, what is known of it, and its parts.
type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

/// "Slack" for "Slack_status_icon_1", which is all that Chrome's kind of app says.
pub fn name(title: &str, id: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        app_name(id.split("_status_icon_").next().unwrap_or(id))
    } else {
        title.into()
    }
}

/// The words of a tooltip, without its markup, and without the app's name on its own.
pub fn note(name: &str, title: &str, text: &str) -> String {
    let plain = |words: &str| {
        let mut inside = false;
        let mut kept = String::new();
        for letter in words.chars() {
            match letter {
                '<' => inside = true,
                '>' if inside => {
                    inside = false;
                    kept.push(' ');
                },
                _ if inside => {},
                _ => kept.push(letter),
            }
        }
        kept.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let parts = [plain(title), plain(text)].into_iter();
    let parts = parts.filter(|part| !part.is_empty() && !part.eq_ignore_ascii_case(name));
    parts.collect::<Vec<_>>().join(", ")
}

/// "_Quit" as "Quit": a line under a letter is a single "_", and "__" is one to show.
fn plain_label(label: &str) -> String {
    let mut letters = label.chars();
    let mut kept = String::new();
    while let Some(letter) = letters.next() {
        kept.extend(if letter == '_' {
            letters.next()
        } else {
            Some(letter)
        });
    }
    kept.trim().into()
}

impl Item {
    /// None for a line between items, and for what the app hides.
    fn read((id, properties, _): &Layout) -> Option<Self> {
        let text = |name| property::<String>(properties, name).unwrap_or_default();
        let yes = |name| property::<bool>(properties, name).unwrap_or(true);
        let label = plain_label(&text("label"));
        if text("type") == "separator" || !yes("visible") || label.is_empty() {
            return None;
        }
        let state: Option<i32> = property(properties, "toggle-state");
        Some(Self {
            id: *id,
            label,
            ready: yes("enabled"),
            opens: text("children-display") == "submenu",
            on: (!text("toggle-type").is_empty()).then_some(state == Some(1)),
        })
    }
}

fn parts((.., parts): Layout) -> impl Iterator<Item = Layout> {
    parts
        .into_iter()
        .filter_map(|part| Layout::try_from(Value::from(part)).ok())
}

/// The items right under one, as the app orders them.
pub fn items(layout: Layout) -> Vec<Item> {
    parts(layout).filter_map(|part| Item::read(&part)).collect()
}

/// Every item under one, however deep.
fn all(layout: Layout) -> Vec<Item> {
    let mut found = Vec::new();
    for part in parts(layout) {
        found.extend(Item::read(&part));
        found.extend(all(part));
    }
    found
}

/// The item that was chosen: an app may have made its menu anew since, with other numbers.
fn chosen(id: i32, label: &str, now: &[Item]) -> Option<i32> {
    let mut same = now.iter().filter(|item| item.label == label);
    let first = same.next()?;
    let others = same.any(|item| item.id == id);
    Some(if others { id } else { first.id })
}

impl App {
    /// The name it goes by in the watcher's list.
    pub fn address(&self) -> String {
        format!("{}{}", self.service, self.path)
    }

    fn read(bus: &Connection, address: &str) -> Option<Self> {
        let (service, path) = address.split_at(address.find('/')?);
        let properties = bus::properties(bus, service, path, APP).ok()?;
        let text = |name| property::<String>(&properties, name).unwrap_or_default();
        let name = name(&text("Title"), &text("Id"));
        let tooltip: Option<(String, Vec<(i32, i32, Vec<u8>)>, String, String)> = properties
            .get("ToolTip")
            .and_then(|value| Value::from(value.try_clone().ok()?).try_into().ok());
        let (.., title, words) = tooltip.unwrap_or_default();
        let menu: Option<OwnedObjectPath> = property(&properties, "Menu");
        // Some that have none say so with a path that leads nowhere.
        let nowhere = ["/", "/NO_DBUSMENU"];
        Some(Self {
            service: service.into(),
            path: path.into(),
            note: note(&name, &title, &words),
            name,
            menu: menu
                .map(|path| path.to_string())
                .filter(|path| !nowhere.contains(&path.as_str())),
            only_menu: property(&properties, "ItemIsMenu").unwrap_or(false),
        })
    }

    fn layout(&self, bus: &Connection, id: i32, deep: i32) -> Result<Layout> {
        let menu = self.menu.as_deref().context("it has no menu")?;
        let every: Vec<&str> = vec![];
        let service = Some(self.service.as_str());
        let reply = bus.call_method(service, menu, Some(MENU), "GetLayout", &(id, deep, every))?;
        let (_, layout): (u32, Layout) = reply.body().deserialize()?;
        Ok(layout)
    }

    /// A level of its menu, as it is now.
    pub fn items(&self, id: i32) -> Result<Vec<Item>> {
        let bus = bus::session(PATIENCE)?;
        let menu = self.menu.as_deref().context("it has no menu")?;
        // Some fill a level only when they hear that it opens, and others don't know the word.
        let service = Some(self.service.as_str());
        let _ = bus.call_method(service, menu, Some(MENU), "AboutToShow", &(id,));
        Ok(items(self.layout(&bus, id, 1)?))
    }

    /// Chooses an item of its menu.
    pub fn choose(&self, id: i32, label: &str) -> Result<()> {
        let bus = bus::session(Duration::from_secs(5))?;
        let menu = self.menu.as_deref().context("it has no menu")?;
        // The item itself first: a level that is filled as it opens is not in the whole.
        let itself = self.layout(&bus, id, 0).ok();
        let itself = itself.and_then(|layout| Item::read(&layout));
        let id = match itself.filter(|item| item.label == label) {
            Some(item) => item.id,
            None => chosen(id, label, &all(self.layout(&bus, WHOLE, -1)?))
                .with_context(|| format!("\"{label}\" is no longer in its menu"))?,
        };
        let event = (id, "clicked", Value::from(0i32), 0u32);
        self.front(&bus, || {
            let service = Some(self.service.as_str());
            match bus.call_method(service, menu, Some(MENU), "Event", &event) {
                // "Quit" can end it before it answers.
                Ok(_) | Err(zbus::Error::MethodError(..)) => Ok(true),
                Err(error) => Err(error.into()),
            }
        })
        .map(drop)
    }

    /// What a click on its icon does. False where that is no more than its menu.
    pub fn click(&self) -> Result<bool> {
        if self.only_menu {
            return Ok(false);
        }
        let bus = bus::session(Duration::from_secs(5))?;
        self.front(&bus, || {
            let service = Some(self.service.as_str());
            let path = self.path.as_str();
            match bus.call_method(service, path, Some(APP), "Activate", &(0i32, 0i32)) {
                Ok(_) => Ok(true),
                Err(zbus::Error::MethodError(..)) => Ok(false),
                Err(error) => Err(error.into()),
            }
        })
    }

    /// Asks something of the app, and returns whether it does that. Sway lets no window take the
    /// screen by itself, so one that wants to for a moment after this is let through by
    /// `dm watch`.
    fn front(&self, bus: &Connection, ask: impl FnOnce() -> Result<bool>) -> Result<bool> {
        let service = "org.freedesktop.DBus";
        let path = "/org/freedesktop/DBus";
        let question = "GetConnectionUnixProcessID";
        let reply = bus.call_method(Some(service), path, Some(service), question, &self.service);
        let process: u32 = reply
            .map_err(|_| anyhow!("{} is no longer in the tray", self.name))?
            .body()
            .deserialize()?;
        let turn = Turn::take(TURN, &process.to_string())?;
        let done = ask()?;
        if done && turn.is_some() {
            sleep(Duration::from_secs(1));
        }
        Ok(done)
    }
}

/// Whether a window of this process may come to the front.
pub fn wanted(process: i32) -> bool {
    Turn::taken(TURN).is_some_and(|one| one == process.to_string())
}

/// The apps in the tray, by name.
pub fn list() -> Result<Vec<App>> {
    let bus = bus::session(PATIENCE)?;
    let known = bus::properties(&bus, WATCHER, WATCHER_PATH, WATCHER)?;
    let known: Vec<String> = property(&known, "RegisteredStatusNotifierItems").unwrap_or_default();
    let mut apps: Vec<App> = thread::scope(|scope| {
        let bus = &bus;
        let ask = known.iter().map(|app| scope.spawn(|| App::read(bus, app)));
        let asked: Vec<_> = ask.collect();
        let read = asked.into_iter().filter_map(|app| app.join().ok()?);
        read.collect()
    });
    apps.sort_by_key(|app| app.name.to_lowercase());
    Ok(apps)
}

pub fn find(address: &str) -> Result<App> {
    let app = list()?.into_iter().find(|app| app.address() == address);
    app.context("it is no longer in the tray")
}
