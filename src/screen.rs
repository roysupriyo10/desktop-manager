//! The screen in use. Sway is asked for it; another window manager would answer here too.

use anyhow::{Context, Result};
use swayipc::{Connection, Output};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// The connector, such as `HDMI-A-1`.
    pub connector: String,
    /// What a person calls it, such as "LG HDR 4K".
    pub label: String,
    pub scale: f64,
    /// Its size as windows see it, once Sway has said it.
    pub width: u32,
    pub height: u32,
}

impl Screen {
    pub fn new(connector: &str, model: &str, scale: f64) -> Self {
        let label = if Self::built_in(connector) {
            "Laptop"
        } else {
            model
        };
        Self {
            connector: connector.into(),
            label: label.into(),
            scale,
            width: 0,
            height: 0,
        }
    }

    fn built_in(connector: &str) -> bool {
        ["eDP", "LVDS", "DSI"]
            .iter()
            .any(|kind| connector.starts_with(kind))
    }

    pub fn is_laptop(&self) -> bool {
        Self::built_in(&self.connector)
    }
}

/// Every screen that is on, the one in use first.
pub fn all() -> Result<Vec<Screen>> {
    let mut outputs = Connection::new()
        .context("connecting to Sway")?
        .get_outputs()?;
    outputs.retain(|output| output.active);
    outputs.sort_by_key(|output| !output.focused);
    let screen = |output: &Output| Screen {
        width: output.rect.width.max(0) as u32,
        height: output.rect.height.max(0) as u32,
        ..Screen::new(&output.name, &output.model, output.scale.unwrap_or(1.0))
    };
    Ok(outputs.iter().map(screen).collect())
}

pub fn focused() -> Result<Screen> {
    all()?.into_iter().next().context("no screen is on")
}

/// What a click can pick: the windows that can be seen, and the screens behind them. Each is a line
/// of slurp's, a place and a size, and a screen has its connector's name.
pub fn places() -> Result<String> {
    let mut sway = Connection::new().context("connecting to Sway")?;
    let tree = sway.get_tree()?;
    let windows = tree.iter().filter(|node| node.pid.is_some());
    let seen = windows.filter(|node| node.visible == Some(true));
    let outputs = sway.get_outputs()?.into_iter().filter(|one| one.active);
    let windows = seen.map(|node| (node.rect, String::new()));
    let places = windows.chain(outputs.map(|output| (output.rect, output.name)));
    let line = |(place, name): (swayipc::Rect, String)| {
        let swayipc::Rect {
            x,
            y,
            width,
            height,
            ..
        } = place;
        format!("{x},{y} {width}x{height} {name}\n")
    };
    Ok(places.map(line).collect())
}
