//! Speakers and microphones, over `pactl`'s JSON.

use std::collections::HashMap;
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::config::Config;
use crate::level::Change;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Speaker,
    Mic,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Speaker => "Vol",
            Kind::Mic => "Mic",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Speaker => "sink",
            Kind::Mic => "source",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// PipeWire's name for it, which commands take.
    pub name: String,
    /// What a person calls it, such as "Headphones" or "LG HDR 4K".
    pub label: String,
    pub level: u8,
    pub muted: bool,
    pub current: bool,
}

#[derive(Deserialize)]
struct Node {
    name: String,
    description: String,
    mute: bool,
    volume: HashMap<String, Channel>,
    #[serde(default)]
    properties: HashMap<String, serde_json::Value>,
    #[serde(default)]
    ports: Vec<Port>,
    active_port: Option<String>,
}

#[derive(Deserialize)]
struct Channel {
    value_percent: String,
}

#[derive(Deserialize)]
struct Port {
    name: String,
    availability: String,
}

#[derive(Deserialize)]
struct Info {
    default_sink_name: String,
    default_source_name: String,
}

impl Node {
    fn property(&self, key: &str) -> Option<&str> {
        self.properties
            .get(key)?
            .as_str()
            .filter(|value| !value.is_empty())
    }

    /// Something a person can pick: not a monitor of a speaker, not an app's own processing, and
    /// not a socket with nothing in it.
    fn usable(&self) -> bool {
        let plugged = self
            .ports
            .iter()
            .find(|port| Some(&port.name) == self.active_port.as_ref())
            .is_none_or(|port| port.availability != "not available");
        plugged
            && self.property("device.class") != Some("monitor")
            && self.property("node.virtual") != Some("true")
    }

    fn device(self, current: &str) -> Device {
        let level = self
            .volume
            .values()
            .filter_map(|channel| {
                channel
                    .value_percent
                    .trim_end_matches('%')
                    .parse::<u32>()
                    .ok()
            })
            .max()
            .unwrap_or(0);
        Device {
            label: self
                .property("node.nick")
                .unwrap_or(&self.description)
                .to_string(),
            level: level.min(100) as u8,
            muted: self.mute,
            current: self.name == current,
            name: self.name,
        }
    }
}

/// The devices in `nodes`, pactl's list, that a person can use. The one in use is always there.
pub fn devices(nodes: &str, current: &str) -> Result<Vec<Device>> {
    let nodes: Vec<Node> = serde_json::from_str(nodes).context("reading pactl's list")?;
    Ok(nodes
        .into_iter()
        .filter(|node| node.name == current || node.usable())
        .map(|node| node.device(current))
        .collect())
}

fn pactl(args: &[&str]) -> Result<String> {
    let output = Command::new("pactl")
        .args(args)
        .output()
        .context("running pactl")?;
    if !output.status.success() {
        bail!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

pub fn list(kind: Kind) -> Result<Vec<Device>> {
    let info: Info = serde_json::from_str(&pactl(&["-f", "json", "info"])?)?;
    let current = match kind {
        Kind::Speaker => info.default_sink_name,
        Kind::Mic => info.default_source_name,
    };
    devices(
        &pactl(&["-f", "json", "list", &format!("{}s", kind.noun())])?,
        &current,
    )
}

/// Makes a device the one in use. What plays or records moves to it.
pub fn choose(kind: Kind, name: &str) -> Result<()> {
    pactl(&[&format!("set-default-{}", kind.noun()), name]).map(drop)
}

impl Device {
    /// How a change leaves it. A new volume is one to be heard, so it ends the silence. A mic
    /// stays muted until it is unmuted: nobody should be heard by accident.
    pub fn after(&self, kind: Kind, change: Change, step: u8) -> Self {
        let muted = match (change, kind) {
            (Change::Mute, _) => !self.muted,
            (_, Kind::Speaker) => false,
            (_, Kind::Mic) => self.muted,
        };
        Self {
            level: change.apply(self.level, step),
            muted,
            ..self.clone()
        }
    }
}

/// Changes the device in use, and returns it as it is afterwards.
pub fn change(kind: Kind, change: Change, config: &Config) -> Result<Device> {
    let before = list(kind)?
        .into_iter()
        .find(|device| device.current)
        .with_context(|| format!("no {} is in use", kind.noun()))?;
    let after = before.after(kind, change, config.volume_step);
    // The level first, so that nothing is heard at the old one.
    if after.level != before.level {
        let level = format!("{}%", after.level);
        pactl(&[&format!("set-{}-volume", kind.noun()), &after.name, &level])?;
    }
    if after.muted != before.muted {
        let muted = if after.muted { "1" } else { "0" };
        pactl(&[&format!("set-{}-mute", kind.noun()), &after.name, muted])?;
    }
    Ok(after)
}
