//! The wallpaper, blurred and darkened, for behind the lock screen. It is kept small: the screen
//! stretches it, and a blurred picture looks the same for it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::{imageops, ImageReader};

const WIDTH: u32 = 480;
/// In dots of the small picture.
const BLUR: f32 = 5.0;
/// How much of the picture's light is left, for the text in front of it.
const LIGHT: f32 = 0.5;

pub struct Backdrop {
    pub width: u32,
    pub height: u32,
    /// Four bytes a dot: blue, green, red and nothing.
    pub pixels: Vec<u8>,
}

/// The wallpaper in use, which the `appearance` command points at.
fn wallpaper() -> Result<PathBuf> {
    let settings = dirs::config_dir().context("no settings folder")?;
    Ok(settings
        .join("appearance/wallpaper-current")
        .canonicalize()?)
}

impl Backdrop {
    /// Makes it from any picture.
    pub fn new(picture: &Path) -> Result<Self> {
        let picture = ImageReader::open(picture)?
            .with_guessed_format()?
            .decode()?;
        let height = (WIDTH * picture.height()).div_ceil(picture.width().max(1));
        let small = picture.thumbnail_exact(WIDTH, height.max(1)).into_rgb8();
        let soft = imageops::blur(&small, BLUR);
        let dark = |part: u8| (f32::from(part) * LIGHT).round() as u8;
        let dots = soft.pixels();
        Ok(Self {
            width: soft.width(),
            height: soft.height(),
            pixels: dots
                .flat_map(|dot| [dark(dot[2]), dark(dot[1]), dark(dot[0]), 255])
                .collect(),
        })
    }

    /// That of the wallpaper in use. Reading a large picture takes a while, so the small one is
    /// kept until the wallpaper changes.
    pub fn load() -> Result<Self> {
        let wallpaper = wallpaper()?;
        let about = wallpaper.metadata()?;
        let mut mark = DefaultHasher::new();
        let look = (WIDTH, BLUR.to_bits(), LIGHT.to_bits());
        (&wallpaper, about.len(), about.modified()?, look).hash(&mut mark);
        let folder = dirs::cache_dir().context("no cache folder")?;
        let folder = folder.join("desktop-manager");
        let kept = folder.join(format!("lock-{:016x}-{WIDTH}", mark.finish()));
        if let Some(backdrop) = std::fs::read(&kept).ok().and_then(Self::from_kept) {
            return Ok(backdrop);
        }
        let backdrop = Self::new(&wallpaper)?;
        std::fs::create_dir_all(&folder)?;
        for old in std::fs::read_dir(&folder)?.flatten() {
            if old.file_name().to_string_lossy().starts_with("lock-") {
                std::fs::remove_file(old.path())?;
            }
        }
        std::fs::write(kept, &backdrop.pixels)?;
        Ok(backdrop)
    }

    fn from_kept(pixels: Vec<u8>) -> Option<Self> {
        let row = WIDTH as usize * 4;
        let whole = !pixels.is_empty() && pixels.len().is_multiple_of(row);
        whole.then(|| Self {
            width: WIDTH,
            height: (pixels.len() / row) as u32,
            pixels,
        })
    }

    /// The part that fills a screen of that shape, as Sway shows the wallpaper: its left, top,
    /// width and height.
    pub fn part(&self, screen: (u32, u32)) -> (f64, f64, f64, f64) {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        let (across, down) = (f64::from(screen.0.max(1)), f64::from(screen.1.max(1)));
        let scale = (width / across).min(height / down);
        let (part, deep) = (across * scale, down * scale);
        ((width - part) / 2.0, (height - deep) / 2.0, part, deep)
    }
}
