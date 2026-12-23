//! Starting other programs.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use anyhow::{bail, Context, Result};

/// Starts a program that outlives this one, with nothing of this one's attached to it.
pub fn detached(command: &[String], folder: Option<&str>) -> Result<()> {
    start(command, folder).map(drop)
}

/// The same, for a process that stays long enough to hear that the program has ended.
pub fn start(command: &[String], folder: Option<&str>) -> Result<Child> {
    let (program, args) = command.split_first().context("nothing to run")?;
    let mut child = Command::new(program);
    child
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(folder) = folder {
        child.current_dir(folder);
    }
    // SAFETY: setsid is safe to call between fork and exec, and touches no memory of ours.
    unsafe {
        child.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    child.spawn().with_context(|| format!("starting {program}"))
}

/// Runs a program to its end and returns what it printed.
pub fn output(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{program} {}: {}", args.join(" "), error.trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}

pub fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|word| word.to_string()).collect()
}

/// Something only one of our processes does at a time, and a word on it for the others. It ends
/// with the process, however that ends.
pub struct Turn {
    file: File,
}

fn turn(name: &str) -> Result<File> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("no runtime folder")?;
    let path = PathBuf::from(runtime).join(format!("dm-{name}.lock"));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    Ok(options.open(path)?)
}

fn lock(file: &File, how: i32) -> bool {
    // SAFETY: the file is open for the whole call, and flock takes no pointers.
    unsafe { libc::flock(file.as_raw_fd(), how) == 0 }
}

impl Turn {
    /// Takes the turn if nobody has it.
    pub fn take(name: &str, word: &str) -> Result<Option<Self>> {
        let file = turn(name)?;
        let free = lock(&file, libc::LOCK_EX | libc::LOCK_NB);
        free.then(|| Self { file }.say(word)).transpose()
    }

    /// Takes the turn once whoever has it is done.
    pub fn wait(name: &str, word: &str) -> Result<Self> {
        let file = turn(name)?;
        if !lock(&file, libc::LOCK_EX) {
            bail!("waiting for a turn at {name}");
        }
        Self { file }.say(word)
    }

    /// Changes the word for the others.
    pub fn say(mut self, word: &str) -> Result<Self> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        write!(self.file, "{word}")?;
        Ok(self)
    }

    /// The word of whoever has it now.
    pub fn taken(name: &str) -> Option<String> {
        let mut file = turn(name).ok()?;
        if lock(&file, libc::LOCK_SH | libc::LOCK_NB) {
            return None;
        }
        let mut word = String::new();
        file.read_to_string(&mut word).ok()?;
        Some(word)
    }
}
