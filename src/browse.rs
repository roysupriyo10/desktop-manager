//! Moving about in the menu: what is typed, what it finds, and which line is chosen. Knows nothing
//! of how it is drawn.

use std::collections::HashMap;

use chrono::{DateTime, Local};

use crate::menu::{shell_row, Action, Menu, Row};
use crate::reminders;
use crate::shell;
use crate::state::State;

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
}

pub struct Browser {
    state: State,
    now: DateTime<Local>,
    levels: Vec<Level>,
    /// How many rows the screen has room for.
    room: usize,
}

/// What a key or a click leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Close,
    Run(Action),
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
        };
        level.find();
        level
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
    /// Adds the person's own words to the entries they name.
    pub fn tagged(mut self, tags: &HashMap<String, String>) -> Self {
        for row in self.levels.iter_mut().flat_map(|level| &mut level.rows) {
            if let Some(tags) = tags.get(&row.label) {
                row.tags = format!("{} {tags}", row.tags);
            }
        }
        self
    }

    pub fn new(first: Menu, state: State, now: DateTime<Local>) -> Self {
        let level = Level::new(first, first.rows(&state, now));
        Self {
            state,
            now,
            levels: vec![level],
            room: usize::MAX,
        }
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
            _ => menu.path().into(),
        }
    }

    pub fn typed(&self) -> &str {
        &self.level().typed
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
        self.level().menu.suggestion()
    }

    /// What the words typed would do, where they are no search: a reminder, or a screen's level.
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
            _ => None,
        }
    }

    /// What Enter would make of the words typed, in place of the rows: its time or level, and
    /// its words. Without the first, the words say what to type.
    pub fn preview(&self) -> Option<(String, String)> {
        let hint = match self.level().menu {
            Menu::Level(_) => "a percentage from 1 to 100",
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
                self.open(menu);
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
        let level = Level::new(menu, menu.rows(&self.state, self.now));
        self.levels.push(level);
        self.scroll();
    }
}
