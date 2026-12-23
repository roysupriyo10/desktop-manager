//! The menu: what each level lists, and what a choice does.

use std::fs::OpenOptions;
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::thread::{self, sleep};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Local};

use crate::apps::{self, App};
use crate::audio::{self, Kind};
use crate::browse::Browser;
use crate::config::Config;
use crate::paint::Fonts;
use crate::run::{detached, words};
use crate::state::State;
use crate::{awake, popup, reminders, screen, shell, window};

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
    Shell,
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
}

fn row(label: &str, hint: impl Into<String>, action: Action) -> Row {
    Row {
        label: label.into(),
        hint: hint.into(),
        action,
        tick: false,
        deep: false,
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
    pub fn path(self) -> &'static str {
        match self {
            Menu::Main => "~",
            Menu::Apps => "~/apps",
            Menu::Sound => "~/sound",
            Menu::Awake => "~/stay awake",
            Menu::Remind => "~/remind me",
            Menu::Notifications => "~/notifications",
            Menu::Capture => "~/capture",
            Menu::System => "~/system",
            Menu::Shell => "~",
            Menu::Confirm(Power::LogOut) => "~/system/log out?",
            Menu::Confirm(Power::Restart) => "~/system/restart?",
            Menu::Confirm(_) => "~/system/shut down?",
        }
    }

    pub fn suggestion(self) -> &'static str {
        match self {
            Menu::Remind => "25m check build",
            Menu::Shell => "a command, or part of one you ran before",
            Menu::Main => "type to search, ! to run a command",
            _ => "type to search",
        }
    }

    pub fn rows(self, state: &State, now: DateTime<Local>) -> Vec<Row> {
        match self {
            Menu::Main => main_rows(state),
            Menu::Apps => state.apps.iter().map(|app| app_row(app, "")).collect(),
            Menu::Sound => {
                let list = |kind, hint: &'static str, devices: &[audio::Device]| {
                    let line = move |device: &audio::Device| {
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

pub fn shell_row(command: &str) -> Row {
    row(
        &command.replace('\n', " ↳ "),
        "",
        Action::Shell(command.into(), true),
    )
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
    rows.extend(Power::ALL.iter().map(|one| deep(power(*one, "System"))));
    rows.extend(
        CAPTURES
            .iter()
            .map(|(label, mode)| deep(row(label, "Capture", Action::Capture(mode)))),
    );
    rows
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
        Action::Shell(command, window) => shell::run(&command, window, config)?,
        Action::Power(power) => detached(&words(power.command()), None)?,
    }
    Ok(())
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
    let mut menu = String::new();
    file.read_to_string(&mut menu)?;
    if let Ok(menu) = menu.trim().parse::<i32>() {
        // SAFETY: a plain signal, to the menu that holds the lock.
        unsafe { libc::kill(menu, libc::SIGTERM) };
    }
    Ok(None)
}

pub fn open(first: Menu, config: &Config) -> Result<()> {
    let Some(lock) = only_one()? else {
        return Ok(());
    };
    // Everything the first picture needs is read while the window opens, so it appears complete.
    let state = thread::spawn(State::read);
    let fonts = thread::spawn(Fonts::load);
    let scale = screen::focused().ok().map(|screen| screen.scale);
    let ready = move || {
        let state = state
            .join()
            .map_err(|_| anyhow!("reading how things are"))?;
        let fonts = fonts.join().map_err(|_| anyhow!("reading the fonts"))??;
        Ok((Browser::new(first, state, Local::now()), fonts))
    };
    let chosen = window::show(ready, scale)?;
    // Closed: the shortcut opens a new one from here on, whatever the choice still does.
    drop(lock);
    chosen.map_or(Ok(()), |action| act(action, config))
}
