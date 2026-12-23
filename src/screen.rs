//! The screen in use. Sway is asked for it; another window manager would answer here too.

use anyhow::{Context, Result};
use swayipc::Connection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    /// The connector, such as `HDMI-A-1`.
    pub connector: String,
    /// What a person calls it, such as "LG HDR 4K".
    pub label: String,
}

impl Screen {
    pub fn new(connector: &str, model: &str) -> Self {
        let label = if Self::built_in(connector) {
            "Laptop"
        } else {
            model
        };
        Self {
            connector: connector.into(),
            label: label.into(),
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

pub fn focused() -> Result<Screen> {
    let outputs = Connection::new()
        .context("connecting to Sway")?
        .get_outputs()?;
    let output = outputs
        .iter()
        .find(|output| output.focused)
        .context("no screen is focused")?;
    Ok(Screen::new(&output.name, &output.model))
}
