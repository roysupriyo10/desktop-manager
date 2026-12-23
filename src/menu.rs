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
use crate::level::Change;
use crate::paint::Fonts;
use crate::run::{detached, output, words};
use crate::screen::{self, Screen};
use crate::state::{Notice, State};
use crate::{attention, awake, brightness, popup, reminders, shell, window};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Menu {
    Main,
    Apps,
    Sound,
    Light,
    Awake,
    Remind,
    Notifications,
    Capture,
    System,
    Shell,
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
    /// A screen and its new level.
    Light(String, u8),
    /// A notification that waits: what clicking it does.
    Notice(u32),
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
            Menu::Level(_) => "a percentage, such as 65",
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
            Menu::Capture => CAPTURES
                .iter()
                .map(|(label, mode)| row(label, "", Action::Capture(mode)).tags(SHOT))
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

/// Enter on one that still waits does what clicking it does.
fn notice_row(notice: &Notice) -> Row {
    let (summary, body) = (notice.summary.trim(), notice.body.trim());
    // `dm watch` speaks for the window, so the window's app is the one to name.
    let window = summary.strip_suffix(attention::WANTS);
    let app = window.unwrap_or(&notice.app_name).trim();
    let summary = window.map_or(summary, |_| attention::WANTS.trim());
    let mut hint = [summary, body].map(str::to_string);
    hint.iter_mut()
        .for_each(|part| *part = part.replace('\n', " "));
    let mut hint: String = hint
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(": ");
    let action = if notice.waiting {
        hint.insert_str(0, "waiting, ");
        Action::Notice(notice.id)
    } else {
        Action::Nothing
    };
    row(if app.is_empty() { "App" } else { app }, hint, action)
}

fn app_row(app: &App, hint: &str) -> Row {
    row(&app.name, hint, Action::App(app.clone())).tags(&app.tags)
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
    let open = |label, hint: &str, menu| row(label, hint, Action::Open(menu));
    let on = state.screens.first();
    let light = on.map(|(screen, level)| match level {
        Some(level) => format!("{} {level}%", screen.label),
        None => screen.label.clone(),
    });
    let on = on.map_or("", |(screen, _)| screen.label.as_str());
    let awake = state.awake.as_deref().unwrap_or("off");
    let notices = count(state.notices.len());
    // With one screen there is nothing to pick first.
    let lights = if state.screens.len() == 1 {
        Menu::Level(0)
    } else {
        Menu::Light
    };
    let mut rows = vec![
        open("Apps", "", Menu::Apps).tags("programs launch start"),
        open("Sound", &speaker.unwrap_or_default(), Menu::Sound)
            .tags("audio volume speaker headphones mic microphone output input"),
        open("Light", &light.unwrap_or_default(), lights)
            .tags("brightness dim screen backlight monitor lamp"),
        open("Stay awake", awake, Menu::Awake).tags("caffeine caffeinate sleep idle inhibit"),
        open("Remind me", &waiting, Menu::Remind).tags("reminder timer alarm notify later"),
        open("Notifications", &notices, Menu::Notifications).tags("pings messages history missed"),
        row("Network", &state.network, Action::Terminal("nmtui"))
            .tags("wifi wi-fi internet ethernet dns vpn connection"),
        row("Bluetooth", &state.bluetooth, Action::Terminal("bluetui"))
            .tags("devices pair headset mouse keyboard bt"),
        row("Display", on, Action::Start(words(&["wdisplays"])))
            .tags("monitor screen arrange resolution scale layout displays"),
        open("Capture", "", Menu::Capture).tags("screenshot screen picture grab"),
        power(Power::Lock, ""),
        open("System", &state.battery, Menu::System).tags("power session battery"),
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
    let others = Power::ALL.into_iter().filter(|one| *one != Power::Lock);
    rows.extend(others.map(|one| deep(power(one, "System"))));
    rows.extend(
        CAPTURES
            .iter()
            .map(|(label, mode)| deep(row(label, "Capture", Action::Capture(mode)).tags(SHOT))),
    );
    let light =
        |(screen, _): &(Screen, Option<u8>)| LEVELS.map(|level| deep(light_row(screen, level)));
    rows.extend(state.screens.iter().flat_map(light));
    rows.extend(mute_rows(state).into_iter().map(deep));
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
        Action::Mute(kind) => {
            let device = audio::change(kind, Change::Mute, config)?;
            let level = (!device.muted).then_some(device.level);
            popup::level(kind.word(), &device.label, level, config)?;
        },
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
    let tags = config.tags.clone();
    let ready = move || {
        let state = state
            .join()
            .map_err(|_| anyhow!("reading how things are"))?;
        let fonts = fonts.join().map_err(|_| anyhow!("reading the fonts"))??;
        Ok((
            Browser::new(first, state, Local::now()).tagged(&tags),
            fonts,
        ))
    };
    let chosen = window::show(ready, scale)?;
    // Closed: the shortcut opens a new one from here on, whatever the choice still does.
    drop(lock);
    chosen.map_or(Ok(()), |action| act(action, config))
}
