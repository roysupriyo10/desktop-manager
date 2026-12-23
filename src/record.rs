//! Recording the screen, a part of it, or only sound. gpu-screen-recorder has the graphics card
//! encode the picture; sound alone is ffmpeg's, as the other crashes on it (6.2.3). One of our
//! processes stays beside it, and copies the file once it is saved.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local};

use crate::awake::Hold;
use crate::config::Config;
use crate::run::{detached, output, words, Turn};
use crate::{clipboard, popup, screen};

/// What only one of our processes does at a time. Its word is when it began, and the recorder's
/// process.
const TURN: &str = "record";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum What {
    Area,
    Screen,
    Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Sound {
    Both,
    Speakers,
    Mic,
    None,
}

impl What {
    pub const ALL: [What; 3] = [What::Screen, What::Area, What::Sound];

    pub fn label(self) -> &'static str {
        match self {
            What::Area => "Record an area",
            What::Screen => "Record the screen",
            What::Sound => "Record sound",
        }
    }

    fn word(self) -> &'static str {
        match self {
            What::Area => "area",
            What::Screen => "screen",
            What::Sound => "sound",
        }
    }
}

impl Sound {
    const ALL: [Sound; 4] = [Sound::Both, Sound::Speakers, Sound::Mic, Sound::None];

    pub fn label(self) -> &'static str {
        match self {
            Sound::Both => "Speakers and mic",
            Sound::Speakers => "Speakers",
            Sound::Mic => "Mic",
            Sound::None => "No sound",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Sound::Both => "both",
            Sound::Speakers => "speakers",
            Sound::Mic => "mic",
            Sound::None => "none",
        }
    }

    /// Its names, first the recorder's and then PipeWire's. They follow the device in use.
    fn sources(self) -> &'static [(&'static str, &'static str)] {
        const SPEAKERS: (&str, &str) = ("default_output", "@DEFAULT_MONITOR@");
        const MIC: (&str, &str) = ("default_input", "@DEFAULT_SOURCE@");
        match self {
            Sound::Both => &[SPEAKERS, MIC],
            Sound::Speakers => &[SPEAKERS],
            Sound::Mic => &[MIC],
            Sound::None => &[],
        }
    }
}

/// The sounds to pick from, the one picked last first.
pub fn sounds(what: What, last: Option<Sound>) -> Vec<Sound> {
    let mut sounds: Vec<Sound> = Sound::ALL.into();
    sounds.retain(|sound| (what, *sound) != (What::Sound, Sound::None));
    sounds.sort_by_key(|sound| Some(*sound) != last);
    sounds
}

fn kept() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("desktop-manager/record-sound"))
}

/// The sound picked last.
pub fn last() -> Option<Sound> {
    let word = fs::read_to_string(kept()?).ok()?;
    Sound::ALL
        .into_iter()
        .find(|sound| sound.word() == word.trim())
}

fn remember(sound: Sound) {
    if let Some(path) = kept() {
        // Only the order of the list depends on it.
        let _ = path.parent().map(fs::create_dir_all);
        let _ = fs::write(path, sound.word());
    }
}

/// When it began, and the recorder's process once it runs.
fn running() -> Option<(i64, Option<i32>)> {
    let word = Turn::taken(TURN)?;
    let mut parts = word.split(' ');
    let began = parts.next()?.parse().ok()?;
    Some((began, parts.next().and_then(|process| process.parse().ok())))
}

/// Since when it records, when it does.
pub fn since() -> Option<DateTime<Local>> {
    Some(DateTime::from_timestamp(running()?.0, 0)?.into())
}

/// "8s", "1m 12s", "1h 5m".
pub fn length(since: DateTime<Local>, now: DateTime<Local>) -> String {
    let seconds = (now - since).num_seconds().max(0);
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, seconds) => format!("{minutes}m {seconds}s"),
        (hours, minutes, _) => format!("{hours}h {minutes}m"),
    }
}

/// The whole command. `place` is the recorder's words for what of the screen, none for sound
/// alone.
pub fn command(place: &[&str], sound: Sound, codec: &str, to: &str) -> Vec<String> {
    let sources = sound.sources();
    let mut command;
    if place.is_empty() {
        command = words(&["ffmpeg", "-nostdin", "-v", "error"]);
        for (_, source) in sources {
            command.extend(words(&["-f", "pulse", "-i", source]));
        }
        if sources.len() > 1 {
            // Each as loud as it is, and not at half.
            let mix = format!("amix=inputs={}:normalize=0", sources.len());
            command.extend(words(&["-filter_complex", &mix]));
        }
        let format = ["-ac", "2", "-c:a", "aac", "-b:a", "160k"];
        command.extend(words(&format));
        // What there is so far plays too, should it be cut off.
        command.extend(words(&["-movflags", "+hybrid_fragmented"]));
    } else {
        command = words(&["gpu-screen-recorder"]);
        command.extend(words(place));
        command.extend(words(&["-f", "60", "-k", codec, "-q", "very_high"]));
        if !sources.is_empty() {
            // Two in one are mixed into one track, which every player plays.
            let names: Vec<&str> = sources.iter().map(|(name, _)| *name).collect();
            command.extend(words(&["-a", &names.join("|"), "-ac", "aac"]));
        }
        command.push("-o".into());
    }
    command.push(to.into());
    command
}

/// Where the next one is saved, beside the folder of the screenshots and named like them.
fn file(what: What, now: DateTime<Local>) -> Result<PathBuf> {
    let home = dirs::home_dir().context("no home folder")?;
    let (folder, kind) = match what {
        What::Sound => (dirs::audio_dir().unwrap_or(home.join("Music")), "m4a"),
        _ => (dirs::video_dir().unwrap_or(home.join("Videos")), "mp4"),
    };
    let folder = folder.join("Recordings");
    fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    Ok(folder.join(format!("{}.{kind}", now.format("%d-%m-%y_%H-%M-%S"))))
}

/// Reads what was picked, "800x600+0+0", or with a screen's name after it.
pub fn picked(line: &str) -> Option<(What, String)> {
    let mut words = line.split_whitespace();
    let area = words.next()?;
    Some(match words.next() {
        Some(screen) => (What::Screen, screen.into()),
        None => (What::Area, area.into()),
    })
}

/// Lets a person draw an area, or click a window or a screen. None when they would rather not.
fn pick() -> Option<(What, String)> {
    // Without them, there is still drawing.
    let places = screen::places().unwrap_or_default();
    let mut picker = Command::new("slurp")
        .args(["-f", "%wx%h+%x+%y %l"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    picker.stdin.take()?.write_all(places.as_bytes()).ok()?;
    let done = picker.wait_with_output().ok()?;
    let line = String::from_utf8(done.stdout).ok()?;
    picked(&line).filter(|_| done.status.success())
}

/// Starts to record. For an area, a person picks one first; none picked, nothing recorded. `on` is
/// the connector of a screen, or else the one in use is meant.
pub fn start(what: What, sound: Sound, on: Option<String>) -> Result<()> {
    if since().is_some() {
        bail!("it is recording already");
    }
    let (what, place) = match what {
        What::Area => {
            let how = "Drag over a part, or click a window or a screen. Esc for none.";
            match popup::meanwhile(what.label(), how, pick)? {
                Some(picked) => picked,
                None => return popup::message("Not recording", "nothing was picked", false),
            }
        },
        What::Screen => (
            what,
            on.map_or_else(|| Ok(screen::focused()?.connector), Ok::<_, anyhow::Error>)?,
        ),
        What::Sound => (what, String::new()),
    };
    remember(sound);
    let dm = std::env::current_exe()?.to_string_lossy().into_owned();
    let hold = [&dm, "record", what.word(), "--sound", sound.word()];
    detached(&words(&[&hold[..], &["--hold", &place]].concat()), None)
}

/// Ends the recording, and returns once the file is saved.
pub fn stop() -> Result<()> {
    let (_, process) = running().context("nothing is being recorded")?;
    let process = process.context("it has not begun yet")?;
    // SAFETY: a plain signal, to the recorder that has the turn.
    unsafe { libc::kill(process, libc::SIGINT) };
    let end = Instant::now() + Duration::from_secs(30);
    while running().is_some_and(|(_, other)| other == Some(process)) {
        if Instant::now() > end {
            bail!("the recorder does not end");
        }
        sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Marks HEVC the way Apple's players want it. The picture and the sound stay as they are.
fn mark(path: &Path) -> Result<()> {
    let marked = path.with_extension("part.mp4");
    let (from, to) = (path.to_string_lossy(), marked.to_string_lossy());
    let how = ["-map", "0", "-c", "copy", "-tag:v", "hvc1"];
    let quiet = ["-nostdin", "-v", "error", "-y", "-i", &from];
    let done = output("ffmpeg", &[&quiet[..], &how, &[&to]].concat());
    if done.is_err() {
        let _ = fs::remove_file(&marked);
    }
    done?;
    Ok(fs::rename(&marked, path)?)
}

/// "~/Videos/Recordings/23-12-26_23-59-01.mp4".
fn short(path: &Path) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Stays while it records, and then for as long as the file is on the clipboard. `place` is the
/// screen or the area.
pub fn hold(what: What, sound: Sound, place: &str, config: &Config) -> Result<()> {
    let began = Local::now();
    let Some(turn) = Turn::take(TURN, &began.timestamp().to_string())? else {
        bail!("it is recording already");
    };
    let path = file(what, began)?;
    let to = path.to_string_lossy();
    let place: &[&str] = match what {
        What::Area => &["-w", "region", "-region", place],
        What::Screen => &["-w", place],
        What::Sound => &[],
    };
    let command = command(place, sound, &config.record_codec, &to);
    // Gone before it begins, so that it is not in the picture.
    popup::meanwhile("Recording", "Super+D and Enter stops it", || {
        sleep(Duration::from_millis(1200))
    })?;
    sleep(Duration::from_millis(100));
    let began = Local::now();
    let awake = Hold::new("recording")?;
    let recorder = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", command[0]))?;
    let turn = turn.say(&format!("{} {}", began.timestamp(), recorder.id()))?;
    let ended = recorder.wait_with_output()?;
    let length = length(began, Local::now());
    if !fs::metadata(&path).is_ok_and(|file| file.len() > 0) {
        let _ = fs::remove_file(&path);
        let said = String::from_utf8_lossy(&ended.stderr);
        let mut lines = said.lines().rev().filter(|line| !line.trim().is_empty());
        let last = lines.clone().next();
        let why = lines.find(|line| line.contains("error")).or(last);
        bail!("nothing was recorded: {}", why.unwrap_or("no reason given"));
    }
    if what != What::Sound && config.record_codec == "hevc" {
        // It plays nearly everywhere without the mark too.
        if let Err(error) = mark(&path) {
            eprintln!("marking {to}: {error:#}");
        }
    }
    drop((turn, awake));
    // ffmpeg's own word for being told to stop.
    const TOLD: i32 = 255;
    let how = match ended.status.code() {
        Some(0 | TOLD) => length,
        _ => format!("{length}, and it ended by itself"),
    };
    popup::message(
        "Recording saved and copied",
        &format!("{how}\n{}", short(&path)),
        false,
    )?;
    let dm = std::env::current_exe()?.to_string_lossy().into_owned();
    detached(&words(&[&dm, "preview", &to]), None)?;
    clipboard::hold(&path)
}
