//! The menu: what each level lists, and what a choice does.

use std::net::IpAddr;
use std::thread::{self, sleep};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Local};

use crate::addresses::Address;
use crate::apps::{self, App};
use crate::audio::{self, Kind};
use crate::browse::Browser;
use crate::config::Config;
use crate::level::Change;
use crate::network::{self, Lock, Network, Vpn, Wifi};
use crate::paint::Fonts;
use crate::record::{self, Sound, What};
use crate::run::{detached, output, words, Turn};
use crate::screen::{self, Screen};
use crate::state::{Notice, State};
use crate::tray::{self, Item};
use crate::{awake, brightness, clipboard, copies, popup, reminders, shell, window};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Menu {
    Main,
    Apps,
    Sound,
    Light,
    Awake,
    Remind,
    Notifications,
    Clipboard,
    Tray,
    Network,
    Wifi,
    Dns,
    Ip,
    Capture,
    System,
    Shell,
    /// What is heard in a recording. A screen is meant by its place in the list.
    #[value(skip)]
    Record(What, usize),
    /// The password of a network, by its place among those in reach.
    #[value(skip)]
    Password(usize),
    /// A level of the menu of an app in the tray: the app's place, and the item that opens it.
    #[value(skip)]
    Of(usize, i32),
    /// The level of one screen, by its place in the list.
    #[value(skip)]
    Level(usize),
    #[value(skip)]
    Confirm(Power),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    Hibernate,
    LogOut,
    Restart,
    ShutDown,
}

impl Power {
    const ALL: [Power; 6] = [
        Power::Lock,
        Power::Sleep,
        Power::Hibernate,
        Power::LogOut,
        Power::Restart,
        Power::ShutDown,
    ];

    fn label(self) -> &'static str {
        match self {
            Power::Lock => "Lock",
            Power::Sleep => "Sleep",
            Power::Hibernate => "Hibernate",
            Power::LogOut => "Log out",
            Power::Restart => "Restart",
            Power::ShutDown => "Shut down",
        }
    }

    fn tags(self) -> &'static str {
        match self {
            Power::Lock => "screen password away",
            Power::Sleep => "suspend standby",
            Power::Hibernate => "suspend disk",
            Power::LogOut => "logout sign exit quit sway",
            Power::Restart => "reboot",
            Power::ShutDown => "shutdown power turn off halt",
        }
    }

    /// What closes open work is asked about first.
    fn closes_work(self) -> bool {
        matches!(self, Power::LogOut | Power::Restart | Power::ShutDown)
    }

    fn command(self) -> &'static [&'static str] {
        match self {
            Power::Lock => &["loginctl", "lock-session"],
            Power::Sleep => &["systemctl", "suspend-then-hibernate"],
            Power::Hibernate => &["systemctl", "hibernate"],
            Power::LogOut => &["swaymsg", "exit"],
            Power::Restart => &["systemctl", "reboot"],
            Power::ShutDown => &["systemctl", "poweroff"],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Open(Menu),
    App(App),
    /// A program with a window.
    Start(Vec<String>),
    /// A program for the terminal.
    Terminal(&'static str),
    Use(Kind, String),
    Mute(Kind),
    /// The new level of the speaker or mic in use.
    Volume(Kind, u8),
    /// A screen and its new level.
    Light(String, u8),
    /// A notification that waits: what clicking it does.
    Notice(u32),
    /// An app in the tray without a menu: what clicking it does.
    Click(tray::App),
    /// An item of an app's own menu, by its number and its label.
    Choose(tray::App, i32, String),
    Copy(String),
    /// All that was copied.
    Forget,
    /// A Wi-Fi network, and its password when it is new and wants one.
    Join(Vec<u8>, Option<String>),
    /// Whether Wi-Fi is switched on.
    Radio(bool),
    /// The DNS servers to use. None: those the network names.
    Dns(Vec<IpAddr>),
    Vpn(bool),
    Awake(Option<u32>),
    Sleepy,
    Remind(String),
    Cancel(String),
    Capture(&'static str),
    /// What, what is heard, and the connector when it is a screen.
    Record(What, Sound, Option<String>),
    EndRecording,
    Power(Power),
    /// A command, and whether it gets a terminal.
    Shell(String, bool),
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub hint: String,
    pub action: Action,
    /// The one in use now.
    pub tick: bool,
    /// Found by typing, and not listed before.
    pub deep: bool,
    /// Other words it is found by.
    pub tags: String,
}

fn row(label: &str, hint: impl Into<String>, action: Action) -> Row {
    Row {
        label: label.into(),
        hint: hint.into(),
        action,
        tick: false,
        deep: false,
        tags: String::new(),
    }
}

impl Row {
    fn tags(self, tags: &str) -> Self {
        Self {
            tags: tags.into(),
            ..self
        }
    }
}

fn deep(row: Row) -> Row {
    Row { deep: true, ..row }
}

fn power(power: Power, hint: &str) -> Row {
    let action = if power.closes_work() {
        Action::Open(Menu::Confirm(power))
    } else {
        Action::Power(power)
    };
    row(power.label(), hint, action).tags(power.tags())
}

fn count(many: usize) -> String {
    if many == 0 {
        String::new()
    } else {
        many.to_string()
    }
}

const CAPTURES: [(&str, &str); 4] = [
    ("Copy an area", "area-clipboard"),
    ("Copy the screens", "full-clipboard"),
    ("Save an area", "area-file"),
    ("Save the screens", "full-file"),
];

impl Menu {
    pub fn path(self) -> &'static str {
        match self {
            Menu::Main => "~",
            Menu::Apps => "~/apps",
            Menu::Sound => "~/sound",
            Menu::Light | Menu::Level(_) => "~/light",
            Menu::Awake => "~/stay awake",
            Menu::Remind => "~/remind me",
            Menu::Notifications => "~/notifications",
            Menu::Clipboard => "~/clipboard",
            Menu::Tray | Menu::Of(..) => "~/tray",
            Menu::Network => "~/network",
            Menu::Wifi | Menu::Password(_) => "~/network/wifi",
            Menu::Dns => "~/network/dns",
            Menu::Ip => "~/network/ip",
            Menu::Capture => "~/capture",
            Menu::Record(What::Area, _) => "~/capture/record an area",
            Menu::Record(What::Screen, _) => "~/capture/record the screen",
            Menu::Record(What::Sound, _) => "~/capture/record sound",
            Menu::System => "~/system",
            Menu::Shell => "~",
            Menu::Confirm(Power::LogOut) => "~/system/log out?",
            Menu::Confirm(Power::Restart) => "~/system/restart?",
            Menu::Confirm(_) => "~/system/shut down?",
        }
    }

    /// The one to open instead: with one screen there is nothing to pick first.
    fn within(self, state: &State) -> Self {
        match self {
            Menu::Light if state.screens.len() == 1 => Menu::Level(0),
            menu => menu,
        }
    }

    pub fn suggestion(self) -> &'static str {
        match self {
            Menu::Remind => "25m check build",
            Menu::Level(_) => "a percentage, such as 65",
            Menu::Sound => "type to search, or a percentage such as 40",
            Menu::Password(_) => "its password, Tab shows it",
            Menu::Dns => "type to search, or an address such as 9.9.9.9",
            Menu::Ip | Menu::Clipboard => "type to search, Enter copies",
            Menu::Shell => "a command, or part of one you ran before",
            Menu::Main => "type to search, volume 40, ! to run a command",
            _ => "type to search",
        }
    }

    pub fn rows(self, state: &State, now: DateTime<Local>) -> Vec<Row> {
        match self {
            Menu::Main => main_rows(state, now),
            Menu::Apps => state.apps.iter().map(|app| app_row(app, "")).collect(),
            Menu::Sound => {
                let list = |kind, what: &'static str, devices: &[audio::Device]| {
                    let line = move |device: &audio::Device| {
                        let hint = format!("{what}, {}", loudness(device));
                        let action = Action::Use(kind, device.name.clone());
                        Row {
                            tick: device.current,
                            ..row(&device.label, hint, action)
                        }
                    };
                    devices.iter().map(line).collect::<Vec<_>>()
                };
                let mut rows = list(Kind::Speaker, "speaker", &state.speakers);
                rows.extend(list(Kind::Mic, "mic", &state.mics));
                rows.extend(mute_rows(state));
                rows
            },
            Menu::Light => state.screens.iter().enumerate().map(screen_row).collect(),
            Menu::Level(place) => state.screens.get(place).map(levels).unwrap_or_default(),
            Menu::Awake => {
                let mut rows = Vec::new();
                if let Some(until) = &state.awake {
                    rows.push(row("Let it sleep", until, Action::Sleepy));
                }
                rows.push(row("30 min", "", Action::Awake(Some(30))));
                rows.push(row("1 hour", "", Action::Awake(Some(60))));
                rows.push(row("2 hours", "", Action::Awake(Some(120))));
                rows.push(row("Until I turn it off", "", Action::Awake(None)));
                rows
            },
            Menu::Remind => {
                let mut rows: Vec<Row> = state
                    .reminders
                    .iter()
                    .map(|reminder| {
                        let hint = format!("{}, Enter cancels", reminders::wait(reminder.due, now));
                        row(&reminder.text, hint, Action::Cancel(reminder.unit.clone()))
                    })
                    .collect();
                for (label, time) in [("5 min", "5m"), ("15 min", "15m"), ("1 hour", "1h")] {
                    rows.push(row(label, "", Action::Remind(time.into())));
                }
                rows
            },
            Menu::Notifications => state.notices.iter().map(notice_row).collect(),
            Menu::Tray => state.tray.iter().enumerate().map(tray_row).collect(),
            Menu::Network => network_rows(&state.network),
            Menu::Wifi => wifi_rows(&state.network),
            // An app is asked for its own when it opens.
            Menu::Password(_) | Menu::Of(..) => vec![],
            Menu::Ip => state.network.addresses.iter().map(address_row).collect(),
            Menu::Dns => dns_rows(&state.network),
            Menu::Capture => {
                let shots = CAPTURES.iter();
                let shots = shots.map(|(label, mode)| {
                    let action = Action::Capture(mode);
                    row(label, "", action).tags(SHOT)
                });
                let record = record_rows(state, now).into_iter();
                // Only what ends a recording comes before the pictures.
                if state.recording.is_some() {
                    record.chain(shots).collect()
                } else {
                    shots.chain(record).collect()
                }
            },
            Menu::Record(what, place) => {
                let on = state.screens.get(place).map(|(on, _)| on.connector.clone());
                let on = on.filter(|_| what == What::Screen);
                let line = |sound: Sound| {
                    let action = Action::Record(what, sound, on.clone());
                    row(sound.label(), "", action)
                };
                let sounds = record::sounds(what, state.heard);
                sounds.into_iter().map(line).collect()
            },
            Menu::System => Power::ALL.iter().map(|one| power(*one, "")).collect(),
            Menu::Clipboard => copy_rows(&state.copies),
            Menu::Shell => state
                .history
                .iter()
                .map(|command| shell_row(command))
                .collect(),
            Menu::Confirm(power) => vec![
                row("No, go back", "", Action::Open(Menu::System)),
                row(
                    &format!("Yes, {}", power.label().to_lowercase()),
                    "",
                    Action::Power(power),
                ),
            ],
        }
    }
}

/// Enter runs it with no window, and Shift+Enter in a terminal.
pub fn shell_row(command: &str) -> Row {
    row(
        &command.replace('\n', " ↳ "),
        "",
        Action::Shell(command.into(), false),
    )
}

/// Enter on one that still waits does what clicking it does.
fn notice_row(notice: &Notice) -> Row {
    let (app, title) = notice.head();
    let parts = [title, notice.body.trim()].into_iter();
    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let words = parts.join(": ").replace('\n', " ");
    if notice.waiting {
        row(app, format!("waiting, {words}"), Action::Notice(notice.id))
    } else {
        row(app, words, Action::Nothing)
    }
}

fn tray_row((place, app): (usize, &tray::App)) -> Row {
    let action = match app.menu {
        Some(_) => Action::Open(Menu::Of(place, tray::WHOLE)),
        None => Action::Click(app.clone()),
    };
    row(&app.name, &app.note, action).tags("tray")
}

/// The lines of an app's own menu.
pub fn item_rows(place: usize, app: &tray::App, items: &[Item]) -> Vec<Row> {
    let line = |item: &Item| {
        let (hint, action) = match (item.ready, item.opens, item.on) {
            (false, ..) => ("not now", Action::Nothing),
            (_, true, _) => ("›", Action::Open(Menu::Of(place, item.id))),
            (.., on) => {
                let choose = Action::Choose(app.clone(), item.id, item.label.clone());
                (on.map_or("", |on| if on { "on" } else { "off" }), choose)
            },
        };
        Row {
            tick: item.on == Some(true),
            ..row(&item.label, hint, action)
        }
    };
    items.iter().map(line).collect()
}

fn app_row(app: &App, hint: &str) -> Row {
    row(&app.name, hint, Action::App(app.clone())).tags(&app.tags)
}

fn main_rows(state: &State, now: DateTime<Local>) -> Vec<Row> {
    let speaker = state
        .speakers
        .iter()
        .find(|device| device.current)
        .map(|device| format!("{} {}", device.label, loudness(device)));
    let waiting = match state.reminders.len() {
        0 => String::new(),
        many => format!("{many} waiting"),
    };
    let open = |label, hint: &str, menu| row(label, hint, Action::Open(menu));
    let on = state.screens.first();
    let light = on.map(|(screen, level)| match level {
        Some(level) => format!("{} {level}%", screen.label),
        None => screen.label.clone(),
    });
    let on = on.map_or("", |(screen, _)| screen.label.as_str());
    let awake = state.awake.as_deref().unwrap_or("off");
    let notices = count(state.notices.len());
    let battery = state.battery.map(|battery| {
        let word = if battery.charging { ", charging" } else { "" };
        format!("battery {}%{word}", battery.level)
    });
    let mut rows = vec![
        open("Apps", "", Menu::Apps).tags("programs launch start"),
        open("Sound", &speaker.unwrap_or_default(), Menu::Sound)
            .tags("audio volume speaker headphones mic microphone output input"),
        open(
            "Light",
            &light.unwrap_or_default(),
            Menu::Light.within(state),
        )
        .tags("brightness dim screen backlight monitor lamp"),
        open("Stay awake", awake, Menu::Awake).tags("caffeine caffeinate sleep idle inhibit"),
        open("Remind me", &waiting, Menu::Remind).tags("reminder timer alarm notify later"),
        open("Notifications", &notices, Menu::Notifications).tags("pings messages history missed"),
        open("Clipboard", "", Menu::Clipboard).tags("copied copies paste history"),
        open("Network", &network_words(&state.network), Menu::Network)
            .tags("internet ethernet connection"),
        row("Bluetooth", &state.bluetooth, Action::Terminal("bluetui"))
            .tags("devices pair headset mouse keyboard bt"),
        row("Display", on, Action::Start(words(&["wdisplays"])))
            .tags("monitor screen arrange resolution scale layout displays"),
        open("Capture", "", Menu::Capture)
            .tags("screenshot screen picture grab record video sound"),
        power(Power::Lock, ""),
        open("System", &battery.unwrap_or_default(), Menu::System).tags("power session battery"),
    ];
    if !state.tray.is_empty() {
        let names: Vec<&str> = state.tray.iter().map(|app| app.name.as_str()).collect();
        let tray = open("Tray", &names.join(", "), Menu::Tray).tags("systray icons background");
        let network = |row: &Row| row.action == Action::Open(Menu::Network);
        let place = rows.iter().position(network).unwrap_or(rows.len());
        rows.insert(place, tray);
    }
    // "Display" opens wdisplays already, so its own entry would only be the same thing twice.
    let own = |app: &&App| {
        app.command
            .first()
            .is_some_and(|program| program.ends_with("wdisplays"))
    };
    rows.extend(
        state
            .apps
            .iter()
            .filter(|app| !own(app))
            .map(|app| deep(app_row(app, "app"))),
    );
    let tray = state.tray.iter().enumerate().map(tray_row);
    rows.extend(tray.map(|row| {
        let hint = [row.hint.as_str(), "tray"].into_iter();
        let hint = hint.filter(|part| !part.is_empty()).collect::<Vec<_>>();
        deep(Row {
            hint: hint.join(", "),
            ..row
        })
    }));
    let others = Power::ALL.into_iter().filter(|one| *one != Power::Lock);
    rows.extend(others.map(|one| deep(power(one, "System"))));
    rows.extend(
        CAPTURES
            .iter()
            .map(|(label, mode)| deep(row(label, "Capture", Action::Capture(mode)).tags(SHOT))),
    );
    // What ends a recording is at the top; what starts one is found by typing.
    let record = record_rows(state, now);
    if state.recording.is_some() {
        rows.splice(0..0, record);
    } else {
        rows.extend(record.into_iter().map(deep));
    }
    let light =
        |(screen, _): &(Screen, Option<u8>)| LEVELS.map(|level| deep(light_row(screen, level)));
    rows.extend(state.screens.iter().flat_map(light));
    rows.extend(mute_rows(state).into_iter().map(deep));
    rows.extend(network_deep(&state.network));
    rows
}

/// The connection in use, and the VPN while it is on.
pub fn network_words(network: &Network) -> String {
    let link = match (&network.link, network.radio) {
        (Some(link), _) => &link.name,
        (None, Some(_)) => "not connected",
        // No Wi-Fi card, or no answer.
        (None, None) => return String::new(),
    };
    match network.vpn {
        Some(Vpn::On) => format!("{link}, VPN on"),
        Some(Vpn::TurningOn) => format!("{link}, VPN connecting"),
        _ => link.into(),
    }
}

fn network_rows(network: &Network) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(on) = network.radio {
        let current = network.nearby.iter().find(|wifi| wifi.current);
        let hint = match current {
            Some(wifi) => format!("{} {}%", wifi.name(), wifi.strength),
            None if on => "not connected".into(),
            None => "off".into(),
        };
        rows.push(row("Wi-Fi", hint, Action::Open(Menu::Wifi)).tags("wifi wireless internet"));
    }
    if let Some(link) = &network.link {
        let hint = network::resolver(&link.dns);
        rows.push(row("DNS", hint, Action::Open(Menu::Dns)).tags("resolver nameserver"));
    }
    rows.extend(vpn_row(network));
    if let Some(first) = network.addresses.first() {
        let hint = first.ip.to_string();
        rows.push(row("IP addresses", hint, Action::Open(Menu::Ip)).tags("copy interfaces"));
    }
    rows.push(row("Edit connections", "nmtui", Action::Terminal("nmtui")).tags("forget password"));
    rows
}

fn vpn_row(network: &Network) -> Option<Row> {
    let on = ("Turn the VPN on", Action::Vpn(true));
    let off = ("Turn the VPN off", Action::Vpn(false));
    let setup = Action::Shell("sudo cyberghostvpn --setup".into(), true);
    let ((label, action), hint) = match network.vpn? {
        Vpn::New => (("Set up the VPN", setup), "asks for your CyberGhost login"),
        Vpn::Off => (on, "off now"),
        Vpn::TurningOff => (on, "turning off"),
        Vpn::TurningOn => (off, "connecting"),
        Vpn::On => (off, "on now"),
    };
    Some(row(label, hint, action).tags("network cyberghost tunnel privacy"))
}

fn wifi_rows(network: &Network) -> Vec<Row> {
    let mut rows: Vec<Row> = network.nearby.iter().enumerate().map(wifi_row).collect();
    rows.extend(radio_row(network));
    rows
}

fn wifi_row((place, wifi): (usize, &Wifi)) -> Row {
    let join = Action::Join(wifi.ssid.clone(), None);
    let ask = Action::Open(Menu::Password(place));
    let (more, action) = match (wifi.current, wifi.saved, wifi.lock) {
        (true, ..) => ("", Action::Nothing),
        (_, true, _) => (", saved", join),
        (.., Lock::Password | Lock::Wpa3) => ("", ask),
        (.., Lock::Open | Lock::Owe) => (", open", join),
        (.., Lock::Other) => (", a kind of login this menu can't do", Action::Nothing),
    };
    let hint = format!("{}%{more}", wifi.strength);
    Row {
        tick: wifi.current,
        ..row(&wifi.name(), hint, action).tags("wifi")
    }
}

fn radio_row(network: &Network) -> Option<Row> {
    let on = network.radio?;
    let label = if on {
        "Turn Wi-Fi off"
    } else {
        "Turn Wi-Fi on"
    };
    Some(row(label, "", Action::Radio(!on)).tags("wifi wireless flight airplane"))
}

/// One line of it. Enter copies it again, whole.
fn copy_row(text: &String) -> Row {
    let start: String = text.trim_start().chars().take(400).collect();
    let label = start.trim_end().replace('\n', " ↳ ").replace('\t', " ");
    row(&label, "", Action::Copy(text.clone()))
}

fn copy_rows(copies: &[String]) -> Vec<Row> {
    if copies.is_empty() {
        return vec![row("Nothing copied yet", "", Action::Nothing)];
    }
    let mut rows: Vec<Row> = copies.iter().map(copy_row).collect();
    rows.push(row("Forget all of these", "", Action::Forget).tags("clear delete"));
    rows
}

/// Enter copies it.
fn address_row(address: &Address) -> Row {
    let copy = Action::Copy(address.ip.to_string());
    row(&address.interface, address.ip.to_string(), copy).tags("ip address copy")
}

/// Automatic, those with a name, and the person's own when they are none of these.
fn dns_rows(network: &Network) -> Vec<Row> {
    let Some(link) = &network.link else {
        return vec![row("Not connected", "", Action::Nothing)];
    };
    let now = network::resolver(&link.dns);
    let one = |label: &str, hint: String, servers: Vec<IpAddr>| Row {
        tick: now == label.to_lowercase() || now == label,
        ..row(label, hint, Action::Dns(servers)).tags("dns")
    };
    let hint = if link.dns.is_empty() {
        link.servers.join(", ")
    } else {
        format!("from {}", link.name)
    };
    let mut rows = vec![one("Automatic", hint, vec![])];
    for (name, servers) in network::RESOLVERS {
        let hint = servers[..2].join(", ");
        let servers = servers.iter().filter_map(|server| server.parse().ok());
        rows.push(one(name, hint, servers.collect()));
    }
    if !rows.iter().any(|row| row.tick) {
        rows.push(Row {
            tick: true,
            ..row(&now, "your own", Action::Nothing)
        });
    }
    rows
}

/// What typing finds from the first page: the parts of Network, what can be switched, and the
/// saved networks in reach.
fn network_deep(network: &Network) -> Vec<Row> {
    let mut rows = network_rows(network);
    if network.link.is_some() {
        let others = dns_rows(network).into_iter().filter(|row| !row.tick);
        rows.extend(others.map(|row| Row {
            label: format!("DNS {}", row.label),
            ..row
        }));
    }
    let far = network.addresses.iter().filter(|address| !address.near);
    rows.extend(far.map(address_row).map(|row| Row {
        label: format!("IP {}", row.label),
        ..row
    }));
    rows.extend(radio_row(network));
    let saved = |(_, wifi): &(usize, &Wifi)| wifi.saved && !wifi.current;
    let nearby = network.nearby.iter().enumerate().filter(saved);
    rows.extend(nearby.map(wifi_row));
    rows.into_iter().map(deep).collect()
}

/// What can be recorded, or while that goes on, what ends it.
fn record_rows(state: &State, now: DateTime<Local>) -> Vec<Row> {
    const TAGS: &str = "recorder video capture audio screencast";
    if let Some(since) = state.recording {
        let hint = record::length(since, now);
        return vec![row("Stop recording", hint, Action::EndRecording).tags(TAGS)];
    }
    let open = |label: &str, hint: &str, what, place| {
        row(label, hint, Action::Open(Menu::Record(what, place))).tags(TAGS)
    };
    let mut rows = What::ALL
        .map(|what| open(what.label(), "", what, 0))
        .to_vec();
    // The one in use is "the screen", and with more of them each other has its line after it.
    let others = state.screens.iter().enumerate().skip(1);
    let others = others.map(|(place, (screen, _))| {
        let label = format!("Record {}", screen.label);
        open(&label, "the other screen", What::Screen, place)
    });
    rows.splice(1..1, others);
    if let (Some((screen, _)), true) = (state.screens.first(), state.screens.len() > 1) {
        rows[0].hint = screen.label.clone();
    }
    rows
}

const SHOT: &str = "screenshot picture grab";
const LEVELS: [u8; 6] = [100, 80, 60, 40, 20, 5];

pub fn light_row(screen: &Screen, level: u8) -> Row {
    let action = Action::Light(screen.connector.clone(), level);
    row(&format!("{} {level}%", screen.label), "light", action)
        .tags("brightness dim screen backlight")
}

fn screen_row((place, (screen, level)): (usize, &(Screen, Option<u8>))) -> Row {
    let level = level.map(|level| format!("{level}%")).unwrap_or_default();
    row(&screen.label, level, Action::Open(Menu::Level(place)))
}

/// The levels to pick for a screen, when none is typed.
fn levels((screen, now): &(Screen, Option<u8>)) -> Vec<Row> {
    let one = |level: u8| Row {
        label: format!("{level}%"),
        hint: String::new(),
        tick: *now == Some(level),
        ..light_row(screen, level)
    };
    LEVELS.map(one).into()
}

fn loudness(device: &audio::Device) -> String {
    if device.muted {
        "muted".into()
    } else {
        format!("{}%", device.level)
    }
}

fn mute_rows(state: &State) -> Vec<Row> {
    let one = |kind, devices: &[audio::Device], what: &str| {
        let device = devices.iter().find(|device| device.current)?;
        let word = if device.muted { "Unmute" } else { "Mute" };
        let label = format!("{word} the {what}");
        Some(row(&label, &device.label, Action::Mute(kind)).tags("sound audio silence volume"))
    };
    let speaker = one(Kind::Speaker, &state.speakers, "sound");
    speaker
        .into_iter()
        .chain(one(Kind::Mic, &state.mics, "mic"))
        .collect()
}

/// Changes the speaker or the mic in use, and shows how it is then.
pub fn sound(kind: Kind, change: Change, config: &Config) -> Result<()> {
    let device = audio::change(kind, change, config)?;
    let shown = (!device.muted).then_some(device.level);
    popup::level(kind.word(), &device.label, shown, config)
}

/// Does what was chosen.
fn act(action: Action, config: &Config) -> Result<()> {
    match action {
        // The menu itself opens its levels.
        Action::Open(_) | Action::Nothing => {},
        Action::App(app) => apps::open(&app, config)?,
        Action::Start(command) => detached(&command, None)?,
        Action::Terminal(program) => {
            detached(&[config.terminal.clone(), words(&[program])].concat(), None)?;
        },
        Action::Use(kind, name) => {
            audio::choose(kind, &name)?;
            let device = audio::list(kind)?
                .into_iter()
                .find(|device| device.name == name);
            let device = device.context("the device went away")?;
            let level = (!device.muted).then_some(device.level);
            popup::level(kind.word(), &device.label, level, config)?;
        },
        Action::Mute(kind) => sound(kind, Change::Mute, config)?,
        Action::Volume(kind, level) => sound(kind, Change::To(level), config)?,
        Action::Light(connector, level) => {
            let screen = screen::all()?
                .into_iter()
                .find(|screen| screen.connector == connector);
            let screen = screen.context("the screen went away")?;
            if let Some((name, level)) =
                brightness::change(Some(screen), Change::To(level), config)?
            {
                popup::level("Light", &name, Some(level), config)?;
            }
        },
        Action::Notice(id) => {
            output("makoctl", &["invoke", "-n", &id.to_string()])?;
        },
        Action::Click(app) => {
            app.click()?;
        },
        Action::Choose(app, id, label) => app.choose(id, &label)?,
        Action::Copy(text) => {
            clipboard::copy(&text)?;
            let start: String = copy_row(&text).label.chars().take(80).collect();
            popup::message("Copied", &start, false)?;
        },
        Action::Forget => {
            copies::forget()?;
            popup::message("Clipboard", "all forgotten", false)?;
        },
        Action::Join(ssid, password) => {
            let name = String::from_utf8_lossy(&ssid);
            popup::during("Wi-Fi", &format!("connecting to {name}"), || {
                Ok(match network::join(&ssid, password.as_deref()) {
                    Ok(()) => format!("connected to {name}"),
                    Err(error) => format!("not connected to {name}: {error:#}"),
                })
            })?;
        },
        Action::Radio(on) => {
            network::set_radio(on)?;
            popup::message("Wi-Fi", if on { "on" } else { "off" }, false)?;
        },
        Action::Dns(servers) => {
            let name = network::set_dns(&servers)?;
            let servers: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
            let resolver = network::resolver(&servers);
            popup::message("DNS", &format!("{resolver}, on {name}"), false)?;
        },
        Action::Vpn(on) => {
            let begun = if on { "connecting" } else { "disconnecting" };
            popup::during("VPN", begun, || network::set_vpn(on))?;
        },
        Action::Awake(minutes) => popup::message("Stay awake", &awake::start(minutes)?, false)?,
        Action::Sleepy => {
            awake::stop()?;
            popup::message("Stay awake", "off", false)?;
        },
        Action::Remind(text) => {
            let reminder = reminders::add(&text)?;
            let when = reminders::wait(reminder.due, Local::now());
            popup::message("Reminder set", &format!("{when}: {}", reminder.text), false)?;
        },
        Action::Cancel(unit) => {
            reminders::cancel(&unit)?;
            popup::message("Reminder", "cancelled", false)?;
        },
        Action::Capture(mode) => {
            // The menu's window is gone by now; the screen still has to be drawn without it.
            sleep(Duration::from_millis(60));
            let home = dirs::home_dir().context("no home folder")?;
            let script = home.join(".config/sway/scripts/screenshot.sh");
            detached(&[script.to_string_lossy().into_owned(), mode.into()], None)?;
        },
        Action::Record(what, sound, on) => {
            // As above.
            sleep(Duration::from_millis(60));
            record::start(what, sound, on)?;
        },
        Action::EndRecording => record::stop()?,
        Action::Shell(command, window) => shell::run(&command, window, config)?,
        Action::Power(power) => detached(&words(power.command()), None)?,
    }
    Ok(())
}

/// Only one menu at a time: the shortcut closes the one that is open.
fn only_one() -> Result<Option<Turn>> {
    let turn = Turn::take("menu", &std::process::id().to_string())?;
    if turn.is_none() {
        let menu = Turn::taken("menu").and_then(|menu| menu.parse::<i32>().ok());
        if let Some(menu) = menu {
            // SAFETY: a plain signal, to the menu that has the turn.
            unsafe { libc::kill(menu, libc::SIGTERM) };
        }
    }
    Ok(turn)
}

/// A click on an app in the bar: what its icon would do, or else its menu.
pub fn click(address: &str, config: &Config) -> Result<()> {
    if tray::find(address)?.click()? {
        return Ok(());
    }
    open(Menu::Tray, Some(address), config)
}

/// Opens at `first`, or at the menu of the app in the tray with that address.
pub fn open(first: Menu, app: Option<&str>, config: &Config) -> Result<()> {
    let Some(lock) = only_one()? else {
        return Ok(());
    };
    // Everything the first picture needs is read while the window opens, so it appears complete.
    let state = thread::spawn(State::read);
    let fonts = thread::spawn(Fonts::load);
    let scale = screen::focused().ok().map(|screen| screen.scale);
    let tags = config.tags.clone();
    let app = app.map(str::to_owned);
    let ready = move || {
        let state = state
            .join()
            .map_err(|_| anyhow!("reading how things are"))?;
        let its = |one: &tray::App| Some(one.address()) == app;
        let first = match state.tray.iter().position(its) {
            Some(place) => Menu::Of(place, tray::WHOLE),
            None => first.within(&state),
        };
        let fonts = fonts.join().map_err(|_| anyhow!("reading the fonts"))??;
        Ok((Browser::new(first, state, Local::now(), tags), fonts))
    };
    let chosen = window::show(ready, scale)?;
    // Closed: the shortcut opens a new one from here on, whatever the choice still does.
    drop(lock);
    chosen.map_or(Ok(()), |action| act(action, config))
}
