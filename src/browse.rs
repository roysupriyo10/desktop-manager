//! Moving about in the menu: what is typed, what it finds, and which line is chosen. Knows nothing
//! of how it is drawn.

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::IpAddr;

use chrono::{DateTime, Local};

use crate::audio::{Device, Kind};
use crate::menu::{item_rows, shell_row, Action, Menu, Row};
use crate::network::{self, Network, Wifi};
use crate::reminders;
use crate::shell;
use crate::state::{Notice, State};
use crate::tray::{App, Item, WHOLE};

struct Level {
    menu: Menu,
    rows: Vec<Row>,
    /// How many of the rows are the menu's own, before the one made of what is typed.
    kept: usize,
    typed: String,
    /// The rows shown, in order, and the chosen one's place among them.
    shown: Vec<usize>,
    chosen: usize,
    /// The first of them on the screen.
    top: usize,
    /// Nobody has asked yet what has just opened.
    new: bool,
    /// The item of an app's menu that opened it.
    name: String,
    /// The app did not say what is in it.
    silent: bool,
}

pub struct Browser {
    state: State,
    now: DateTime<Local>,
    tags: HashMap<String, String>,
    levels: Vec<Level>,
    /// How many rows the screen has room for.
    room: usize,
    /// Whether a password is shown as it is.
    bare: bool,
    /// The network whose password is being typed.
    joining: Option<Wifi>,
    /// Whether the networks in reach are being looked for.
    looking: Option<bool>,
}

/// What a key or a click leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Close,
    Run(Action),
}

/// Makes the action that sets a level.
type Set = Box<dyn Fn(u8) -> Action>;

/// Takes "volume 40" apart. None without a number at the end.
fn numbered(typed: &str) -> Option<(&str, &str)> {
    let (what, number) = typed.rsplit_once(' ').unwrap_or(("", typed));
    let number = number.trim();
    let first = number.chars().next()?;
    first.is_ascii_digit().then_some((what.trim(), number))
}

/// How well a row fits the words: smaller is better, none when a word is missing.
fn fit(row: &Row, words: &[String]) -> Option<u32> {
    let (label, hint) = (row.label.to_lowercase(), row.hint.to_lowercase());
    let tags = row.tags.to_lowercase();
    let starts = |text: &str, word: &str| {
        text.split([' ', '-', '('])
            .any(|part| part.starts_with(word))
    };
    words
        .iter()
        .map(|word| {
            if label.starts_with(word.as_str()) {
                Some(0)
            } else if starts(&label, word) {
                Some(1)
            } else if starts(&tags, word) {
                Some(2)
            } else if label.contains(word.as_str()) {
                Some(3)
            } else {
                hint.contains(word.as_str()).then_some(6)
            }
        })
        .sum()
}

impl Level {
    fn new(menu: Menu, rows: Vec<Row>) -> Self {
        let mut level = Self {
            menu,
            kept: rows.len(),
            rows,
            typed: String::new(),
            shown: vec![],
            chosen: 0,
            top: 0,
            new: true,
            name: String::new(),
            silent: false,
        };
        level.find();
        level
    }

    /// Takes other rows. What is chosen stays so by its name and what it does, by its name, or
    /// else by its place; the first place is where nobody has chosen yet.
    fn renew(&mut self, rows: Vec<Row>) {
        let (chosen, top) = (self.chosen, self.top);
        let before = self
            .shown
            .get(chosen)
            .map(|place| self.rows[*place].clone());
        self.kept = rows.len();
        self.rows = rows;
        self.find();
        let find = |same: &dyn Fn(&Row, &Row) -> bool| {
            let before = before.as_ref().filter(|_| chosen > 0)?;
            let mut shown = self.shown.iter();
            shown.position(|place| same(&self.rows[*place], before))
        };
        let found = find(&|now, before| now.label == before.label && now.action == before.action)
            .or_else(|| find(&|now, before| now.label == before.label));
        let last = self.shown.len().saturating_sub(1);
        (self.chosen, self.top) = (found.unwrap_or(chosen.min(last)), top);
    }

    fn find(&mut self) {
        (self.chosen, self.top) = (0, 0);
        if self.menu == Menu::Shell && !self.typed.trim().is_empty() {
            self.find_command();
            return;
        }
        let words: Vec<String> = self
            .typed
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.shown = if words.is_empty() {
            (0..self.rows.len())
                .filter(|place| !self.rows[*place].deep)
                .collect()
        } else {
            let mut found: Vec<(u32, usize)> = self
                .rows
                .iter()
                .enumerate()
                .filter_map(|(place, row)| Some((fit(row, &words)?, place)))
                .collect();
            found.sort();
            found.into_iter().map(|(_, place)| place).collect()
        };
    }

    /// What is typed comes first, to run as it is, and then what fits it in the history.
    fn find_command(&mut self) {
        let command = |row: &Row| match &row.action {
            Action::Shell(command, _) => command.clone(),
            _ => String::new(),
        };
        self.rows.truncate(self.kept);
        let commands: Vec<String> = self.rows.iter().map(command).collect();
        let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
        let typed = self.typed.trim();
        let mut found = shell::find(&commands, typed).unwrap_or_default();
        found.retain(|place| commands[*place] != typed);
        self.shown = std::iter::once(self.kept).chain(found).collect();
        self.rows.push(shell_row(typed));
    }
}

impl Browser {
    /// `tags` are the person's own words, by the entry they name.
    pub fn new(
        first: Menu,
        state: State,
        now: DateTime<Local>,
        tags: HashMap<String, String>,
    ) -> Self {
        let mut browser = Self {
            state,
            now,
            tags,
            levels: vec![],
            room: usize::MAX,
            bare: false,
            joining: None,
            looking: None,
        };
        browser.levels.push(Level::new(first, browser.rows(first)));
        browser
    }

    fn rows(&self, menu: Menu) -> Vec<Row> {
        let mut rows = menu.rows(&self.state, self.now);
        for row in &mut rows {
            if let Some(tags) = self.tags.get(&row.label) {
                row.tags = format!("{} {tags}", row.tags);
            }
        }
        rows
    }

    fn level(&self) -> &Level {
        self.levels.last().expect("there is always a level")
    }

    fn level_mut(&mut self) -> &mut Level {
        self.levels.last_mut().expect("there is always a level")
    }

    pub fn set_room(&mut self, room: usize) {
        self.room = room.max(1);
        self.scroll();
    }

    /// Where we are, such as "~/sound" or "~/light/Laptop".
    pub fn path(&self) -> String {
        let menu = self.level().menu;
        match menu {
            Menu::Level(place) => {
                let screen = self
                    .state
                    .screens
                    .get(place)
                    .map_or("", |(screen, _)| &screen.label);
                format!("{}/{screen}", menu.path())
            },
            Menu::Password(_) => {
                let name = self.joining.as_ref().map(Wifi::name);
                format!("{}/{}", menu.path(), name.unwrap_or_default())
            },
            Menu::Of(app, _) => {
                let app = self.state.tray.get(app).map_or("", |app| &app.name);
                let parts = self.levels.iter().map(|level| level.name.as_str());
                let parts = std::iter::once(app).chain(parts);
                let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
                format!("{}/{}", menu.path(), parts.join("/"))
            },
            _ => menu.path().into(),
        }
    }

    /// The app and the item of its menu that have just been opened, for the app to be asked.
    pub fn wants_items(&self) -> Option<(&App, i32)> {
        match self.level() {
            Level {
                menu: Menu::Of(place, item),
                new: true,
                ..
            } => Some((self.state.tray.get(*place)?, *item)),
            _ => None,
        }
    }

    /// Takes in what the app has there. None: it did not answer.
    pub fn fill(&mut self, items: Option<Vec<Item>>) {
        let Menu::Of(place, _) = self.level().menu else {
            return;
        };
        let app = &self.state.tray[place];
        let rows = items.map(|items| item_rows(place, app, &items));
        let level = self.level_mut();
        level.new = false;
        level.silent = rows.is_none();
        level.renew(rows.unwrap_or_default());
        self.scroll();
    }

    /// The notifications, once: when their list has been opened.
    pub fn saw(&mut self) -> Option<&[Notice]> {
        let level = self.level_mut();
        let new = level.menu == Menu::Notifications && std::mem::take(&mut level.new);
        new.then_some(&self.state.notices)
    }

    pub fn typed(&self) -> &str {
        &self.level().typed
    }

    /// What is typed, as it is drawn: a password only when it is asked for.
    pub fn written(&self) -> Cow<'_, str> {
        let typed = self.typed();
        if self.in_password() && !self.bare {
            "•".repeat(typed.chars().count()).into()
        } else {
            typed.into()
        }
    }

    pub fn in_password(&self) -> bool {
        matches!(self.level().menu, Menu::Password(_))
    }

    /// Shows the password that is typed, or hides it again.
    pub fn bare(&mut self) {
        self.bare = !self.bare;
    }

    /// True once: when the list of networks has been opened, and is to be read afresh.
    pub fn wants_look(&mut self) -> bool {
        let new = self.level().menu == Menu::Wifi && self.looking.is_none();
        if new {
            self.looking = Some(true);
        }
        new
    }

    /// How the network is, as far as is shown.
    pub fn network(&self) -> &Network {
        &self.state.network
    }

    /// The networks in reach have been looked for.
    pub fn looked(&mut self) {
        self.looking = Some(false);
    }

    /// Takes in how the network is now. The choice stays on its line, wherever that went.
    pub fn renew(&mut self, network: Network) {
        self.state.network = network;
        let shows = [Menu::Main, Menu::Network, Menu::Wifi, Menu::Dns, Menu::Ip];
        for place in 0..self.levels.len() {
            let menu = self.levels[place].menu;
            if shows.contains(&menu) {
                let rows = self.rows(menu);
                self.levels[place].renew(rows);
            }
        }
        self.scroll();
    }

    /// Whether what is typed is a command.
    pub fn in_shell(&self) -> bool {
        self.level().menu == Menu::Shell
    }

    /// Puts the chosen command in the prompt, to change it before it runs.
    pub fn take(&mut self) {
        let level = self.level();
        let chosen = level
            .shown
            .get(level.chosen)
            .map(|place| &level.rows[*place].action);
        if let Some(Action::Shell(command, _)) = chosen {
            let command = command.replace('\n', "; ");
            self.write(|typed| *typed = command);
        }
    }

    /// What an empty prompt says.
    pub fn suggestion(&self) -> &'static str {
        match (self.level().menu, self.looking) {
            (Menu::Wifi, Some(true)) => "looking for networks",
            _ if self.level().silent => "it does not answer",
            (menu, _) => menu.suggestion(),
        }
    }

    /// What the words typed would do, where they are no search: a reminder, a level, a
    /// password or an address.
    /// None there means that they do nothing yet.
    fn typed_action(&self) -> Option<Option<(Action, String, String)>> {
        let level = self.level();
        let typed = level.typed.trim();
        match level.menu {
            _ if typed.is_empty() => None,
            Menu::Remind => Some(reminders::parse(typed, self.now).ok().map(|(due, words)| {
                (
                    Action::Remind(typed.into()),
                    reminders::wait(due, self.now),
                    words,
                )
            })),
            Menu::Level(place) => {
                let (screen, _) = self.state.screens.get(place)?;
                let level = typed.trim_end_matches('%').parse::<u8>().ok();
                Some(
                    level
                        .filter(|level| (1..=100).contains(level))
                        .map(|level| {
                            let action = Action::Light(screen.connector.clone(), level);
                            (action, format!("{level}%"), screen.label.clone())
                        }),
                )
            },
            Menu::Main | Menu::Sound => {
                let (what, number) = numbered(typed)?;
                let what = match (what, level.menu) {
                    ("", Menu::Sound) => "volume",
                    (what, _) => what,
                };
                let level = number.trim_end_matches('%').parse::<u8>().ok();
                let level = level.filter(|level| *level <= 100);
                self.set(what, level)
            },
            Menu::Password(_) => {
                let wifi = self.joining.as_ref()?;
                let password = level.typed.clone();
                Some(wifi.lock.fits(&password).then(|| {
                    let action = Action::Join(wifi.ssid.clone(), Some(password));
                    (
                        action,
                        "Enter".into(),
                        format!("connects to {}", wifi.name()),
                    )
                }))
            },
            // A name is a search; an address starts with a number, or has a colon.
            Menu::Dns
                if typed.starts_with(|one: char| one.is_ascii_digit()) || typed.contains(':') =>
            {
                let link = self.state.network.link.as_ref()?;
                Some(network::addresses(typed).map(|servers| {
                    let shown: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
                    (Action::Dns(servers), shown.join(", "), link.name.clone())
                }))
            },
            _ => None,
        }
    }

    /// "volume 40", "mic 60" or "light 80": the new level of what is in use, or what else to type
    /// where there is no such level. None where the words are a search.
    fn set(&self, what: &str, level: Option<u8>) -> Option<Option<(Action, String, String)>> {
        let sound = |kind, devices: &[Device]| {
            let device = devices.iter().find(|device| device.current)?;
            Some((
                device.label.clone(),
                Box::new(move |level| Action::Volume(kind, level)) as Set,
            ))
        };
        let (label, action): (String, Set) = match what {
            "volume" | "vol" | "sound" => sound(Kind::Speaker, &self.state.speakers)?,
            "mic" => sound(Kind::Mic, &self.state.mics)?,
            "light" | "brightness" => {
                let (screen, _) = self.state.screens.first()?;
                let connector = screen.connector.clone();
                let light = move |level| Action::Light(connector.clone(), level);
                (screen.label.clone(), Box::new(light))
            },
            _ => return None,
        };
        Some(level.map(|level| (action(level), format!("{level}%"), label)))
    }

    /// What Enter would make of the words typed, in place of the rows: its time or level, and
    /// its words. Without the first, the words say what to type.
    pub fn preview(&self) -> Option<(String, String)> {
        let hint = match self.level().menu {
            Menu::Level(_) => "a percentage from 1 to 100",
            Menu::Main | Menu::Sound => "a percentage up to 100",
            Menu::Password(_) => "at least 8 letters",
            Menu::Dns => "one or more whole addresses, such as 9.9.9.9 149.112.112.112",
            _ => "25m check build, or 15:30 call home",
        };
        self.typed_action().map(|action| {
            action.map_or((String::new(), hint.into()), |(_, value, words)| {
                (value, words)
            })
        })
    }

    /// The rows on the screen, and which of them is chosen.
    pub fn view(&self) -> impl Iterator<Item = (bool, &Row)> {
        let level = self.level();
        let hidden = self.preview().is_some();
        level
            .shown
            .iter()
            .enumerate()
            .skip(level.top)
            .take(if hidden { 0 } else { self.room })
            .map(move |(place, row)| (place == level.chosen, &level.rows[*row]))
    }

    fn scroll(&mut self) {
        let room = self.room;
        let level = self.level_mut();
        level.top = level.top.min(level.chosen);
        if level.chosen >= level.top.saturating_add(room) {
            level.top = level.chosen + 1 - room;
        }
    }

    fn write(&mut self, change: impl FnOnce(&mut String)) {
        let level = self.level_mut();
        change(&mut level.typed);
        level.find();
    }

    pub fn type_text(&mut self, text: &str) {
        // "!" first thing is no search: what follows is a command.
        if let (Menu::Main, "", Some(command)) =
            (self.level().menu, self.typed(), text.strip_prefix('!'))
        {
            self.open(Menu::Shell);
            return self.type_text(command);
        }
        self.write(|typed| typed.extend(text.chars().filter(|letter| !letter.is_control())));
    }

    /// Types what was copied, on one line: the lines of a command follow each other as they would
    /// in a script. It never runs by itself.
    pub fn paste(&mut self, text: &str) {
        let text = text.replace('\r', "").replace("\\\n", "");
        let command =
            self.in_shell() || (self.typed().is_empty() && text.trim_start().starts_with('!'));
        let between = if command { "; " } else { " " };
        let text = text.trim_matches('\n').replace('\n', between);
        self.type_text(&text.replace('\t', " "));
    }

    pub fn delete_word(&mut self) {
        self.write(|typed| {
            let kept = typed.trim_end().rfind(' ').map_or(0, |place| place + 1);
            typed.truncate(kept);
        });
    }

    pub fn clear(&mut self) {
        self.write(String::clear);
    }

    /// Takes off a letter; with none left, goes back a level.
    pub fn backspace(&mut self) {
        if self.typed().is_empty() {
            if self.levels.len() > 1 {
                self.levels.pop();
            }
            return;
        }
        self.write(|typed| {
            typed.pop();
        });
    }

    /// Moves the choice, and stops at either end.
    pub fn step(&mut self, by: isize) {
        let level = self.level_mut();
        let last = level.shown.len().saturating_sub(1);
        level.chosen = level.chosen.saturating_add_signed(by).min(last);
        self.scroll();
    }

    /// Moves the choice, and goes round.
    pub fn turn(&mut self, by: isize) {
        let level = self.level_mut();
        if !level.shown.is_empty() {
            let many = level.shown.len() as isize;
            level.chosen = (level.chosen as isize + by).rem_euclid(many) as usize;
            self.scroll();
        }
    }

    pub fn half_page(&mut self, by: isize) {
        self.step(by * (self.room.min(1 << 20) / 2).max(1) as isize);
    }

    /// Chooses a row by its place on the screen. True when that changed something.
    pub fn point(&mut self, line: usize) -> bool {
        let level = self.level_mut();
        let place = level.top + line;
        let new = place < level.shown.len() && place != level.chosen;
        if new {
            level.chosen = place;
        }
        new
    }

    /// Goes up a level, or closes the menu.
    pub fn back(&mut self) -> Step {
        if self.levels.len() == 1 {
            return Step::Close;
        }
        self.levels.pop();
        Step::Stay
    }

    pub fn enter(&mut self) -> Step {
        let level = self.level();
        if let Some(typed) = self.typed_action() {
            return typed.map_or(Step::Stay, |(action, ..)| Step::Run(action));
        }
        let Some(row) = level
            .shown
            .get(level.chosen)
            .map(|place| &level.rows[*place])
        else {
            return Step::Stay;
        };
        match row.action.clone() {
            Action::Nothing => Step::Stay,
            Action::Open(menu) => {
                let name = row.label.clone();
                self.open(menu);
                if matches!(menu, Menu::Of(_, item) if item != WHOLE) {
                    self.level_mut().name = name;
                }
                Step::Stay
            },
            action => Step::Run(action),
        }
    }

    fn open(&mut self, menu: Menu) {
        if let Some(place) = self.levels.iter().position(|level| level.menu == menu) {
            self.levels.truncate(place + 1);
            return;
        }
        if let Menu::Password(place) = menu {
            self.joining = self.state.network.nearby.get(place).cloned();
            self.bare = false;
        }
        let level = Level::new(menu, self.rows(menu));
        self.levels.push(level);
        self.scroll();
    }
}
