//! Letters and boxes on a clear sheet, in the colours of the desktop.

use std::fs::File;

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use anyhow::{Context, Result};

use crate::browse::Browser;
use crate::run::output;

const FAMILY: &str = "IosevkaTerm Nerd Font Mono";

/// Sizes in the units windows are laid out in; the sheet is drawn at the screen's own scale.
pub const LEFT: i32 = 92;
pub const TOP: i32 = 76;
const LETTER: f32 = 30.0;
const ROW: f32 = 54.0;
const FIRST_ROW: f32 = 90.0;
const LABEL: f32 = 48.0;
const HINT: f32 = 468.0;
const GAP: f32 = 24.0;
/// The lock screen's: its large letters, and where its prompt starts.
const CLOCK: f32 = 132.0;
const PROMPT: f32 = 236.0;

type Colour = [f32; 3];
const WHITE: Colour = [1.0, 1.0, 1.0];
const TEXT: Colour = [0.8, 0.8, 0.8];
const ROWS: Colour = [0.72, 0.72, 0.72];
const DIM: Colour = [0.52, 0.52, 0.52];
const ACCENT: Colour = [0.18, 0.62, 0.957];
const SHELL: Colour = [0.98, 0.741, 0.184];

/// What lies behind the sheet: #111111, see-through. One pixel, stretched over the screen.
pub const BACKDROP: [u8; 4] = {
    const ALPHA: u32 = 219;
    let shade = (0x11 * ALPHA / 255) as u8;
    [shade, shade, shade, ALPHA as u8]
};

pub struct Fonts {
    medium: FontRef<'static>,
    bold: FontRef<'static>,
}

fn font(style: &str) -> Result<FontRef<'static>> {
    let found = output(
        "fc-match",
        &[
            "-f",
            "%{file}\n%{index}",
            &format!("{FAMILY}:style={style}"),
        ],
    )?;
    let (path, index) = found.split_once('\n').context("fc-match found no font")?;
    let file = File::open(path).with_context(|| format!("opening {path}"))?;
    // SAFETY: a font file of the system's, which is replaced and never changed in place. It is
    // read a page at a time, and kept until the menu closes.
    let bytes: &'static [u8] = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file)? }));
    FontRef::try_from_slice_and_index(bytes, index.trim().parse()?)
        .with_context(|| format!("reading {path}"))
}

impl Fonts {
    pub fn load() -> Result<Self> {
        std::thread::scope(|scope| {
            let bold = scope.spawn(|| font("Bold"));
            Ok(Self {
                medium: font("Medium")?,
                bold: bold.join().expect("no panic in a font")?,
            })
        })
    }
}

/// The size of the sheet on a screen that large.
pub fn sheet(width: u32, height: u32) -> (u32, u32) {
    let left = |all: u32, start: i32| all.saturating_sub(start as u32 + 24).max(1);
    (left(width, LEFT).min(1500), left(height, TOP))
}

/// How many rows a sheet has room for.
pub fn room(height: u32) -> usize {
    ((height as f32 - FIRST_ROW) / ROW).max(1.0) as usize
}

/// The row at a height on the sheet.
pub fn row_at(y: f64) -> Option<usize> {
    let row = (y as f32 - FIRST_ROW) / ROW;
    (row >= 0.0).then_some(row as usize)
}

pub struct Sheet<'a> {
    /// Four bytes a pixel: blue, green, red and how solid, already multiplied by it.
    pub pixels: &'a mut [u8],
    pub width: usize,
    pub height: usize,
    pub scale: f32,
}

impl Sheet<'_> {
    fn dot(&mut self, x: i32, y: i32, colour: Colour, solid: f32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let place = (y as usize * self.width + x as usize) * 4;
        let solid = solid.clamp(0.0, 1.0);
        for (byte, part) in self.pixels[place..place + 4]
            .iter_mut()
            .zip([colour[2], colour[1], colour[0], 1.0])
        {
            let under = f32::from(*byte) * (1.0 - solid);
            *byte = (part * solid * 255.0 + under).round() as u8;
        }
    }

    fn block(&mut self, x: f32, y: f32, width: f32, height: f32, colour: Colour) {
        let at = |value: f32| (value * self.scale).round() as i32;
        let (left, right, top, bottom) = (at(x), at(x + width), at(y), at(y + height));
        for y in top..bottom {
            for x in left..right {
                self.dot(x, y, colour, 1.0);
            }
        }
    }

    /// Writes from `x`, centred on `middle`, no further than `end`. Returns where it stopped.
    fn write(
        &mut self,
        font: &FontRef,
        text: &str,
        x: f32,
        middle: f32,
        end: f32,
        colour: Colour,
    ) -> f32 {
        self.write_large(LETTER, font, text, (x, middle, end), colour)
    }

    /// The same with letters of any height, from `x`, on `middle`, to `end`.
    fn write_large(
        &mut self,
        letter: f32,
        font: &FontRef,
        text: &str,
        (x, middle, end): (f32, f32, f32),
        colour: Colour,
    ) -> f32 {
        let units = font.units_per_em().unwrap_or(1000.0);
        let size = PxScale::from(letter * self.scale * font.height_unscaled() / units);
        let sized = font.as_scaled(size);
        let step = sized.h_advance(font.glyph_id('0'));
        let base = middle * self.scale + (sized.ascent() + sized.descent()) / 2.0;
        let mut pen = x * self.scale;
        let end = end * self.scale;
        let mut letters = text.chars().peekable();
        while let Some(letter) = letters.next() {
            let cut = letters.peek().is_some() && pen + 2.0 * step > end;
            let letter = if cut { '…' } else { letter };
            let glyph = font
                .glyph_id(letter)
                .with_scale_and_position(size, point(pen, base));
            if let Some(shape) = font.outline_glyph(glyph) {
                let corner = shape.px_bounds().min;
                shape.draw(|x, y, solid| {
                    let (x, y) = (corner.x as i32 + x as i32, corner.y as i32 + y as i32);
                    self.dot(x, y, colour, solid);
                });
            }
            pen += step;
            if cut {
                break;
            }
        }
        pen / self.scale
    }

    pub fn draw(&mut self, menu: &Browser, fonts: &Fonts) {
        self.pixels.fill(0);
        let end = self.width as f32 / self.scale;
        let middle = ROW / 2.0;
        let after = self.write(&fonts.bold, &menu.path(), LABEL, middle, end, ACCENT);
        let (sign, colour) = if menu.in_shell() {
            (" ! ", SHELL)
        } else {
            (" $ ", ACCENT)
        };
        let after = self.write(&fonts.bold, sign, after, middle, end, colour);
        let typed = menu.written();
        let caret = self.write(&fonts.bold, &typed, after, middle, end, TEXT);
        self.block(caret, middle - 17.0, 2.0, 34.0, ACCENT);
        if typed.is_empty() {
            self.write(
                &fonts.medium,
                menu.suggestion(),
                caret + 8.0,
                middle,
                end,
                DIM,
            );
        }
        if let Some((value, words)) = menu.preview() {
            let middle = FIRST_ROW + ROW / 2.0;
            let colour = if value.is_empty() { DIM } else { WHITE };
            let after = self.write(&fonts.bold, &value, LABEL, middle, end, ACCENT);
            let start = if value.is_empty() { LABEL } else { after + GAP };
            self.write(&fonts.medium, &words, start, middle, end, colour);
            return;
        }
        for (line, (chosen, row)) in menu.view().enumerate() {
            let middle = FIRST_ROW + ROW * (line as f32 + 0.5);
            let font = if chosen { &fonts.bold } else { &fonts.medium };
            if chosen {
                self.write(&fonts.bold, "›", 0.0, middle, end, ACCENT);
            }
            let stop = if row.hint.is_empty() { end } else { HINT - GAP };
            let colour = if chosen { WHITE } else { ROWS };
            self.write(font, &row.label, LABEL, middle, stop, colour);
            let colour = if chosen { TEXT } else { DIM };
            let after = self.write(font, &row.hint, HINT, middle, end - 3.0 * GAP, colour);
            if row.tick {
                self.write(&fonts.bold, "\u{f012c}", after + GAP, middle, end, ACCENT);
            }
        }
    }

    /// The lock screen: the time, the prompt for the password, and what came meanwhile.
    pub fn draw_lock(&mut self, lock: &Lock, fonts: &Fonts) {
        self.pixels.fill(0);
        let end = self.width as f32 / self.scale;
        let time = (LABEL, CLOCK / 2.0, end);
        self.write_large(CLOCK, &fonts.bold, &lock.time, time, WHITE);
        let middle = CLOCK + ROW / 2.0;
        self.write(&fonts.medium, &lock.date, LABEL, middle, end, TEXT);

        let middle = PROMPT + ROW / 2.0;
        let prompt = format!("{} $ ", lock.person);
        let after = self.write(&fonts.bold, &prompt, LABEL, middle, end, ACCENT);
        let dots = "•".repeat(lock.letters);
        let caret = self.write(&fonts.bold, &dots, after, middle, end, WHITE);
        self.block(caret, middle - 17.0, 2.0, 34.0, ACCENT);
        let colour = if lock.wrong { SHELL } else { TEXT };
        self.write(&fonts.medium, lock.note, caret + 8.0, middle, end, colour);

        for (line, (app, title)) in lock.notices.iter().enumerate() {
            let middle = PROMPT + ROW * (line as f32 + 2.5);
            self.write(&fonts.medium, app, LABEL, middle, HINT - GAP, WHITE);
            self.write(&fonts.medium, title, HINT, middle, end, TEXT);
        }
    }
}

/// How many notifications a lock screen of that height has room for.
pub fn lock_room(height: u32) -> usize {
    ((height as f32 - PROMPT) / ROW - 3.0).max(0.0) as usize
}

/// What the lock screen says.
pub struct Lock<'a> {
    pub time: String,
    pub date: String,
    pub person: &'a str,
    /// How many letters are typed.
    pub letters: usize,
    /// Said after them.
    pub note: &'a str,
    pub wrong: bool,
    /// Each one's app and title.
    pub notices: &'a [(String, String)],
}
