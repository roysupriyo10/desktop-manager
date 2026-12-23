use std::str::FromStr;

/// What a key press or a command asks of a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// By the configured step, or by this much.
    Up(Option<u8>),
    Down(Option<u8>),
    To(u8),
    Mute,
}

impl Change {
    /// The level after the change, 0 to 100. `Mute` leaves it as it is.
    pub fn apply(self, now: u8, step: u8) -> u8 {
        match self {
            Change::Up(by) => now.saturating_add(by.unwrap_or(step)).min(100),
            Change::Down(by) => now.saturating_sub(by.unwrap_or(step)),
            Change::To(level) => level.min(100),
            Change::Mute => now,
        }
    }
}

impl FromStr for Change {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let percent = |text: &str| {
            text.trim_end_matches('%')
                .parse::<u8>()
                .ok()
                .filter(|level| *level <= 100)
                .ok_or_else(|| format!("\"{text}\" is not a percentage from 0 to 100"))
        };
        match text.split_once('=') {
            Some(("up", by)) => Ok(Change::Up(Some(percent(by)?))),
            Some(("down", by)) => Ok(Change::Down(Some(percent(by)?))),
            Some(_) => Err("use up=20 or down=20".into()),
            None => match text {
                "up" => Ok(Change::Up(None)),
                "down" => Ok(Change::Down(None)),
                "mute" => Ok(Change::Mute),
                _ => percent(text).map(Change::To),
            },
        }
    }
}
