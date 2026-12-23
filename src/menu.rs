//! The menu: what each level lists, and what a choice does.

use std::fs::OpenOptions;
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};

use crate::apps::{self, App};
use crate::audio::{self, Kind};
use crate::config::Config;
use crate::run::{detached, words};
use crate::state::State;
use crate::wofi::{ask, Answer, Line};
use crate::{awake, popup, reminders};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Menu {
    Main,
    Apps,
    Sound,
    Awake,
    Remind,
    Notifications,
    Capture,
    System,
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
    Awake(Option<u32>),
    Sleepy,
    Remind(String),
    Cancel(String),
    Capture(&'static str),
    Power(Power),
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub hint: String,
    pub action: Action,
}

fn row(label: &str, hint: impl Into<String>, action: Action) -> Row {
    Row {
        label: label.into(),
        hint: hint.into(),
        action,
    }
}

fn power(power: Power, hint: &str) -> Row {
    let action = if power.closes_work() {
        Action::Open(Menu::Confirm(power))
    } else {
        Action::Power(power)
    };
    row(power.label(), hint, action)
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
    fn prompt(self) -> String {
        match self {
            Menu::Main => "~ $ type to search".into(),
            Menu::Apps => "~/apps $ type to search".into(),
            Menu::Sound => "~/sound $".into(),
            Menu::Awake => "~/stay awake $".into(),
            Menu::Remind => "~/remind me $ 25m check build".into(),
            Menu::Notifications => "~/notifications $ type to search".into(),
            Menu::Capture => "~/capture $".into(),
            Menu::System => "~/system $".into(),
            Menu::Confirm(power) => format!("~/system $ {}?", power.label().to_lowercase()),
        }
    }

    pub fn rows(self, state: &State, now: DateTime<Local>) -> Vec<Row> {
        match self {
            Menu::Main => main_rows(state),
            Menu::Apps => state.apps.iter().map(|app| app_row(app, "")).collect(),
            Menu::Sound => {
                let list = |kind, hint: &'static str, devices: &[audio::Device]| {
                    let line = move |device: &audio::Device| {
                        let tick = if device.current { ", in use" } else { "" };
                        let action = Action::Use(kind, device.name.clone());
                        row(&device.label, format!("{hint}{tick}"), action)
                    };
                    devices.iter().map(line).collect::<Vec<_>>()
                };
                let mut rows = list(Kind::Speaker, "speaker", &state.speakers);
                rows.extend(list(Kind::Mic, "mic", &state.mics));
                rows
            },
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
            Menu::Notifications => state
                .notices
                .iter()
                .map(|notice| {
                    let parts = [notice.summary.trim(), notice.body.trim()];
                    let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
                    let app = if notice.app_name.is_empty() {
                        "App"
                    } else {
                        &notice.app_name
                    };
                    row(app, parts.join(": "), Action::Nothing)
                })
                .collect(),
            Menu::Capture => CAPTURES
                .iter()
                .map(|(label, mode)| row(label, "", Action::Capture(mode)))
                .collect(),
            Menu::System => Power::ALL.iter().map(|one| power(*one, "")).collect(),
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

fn app_row(app: &App, hint: &str) -> Row {
    row(&app.name, hint, Action::App(app.clone()))
}

fn main_rows(state: &State) -> Vec<Row> {
    let speaker = state
        .speakers
        .iter()
        .find(|device| device.current)
        .map(|device| {
            let level = if device.muted {
                "muted".into()
            } else {
                format!("{}%", device.level)
            };
            format!("{} {level}", device.label)
        });
    let waiting = match state.reminders.len() {
        0 => String::new(),
        many => format!("{many} waiting"),
    };
    let mut rows = vec![
        row("Apps", "", Action::Open(Menu::Apps)),
        row(
            "Sound",
            speaker.unwrap_or_default(),
            Action::Open(Menu::Sound),
        ),
        row(
            "Stay awake",
            state.awake.clone().unwrap_or("off".into()),
            Action::Open(Menu::Awake),
        ),
        row("Remind me", waiting, Action::Open(Menu::Remind)),
        row(
            "Notifications",
            count(state.notices.len()),
            Action::Open(Menu::Notifications),
        ),
        row("Network", &state.network, Action::Terminal("nmtui")),
        row("Bluetooth", &state.bluetooth, Action::Terminal("bluetui")),
        row(
            "Display",
            &state.screen,
            Action::Start(words(&["wdisplays"])),
        ),
        row("Capture", "", Action::Open(Menu::Capture)),
        row("System", &state.battery, Action::Open(Menu::System)),
    ];
    rows.extend(state.apps.iter().map(|app| app_row(app, "app")));
    rows.extend(Power::ALL.iter().map(|one| power(*one, "System")));
    rows.extend(
        CAPTURES
            .iter()
            .map(|(label, mode)| row(label, "Capture", Action::Capture(mode))),
    );
    rows
}

/// Does what was chosen. Returns the level to show next, if any.
fn act(action: Action, config: &Config) -> Result<Option<Menu>> {
    match action {
        Action::Open(menu) => return Ok(Some(menu)),
        Action::Nothing => {},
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
            // The menu's last frame must be off the screen before the picture is taken.
            sleep(Duration::from_millis(150));
            let home = dirs::home_dir().context("no home folder")?;
            let script = home.join(".config/sway/scripts/screenshot.sh");
            detached(&[script.to_string_lossy().into_owned(), mode.into()], None)?;
        },
        Action::Power(power) => detached(&words(power.command()), None)?,
    }
    Ok(None)
}

/// Only one menu at a time: the shortcut closes the one that is open.
fn only_one() -> Result<Option<std::fs::File>> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("no runtime folder")?;
    let path = std::path::Path::new(&runtime).join("dm-menu.lock");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    // SAFETY: the file is open for the whole call, and flock takes no pointers.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        file.set_len(0)?;
        file.rewind()?;
        write!(file, "{}", std::process::id())?;
        return Ok(Some(file));
    }
    let mut group = String::new();
    file.read_to_string(&mut group)?;
    if let Ok(group) = group.trim().parse::<i32>() {
        // SAFETY: a plain signal; the menu made itself the leader of its own group.
        unsafe { libc::kill(-group, libc::SIGTERM) };
    }
    Ok(None)
}

pub fn open(first: Menu, config: &Config) -> Result<()> {
    // SAFETY: makes this process the leader of its group, so that closing the menu ends wofi too.
    unsafe { libc::setpgid(0, 0) };
    let Some(_lock) = only_one()? else {
        return Ok(());
    };
    let mut path = vec![first];
    while let Some(menu) = path.last().copied() {
        let state = State::read();
        let rows = menu.rows(&state, Local::now());
        let lines: Vec<Line> = rows
            .iter()
            .map(|row| Line {
                label: &row.label,
                hint: &row.hint,
            })
            .collect();
        let action = match ask(&menu.prompt(), &lines)? {
            Answer::Line(place) => rows[place].action.clone(),
            Answer::Typed(text) if menu == Menu::Remind => Action::Remind(text),
            Answer::Typed(_) => Action::Nothing,
            Answer::Left => {
                path.pop();
                continue;
            },
        };
        match act(action, config)? {
            Some(next) => match path.iter().position(|menu| *menu == next) {
                Some(place) => path.truncate(place + 1),
                None => path.push(next),
            },
            None => break,
        }
    }
    Ok(())
}
