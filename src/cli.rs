use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::audio::{self, Kind};
use crate::config::Config;
use crate::level::Change;
use crate::{brightness, popup};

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
            let Some((screen, level)) = brightness::change(change, &config)? else {
                return Ok(());
            };
            popup::level("Light", &screen, Some(level), &config)
        },
    }
}

fn sound(kind: Kind, change: Change, config: &Config) -> Result<()> {
    let device = audio::change(kind, change, config)?;
    let shown = (!device.muted).then_some(device.level);
    popup::level(kind.word(), &device.label, shown, config)
}
