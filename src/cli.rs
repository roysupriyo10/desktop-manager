use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::attention;
use crate::audio::{self, Kind};
use crate::config::Config;
use crate::level::Change;
use crate::menu::{self, Menu};
use crate::{brightness, dark, lock, popup, reminders};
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
    },
    /// Lock the screen, and return once it is covered
    Lock {
        /// Stays while it is locked: what the command above starts
        #[arg(long, hide = true)]
        hold: bool,
    },
    /// Lock, and turn the screens off until a key or a touch
    Dark,
    /// Show a notification for each window that wants attention, until stopped
    Watch,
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

pub fn run(cli: Cli) -> Result<()> {
    let config = Config::load()?;
    match cli.command {
        Command::Volume(args) => sound(Kind::Speaker, args.change, &config),
        Command::Mic(args) => sound(Kind::Mic, args.change, &config),
        Command::Light { change } => {
            let Some((screen, level)) = brightness::change(None, change, &config)? else {
                return Ok(());
            };
            popup::level("Light", &screen, Some(level), &config)
        },
        Command::Menu { first } => {
            let done = menu::open(first, &config);
            if let Err(error) = &done {
                popup::message("Menu", &format!("{error:#}"), false)?;
            }
            done
        },
        Command::Lock { hold: true } => lock::hold(),
        Command::Lock { .. } => lock::lock(),
        Command::Dark => dark::dark(),
        Command::Watch => attention::watch(),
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

fn sound(kind: Kind, change: Change, config: &Config) -> Result<()> {
    let device = audio::change(kind, change, config)?;
    let shown = (!device.muted).then_some(device.level);
    popup::level(kind.word(), &device.label, shown, config)
}
