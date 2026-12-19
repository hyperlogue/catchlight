//! Labels written on the pictures the editor draws: a 5 by 7 pixel font,
//! scaled up whole, white on a dark plate.

use image::{Rgba, RgbaImage};

const PLATE: Rgba<u8> = Rgba([0x20, 0x20, 0x20, 0xff]);
const INK: Rgba<u8> = Rgba([0xff, 0xff, 0xff, 0xff]);

/// A row to a string, `#` inked. Every letter is written as a capital.
#[expect(clippy::too_many_lines, reason = "one table, a glyph to a line")]
const fn glyph(c: char) -> [&'static str; 7] {
    match c {
        'a' => [
            ".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#",
        ],
        'b' => [
            "####.", "#...#", "#...#", "####.", "#...#", "#...#", "####.",
        ],
        'c' => [
            ".###.", "#...#", "#....", "#....", "#....", "#...#", ".###.",
        ],
        'd' => [
            "####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####.",
        ],
        'e' => [
            "#####", "#....", "#....", "####.", "#....", "#....", "#####",
        ],
        'f' => [
            "#####", "#....", "#....", "####.", "#....", "#....", "#....",
        ],
        'g' => [
            ".###.", "#...#", "#....", "#.###", "#...#", "#...#", ".####",
        ],
        'h' => [
            "#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#",
        ],
        'i' => [
            ".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###.",
        ],
        'j' => [
            "..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##..",
        ],
        'k' => [
            "#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#",
        ],
        'l' => [
            "#....", "#....", "#....", "#....", "#....", "#....", "#####",
        ],
        'm' => [
            "#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#",
        ],
        'n' => [
            "#...#", "#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#",
        ],
        'o' => [
            ".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.",
        ],
        'p' => [
            "####.", "#...#", "#...#", "####.", "#....", "#....", "#....",
        ],
        'q' => [
            ".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#",
        ],
        'r' => [
            "####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#",
        ],
        's' => [
            ".####", "#....", "#....", ".###.", "....#", "....#", "####.",
        ],
        't' => [
            "#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..",
        ],
        'u' => [
            "#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.",
        ],
        'v' => [
            "#...#", "#...#", "#...#", "#...#", "#...#", ".#.#.", "..#..",
        ],
        'w' => [
            "#...#", "#...#", "#...#", "#.#.#", "#.#.#", "#.#.#", ".#.#.",
        ],
        'x' => [
            "#...#", "#...#", ".#.#.", "..#..", ".#.#.", "#...#", "#...#",
        ],
        'y' => [
            "#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#..",
        ],
        'z' => [
            "#####", "....#", "...#.", "..#..", ".#...", "#....", "#####",
        ],
        '0' => [
            ".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###.",
        ],
        '1' => [
            "..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###.",
        ],
        '2' => [
            ".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####",
        ],
        '3' => [
            "#####", "...#.", "..#..", "...#.", "....#", "#...#", ".###.",
        ],
        '4' => [
            "...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#.",
        ],
        '5' => [
            "#####", "#....", "####.", "....#", "....#", "#...#", ".###.",
        ],
        '6' => [
            "..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###.",
        ],
        '7' => [
            "#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#...",
        ],
        '8' => [
            ".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###.",
        ],
        '9' => [
            ".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##..",
        ],
        '.' => [
            ".....", ".....", ".....", ".....", ".....", ".##..", ".##..",
        ],
        ',' => [
            ".....", ".....", ".....", ".....", ".##..", "..#..", ".#...",
        ],
        ':' => [
            ".....", ".##..", ".##..", ".....", ".##..", ".##..", ".....",
        ],
        '=' => [
            ".....", ".....", "#####", ".....", "#####", ".....", ".....",
        ],
        '-' => [
            ".....", ".....", ".....", "#####", ".....", ".....", ".....",
        ],
        '+' => [
            ".....", "..#..", "..#..", "#####", "..#..", "..#..", ".....",
        ],
        '_' => [
            ".....", ".....", ".....", ".....", ".....", ".....", "#####",
        ],
        '/' => [
            ".....", "....#", "...#.", "..#..", ".#...", "#....", ".....",
        ],
        '(' => [
            "...#.", "..#..", ".#...", ".#...", ".#...", "..#..", "...#.",
        ],
        ')' => [
            ".#...", "..#..", "...#.", "...#.", "...#.", "..#..", ".#...",
        ],
        '%' => [
            "##...", "##..#", "...#.", "..#..", ".#...", "#..##", "...##",
        ],
        '#' => [
            ".#.#.", ".#.#.", "#####", ".#.#.", "#####", ".#.#.", ".#.#.",
        ],
        '|' => [
            "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..",
        ],
        '?' => [
            ".###.", "#...#", "....#", "...#.", "..#..", ".....", "..#..",
        ],
        _ => [
            ".....", ".....", ".....", ".....", ".....", ".....", ".....",
        ],
    }
}

/// The pixel size of a font pixel for text that sits on a picture
/// `picture_height` pixels high: legible on a large cell, not crowding a
/// small one.
pub fn scale_for(picture_height: u32) -> u32 {
    (picture_height / 220).clamp(2, 4)
}

/// How tall a band of text written at `scale` is.
pub const fn band_height(scale: u32) -> u32 {
    11 * scale
}

/// How wide `text` is written at `scale`, with its plate's margins.
pub fn width_of(text: &str, scale: u32) -> u32 {
    6 * scale * text.chars().count() as u32 + 3 * scale
}

fn ink(out: &mut RgbaImage, x: u32, y: u32, scale: u32, text: &str) {
    for (at, c) in text.chars().enumerate() {
        let left = x + 6 * scale * at as u32;
        for (row, bits) in glyph(c.to_ascii_lowercase()).iter().enumerate() {
            for (column, bit) in bits.chars().enumerate() {
                if bit != '#' {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = left + column as u32 * scale + dx;
                        let py = y + row as u32 * scale + dy;
                        if let Some(pixel) = out.get_pixel_mut_checked(px, py) {
                            *pixel = INK;
                        }
                    }
                }
            }
        }
    }
}

/// Writes `text` on a dark plate just large enough for it, its top-left
/// corner at (`x`, `y`), clipped to `out`.
#[cfg(not(target_arch = "wasm32"))]
pub fn plate(out: &mut RgbaImage, x: u32, y: u32, scale: u32, text: &str) {
    let (width, height) = (width_of(text, scale), 10 * scale);
    fill(out, x, y, width, height);
    ink(out, x + 2 * scale, y + 2 * scale, scale, text);
}

/// A dark band `width` across and [`band_height`] tall at (`x`, `y`),
/// `text` written in it, cut short with `..` where it would not fit.
pub fn band(out: &mut RgbaImage, x: u32, y: u32, width: u32, scale: u32, text: &str) {
    fill(out, x, y, width, band_height(scale));
    let room = (width.saturating_sub(3 * scale) / (6 * scale)) as usize;
    let count = text.chars().count();
    let shown: String = if count <= room {
        text.to_owned()
    } else {
        let mut cut: String = text.chars().take(room.saturating_sub(2)).collect();
        cut.push_str("..");
        cut
    };
    ink(out, x + 2 * scale, y + 2 * scale, scale, &shown);
}

fn fill(out: &mut RgbaImage, x: u32, y: u32, width: u32, height: u32) {
    for dy in 0..height {
        for dx in 0..width {
            if let Some(pixel) = out.get_pixel_mut_checked(x + dx, y + dy) {
                *pixel = PLATE;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_a_label_needs_has_a_glyph() {
        let blank = glyph(' ');
        for c in "abcdefghijklmnopqrstuvwxyz0123456789.,:=-+_/()%#|?".chars() {
            assert_ne!(glyph(c), blank, "{c:?} has no glyph");
            assert!(glyph(c).iter().all(|row| row.len() == 5), "{c:?}");
        }
    }

    #[test]
    fn a_band_cuts_long_text_short_and_stays_in_its_box() {
        let mut out = RgbaImage::from_pixel(60, 40, Rgba([0, 200, 0, 255]));
        band(&mut out, 0, 0, 60, 2, "viseme:aa=1,viseme:ow=1");
        for (x, y, p) in out.enumerate_pixels() {
            if y >= band_height(2) {
                assert_eq!(*p, Rgba([0, 200, 0, 255]), "({x}, {y}) is under the band");
            } else {
                assert!(*p == PLATE || *p == INK);
            }
        }
    }
}
