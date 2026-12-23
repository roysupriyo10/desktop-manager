//! The small picture of a file that was just saved: a screenshot itself, a frame of a video, or
//! the shape of a sound.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageReader, Rgba, RgbaImage};

const BACK: Rgba<u8> = Rgba([0x11, 0x11, 0x11, 255]);
const EDGE: Rgba<u8> = Rgba([0x44, 0x44, 0x44, 255]);
const SIGN: Rgba<u8> = Rgba([255, 255, 255, 255]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Video,
    Sound,
}

impl Kind {
    pub fn of(path: &Path) -> Self {
        match path.extension().and_then(OsStr::to_str) {
            Some("mp4" | "mkv" | "webm" | "mov") => Kind::Video,
            Some("m4a" | "mp3" | "ogg" | "opus" | "wav") => Kind::Sound,
            _ => Kind::Picture,
        }
    }
}

/// The largest size with the picture's shape that fits, and never larger than the picture. A very
/// long one keeps a side that can still be pointed at.
pub fn fit((width, height): (u32, u32), (most_wide, most_high): (u32, u32)) -> (u32, u32) {
    const LEAST: u32 = 48;
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let shrink = (f64::from(most_wide) / width)
        .min(f64::from(most_high) / height)
        .min(1.0);
    let side = |long: f64, most: u32| ((long * shrink).round() as u32).max(LEAST).min(most);
    (side(width, most_wide), side(height, most_high))
}

fn drawn(path: &Path, how: &[&str]) -> Result<DynamicImage> {
    let output = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(how)
        .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])
        .output()
        .context("running ffmpeg")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(image::load_from_memory(&output.stdout)?)
}

/// The picture to make it from.
pub fn open(path: &Path) -> Result<DynamicImage> {
    match Kind::of(path) {
        Kind::Picture => Ok(ImageReader::open(path)?.with_guessed_format()?.decode()?),
        Kind::Video => drawn(path, &[]),
        Kind::Sound => {
            let shape = "aformat=channel_layouts=mono,showwavespic=s=960x320:colors=0x2f9ef4";
            drawn(path, &["-filter_complex", shape])
        },
    }
}

/// A triangle in the middle: this one plays.
fn sign(on: &mut RgbaImage) {
    let (width, height) = (on.width() as f32, on.height() as f32);
    let size = height.min(width) * 0.16;
    let (middle, centre) = (width / 2.0, height / 2.0);
    for (x, y, dot) in on.enumerate_pixels_mut() {
        let (x, y) = (x as f32 + 0.5 - middle, y as f32 + 0.5 - centre);
        let along = (x + size * 0.6) / (size * 1.8);
        if (0.0..=1.0).contains(&along) && y.abs() <= size * (1.0 - along) {
            *dot = SIGN;
        }
    }
}

/// Draws it that large, with an edge of so many dots: blue, green, red and solid, as the screen
/// takes them.
pub fn draw(from: &DynamicImage, kind: Kind, (width, height): (u32, u32), edge: u32) -> Vec<u8> {
    let inner = |side: u32| side.saturating_sub(2 * edge).max(1);
    let (across, down) = (inner(width), inner(height));
    let small = from.resize(across, down, FilterType::Triangle).into_rgba8();
    let mut sheet = RgbaImage::from_pixel(across, down, BACK);
    let left = i64::from((across - small.width().min(across)) / 2);
    let top = i64::from((down - small.height().min(down)) / 2);
    imageops::overlay(&mut sheet, &small, left, top);
    if kind == Kind::Video {
        sign(&mut sheet);
    }
    let mut framed = RgbaImage::from_pixel(width, height, EDGE);
    imageops::replace(&mut framed, &sheet, edge.into(), edge.into());
    let dots = framed.pixels();
    dots.flat_map(|dot| [dot[2], dot[1], dot[0], 255]).collect()
}
