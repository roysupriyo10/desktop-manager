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
    let screen =
        |output: &Output| Screen::new(&output.name, &output.model, output.scale.unwrap_or(1.0));
    Ok(outputs.iter().map(screen).collect())
}

pub fn focused() -> Result<Screen> {
    all()?.into_iter().next().context("no screen is on")
}
