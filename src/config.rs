use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

/// `~/.config/desktop-manager/config.toml`. Every key is optional.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// How far one press of a volume key goes, in percent.
    pub volume_step: u8,
    /// How far one press of a brightness key goes, in percent.
    pub light_step: u8,
    /// How many characters fit in a pop-up. The width is set in mako's config.
    pub popup_columns: usize,
    /// What runs a program that needs a terminal: the program is added at the end.
    pub terminal: Vec<String>,
    /// How a recording of the screen is encoded: hevc is smaller, h264 plays everywhere.
    pub record_codec: String,
    /// More words to find an entry of the menu by: "Google Chrome" = "browser web".
    pub tags: HashMap<String, String>,
}

/// The one of the shortcut, with the letters sized for the screen in use.
fn terminal() -> Vec<String> {
    let settings = dirs::config_dir().unwrap_or_default();
    let launch = settings.join("sway/scripts/ghostty-launch.sh");
    vec![launch.to_string_lossy().into_owned(), "-e".into()]
}

impl Default for Config {
    fn default() -> Self {
        Self {
            volume_step: 5,
            light_step: 5,
            popup_columns: 38,
            terminal: terminal(),
            record_codec: "hevc".into(),
            tags: HashMap::new(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let Some(path) =
            dirs::config_dir().map(|dir| dir.join("desktop-manager").join("config.toml"))
        else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("in {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }
}
