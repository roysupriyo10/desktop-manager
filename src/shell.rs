//! Commands typed after "!", and the shell's history to find them in.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::Result;

use crate::config::Config;
use crate::run::detached;

/// The commands in a zsh history file, the latest first and each once.
pub fn parse(bytes: &[u8]) -> Vec<String> {
    // zsh writes some bytes as two: 0x83, and the byte with one bit turned.
    let mut plain = Vec::with_capacity(bytes.len());
    let mut bytes = bytes.iter().copied();
    while let Some(byte) = bytes.next() {
        plain.push(if byte == 0x83 {
            bytes.next().unwrap_or_default() ^ 32
        } else {
            byte
        });
    }
    let text = String::from_utf8_lossy(&plain);
    let mut commands: Vec<String> = Vec::new();
    let mut goes_on = false;
    for line in text.lines() {
        // A command of several lines has a backslash at the end of each but the last.
        let (line, more) = line
            .strip_suffix('\\')
            .map_or((line, false), |line| (line, true));
        match commands.last_mut().filter(|_| goes_on) {
            Some(command) => {
                command.push('\n');
                command.push_str(line);
            },
            None => commands.push(after_time(line).into()),
        }
        goes_on = more;
    }
    let mut seen = HashSet::new();
    commands.reverse();
    commands.retain(|command| !command.trim().is_empty() && seen.insert(command.clone()));
    commands
}

/// The command in ": 1798019727:0;git status", or the line itself when it has no time.
fn after_time(line: &str) -> &str {
    let timed = || {
        let (times, command) = line.strip_prefix(": ")?.split_once(';')?;
        let (start, took) = times.split_once(':')?;
        let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        (number(start) && number(took)).then_some(command)
    };
    timed().unwrap_or(line)
}

fn file() -> Option<PathBuf> {
    let set = std::env::var_os("HISTFILE").map(PathBuf::from);
    set.or_else(|| Some(dirs::home_dir()?.join(".zsh_history")))
}

pub fn history() -> Vec<String> {
    file()
        .and_then(|path| std::fs::read(path).ok())
        .map_or(Vec::new(), |bytes| parse(&bytes))
}

/// The places of the commands that fit, the best first: fzf itself, as Ctrl+R in the shell runs
/// it. None when fzf can't be asked.
pub fn find(commands: &[&str], typed: &str) -> Option<Vec<usize>> {
    let mut fzf = Command::new("fzf")
        .args(["--scheme=history", "--read0", "--print0", "--filter", typed])
        .env_remove("FZF_DEFAULT_OPTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = fzf.stdin.take()?;
    let all = commands.join("\0");
    let answer = std::thread::scope(|scope| {
        scope.spawn(move || input.write_all(all.as_bytes()));
        fzf.wait_with_output()
    })
    .ok()?;
    // 1 is "nothing fits", which is an answer too.
    if !matches!(answer.status.code(), Some(0 | 1)) {
        return None;
    }
    let places: HashMap<&[u8], usize> = commands
        .iter()
        .enumerate()
        .map(|(place, command)| (command.as_bytes(), place))
        .collect();
    Some(
        answer
            .stdout
            .split(|byte| *byte == 0)
            .filter_map(|one| places.get(one).copied())
            .collect(),
    )
}

/// What runs a command: in a terminal that stays open afterwards, or with no window. It goes into
/// the history either way, and aliases work as they do in a terminal.
///
/// The command comes in a variable, gone before it runs: as an argument it would be one of
/// `.zshrc`'s too, and of all that it sources.
pub fn line(command: &str, window: bool, shell: &str, terminal: &[String]) -> Vec<String> {
    let zsh = shell.ends_with("/zsh");
    let keep = if zsh {
        "print -rs -- \"$DM_COMMAND\"; fc -AI; "
    } else {
        ""
    };
    let stay = if window { "; exec \"$0\" -i" } else { "" };
    let script = format!("{keep}eval \"unset DM_COMMAND\n$DM_COMMAND\"{stay}");
    let mut words = if window {
        terminal.to_vec()
    } else {
        Vec::new()
    };
    let command = format!("DM_COMMAND={command}");
    words.extend(["env", &command, shell, "-ic", &script, shell].map(String::from));
    words
}

pub fn run(command: &str, window: bool, config: &Config) -> Result<()> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let home = dirs::home_dir().map(|home| home.to_string_lossy().into_owned());
    detached(
        &line(command, window, &shell, &config.terminal),
        home.as_deref(),
    )
}
