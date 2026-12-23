use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::attention;
use crate::audio::Kind;
use crate::config::Config;
use crate::level::Change;
use crate::menu::{self, Menu};
use crate::record::{self, Sound, What};
use crate::{bar, brightness, copies, dark, lock, lockscreen, popup, preview, reminders};
use chrono::Local;

/// Volume, brightness and the rest of the desktop, from one command.
#[derive(Parser)]
#[command(name = "dm", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// The speaker in use: up, down, a percentage, or mute
    Volume(LevelArgs),
    /// The microphone in use: up, down, a percentage, or mute
    Mic(LevelArgs),
    /// The screen in use: up, down, or a percentage
    Light {
        /// up, down, up=20, or 60
        change: Change,
    },
    /// The menu over the whole screen; again to close it
    Menu {
        #[arg(default_value = "main")]
        first: Menu,
        /// At the menu of this app in the tray: what a right click in the bar starts
        #[arg(long, hide = true)]
        app: Option<String>,
    },
    /// The line of Sway's bar, for its status_command. A click opens that part of the menu
    Bar,
    /// A click on this app in the tray: what a click in the bar starts
    #[command(hide = true)]
    Click { app: String },
    /// Lock the screen, and return once it is covered
    Lock {
        /// Stays while it is locked: what the command above starts
        #[arg(long, hide = true)]
        hold: bool,
        /// The lock screen itself: what that starts
        #[arg(long, hide = true)]
        screen: bool,
    },
    /// Lock, and turn the screens off until a key or a touch
    Dark,
    /// Record an area, the screen or only sound; without words, ends the recording
    Record {
        what: Option<What>,
        /// What is heard: the one picked last, when left out
        #[arg(long)]
        sound: Option<Sound>,
        /// The connector of the screen: the one in use, when left out
        #[arg(long)]
        on: Option<String>,
        /// Records this now, and stays: what the command above starts
        #[arg(long, hide = true)]
        hold: Option<String>,
    },
    /// Show a file that was just saved in the corner, to drag or to open
    Preview { file: PathBuf },
    /// Show a notification for each window that wants attention, and keep what is copied, until
    /// stopped
    Watch,
    /// Keeps the text that was just copied: what the watch starts
    #[command(hide = true)]
    Copied,
    /// Remind me later: dm remind 25m check build. Without words, lists what is waiting
    Remind {
        /// Shows it now: what the timer runs
        #[arg(long, hide = true)]
        due: bool,
        words: Vec<String>,
    },
}

#[derive(clap::Args)]
pub struct LevelArgs {
    /// up, down, up=20, 60, or mute
    pub change: Change,
}

/// Shows what went wrong: nobody reads what these print.
fn told(title: &str, done: Result<()>) -> Result<()> {
    if let Err(error) = &done {
        popup::message(title, &format!("{error:#}"), false)?;
    }
    done
}

pub fn run(cli: Cli) -> Result<()> {
    let config = Config::load()?;
    match cli.command {
        Command::Volume(args) => menu::sound(Kind::Speaker, args.change, &config),
        Command::Mic(args) => menu::sound(Kind::Mic, args.change, &config),
        Command::Light { change } => {
            let Some((screen, level)) = brightness::change(None, change, &config)? else {
                return Ok(());
            };
            popup::level("Light", &screen, Some(level), &config)
        },
        Command::Menu { first, app } => told("Menu", menu::open(first, app.as_deref(), &config)),
        Command::Click { app } => told("Tray", menu::click(&app, &config)),
        Command::Bar => bar::feed(),
        Command::Lock { hold: true, .. } => lock::hold(),
        Command::Lock { screen: true, .. } => lockscreen::show(),
        Command::Lock { .. } => lock::lock(),
        Command::Record { what: None, .. } => told("Recording", record::stop()),
        Command::Record {
            what: Some(what),
            sound,
            on,
            hold,
        } => {
            let sound = sound.unwrap_or_else(|| record::sounds(what, record::last())[0]);
            let done = match hold {
                Some(place) => record::hold(what, sound, &place, &config),
                None => record::start(what, sound, on),
            };
            told("Recording", done)
        },
        Command::Preview { file } => preview::show(&file),
        Command::Dark => dark::dark(),
        Command::Watch => attention::watch(),
        Command::Copied => copies::keep(),
        Command::Remind { due: true, words } => popup::message("Reminder", &words.join(" "), true),
        Command::Remind { words, .. } if words.is_empty() => {
            for reminder in reminders::list()? {
                println!(
                    "{}: {}",
                    reminders::wait(reminder.due, Local::now()),
                    reminder.text
                );
            }
            Ok(())
        },
        Command::Remind { words, .. } => {
            let reminder = reminders::add(&words.join(" "))?;
            println!(
                "{}: {}",
                reminders::wait(reminder.due, Local::now()),
                reminder.text
            );
            Ok(())
        },
    }
}
