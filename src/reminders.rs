//! Reminders are systemd timers of the person's own, so nothing of ours waits for them. One that
//! comes due while the laptop sleeps is shown when it wakes.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Days, Local, NaiveTime, TimeDelta};
use serde::Deserialize;

use crate::run::output;

const PREFIX: &str = "dm-reminder-";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub unit: String,
    pub text: String,
    pub due: DateTime<Local>,
}

/// "1h30m" as minutes and seconds.
fn length(word: &str) -> Option<TimeDelta> {
    let mut total = 0i64;
    let mut number = String::new();
    for letter in word.chars() {
        if letter.is_ascii_digit() {
            number.push(letter);
            continue;
        }
        let each = match letter {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total = total.checked_add(number.parse::<i64>().ok()?.checked_mul(each)?)?;
        number.clear();
    }
    (number.is_empty() && total > 0 && total <= 366 * 86_400).then(|| TimeDelta::seconds(total))
}

/// Reads "25m check build" or "15:30 call home": when it is due, and its words.
pub fn parse(text: &str, now: DateTime<Local>) -> Result<(DateTime<Local>, String)> {
    let text = text.trim();
    let text = text.strip_prefix("in ").unwrap_or(text);
    let (when, words) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let due = if let Some(length) = length(when) {
        now + length
    } else if let Ok(time) = NaiveTime::parse_from_str(when, "%H:%M") {
        let today = now
            .date_naive()
            .and_time(time)
            .and_local_timezone(Local)
            .earliest();
        let today = today.context("that time does not exist today")?;
        if today > now {
            today
        } else {
            today.checked_add_days(Days::new(1)).context("too far")?
        }
    } else {
        bail!("start with a time, such as \"25m check build\" or \"15:30 call home\"");
    };
    let words = words.trim();
    Ok((
        due,
        if words.is_empty() {
            "Reminder".into()
        } else {
            words.into()
        },
    ))
}

/// "in 25 min", "in 1 h 5 min".
pub fn wait(due: DateTime<Local>, now: DateTime<Local>) -> String {
    let minutes = ((due - now).num_seconds().max(0) + 59) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("in {minutes} min"),
        (hours, 0) => format!("in {hours} h"),
        (hours, minutes) => format!("in {hours} h {minutes} min"),
    }
}

pub fn add(text: &str) -> Result<Reminder> {
    let now = Local::now();
    let (due, text) = parse(text, now)?;
    let unit = format!("{PREFIX}{}", now.timestamp_millis());
    let at = format!("--on-calendar={}", due.format("%Y-%m-%d %H:%M:%S"));
    let program = std::env::current_exe()?;
    output(
        "systemd-run",
        &[
            "--user",
            "--quiet",
            "--unit",
            &unit,
            "--description",
            &text,
            &at,
            "--timer-property=AccuracySec=1s",
            "--timer-property=RemainAfterElapse=no",
            "--",
            &program.to_string_lossy(),
            "remind",
            "--due",
            &text,
        ],
    )?;
    Ok(Reminder {
        unit: format!("{unit}.timer"),
        text,
        due,
    })
}

#[derive(Deserialize)]
struct Timer {
    unit: String,
    next: Option<i64>,
}

/// The reminders still to come, the soonest first.
pub fn list() -> Result<Vec<Reminder>> {
    let pattern = format!("{PREFIX}*.timer");
    let timers = output(
        "systemctl",
        &["--user", "list-timers", "--all", "--output=json", &pattern],
    )?;
    let timers: Vec<Timer> = serde_json::from_str(&timers).context("reading the timers")?;
    let mut reminders = Vec::new();
    for Timer { unit, next } in timers {
        let Some(due) = next.and_then(DateTime::from_timestamp_micros) else {
            continue;
        };
        let text = output(
            "systemctl",
            &["--user", "show", &unit, "-p", "Description", "--value"],
        )?;
        reminders.push(Reminder {
            unit,
            text: text.trim().into(),
            due: due.into(),
        });
    }
    reminders.sort_by_key(|reminder| reminder.due);
    Ok(reminders)
}

pub fn cancel(unit: &str) -> Result<()> {
    output("systemctl", &["--user", "stop", unit]).map(drop)
}
