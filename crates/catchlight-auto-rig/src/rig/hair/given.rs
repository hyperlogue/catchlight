//! The locks as a picture over the drawing gives them, each in a flat colour
//! of its own from its root to its tip.

use glam::{DVec2, dvec2};

use super::super::layers::{HairPiece, Layer, Stack};
use super::grown;
use super::sheet::{Sheet, opacity};
use crate::grid::{Grid, Rgba8};
use crate::ops::filter;

/// How far a colour is from grey at least, and how far apart two of them are.
const VIVID: u8 = 80;
const APART: f32 = 50.0;
/// How much the pixels of a flat colour vary.
const FLAT: f32 = 48.0;
/// The share of what is painted that a colour covers at least.
const LEAST: f64 = 0.0004;
/// Working pixels by which the picture may miss the drawing.
const MISS: usize = 5;
/// More than one lock is near.
pub const SEVERAL: u32 = u32::MAX;

pub struct Given {
    /// 0 where it names no lock.
    names: Grid<u32>,
    /// Pixels per canvas pixel.
    scale: DVec2,
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    let sum: f32 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    sum.sqrt()
}

/// The colours that cover the most, none close to another one.
fn palette(picture: &Rgba8) -> Vec<[f32; 3]> {
    let mut bins = vec![([0.0_f64; 3], 0_usize); 1 << 12];
    for pixel in picture.data() {
        if let Some([r, g, b]) = vivid(*pixel) {
            let bin = [r, g, b].map(|v| usize::from(v as u8 >> 4));
            let (sum, count) = &mut bins[(bin[0] << 8) | (bin[1] << 4) | bin[2]];
            for (sum, v) in sum.iter_mut().zip([r, g, b]) {
                *sum += f64::from(v);
            }
            *count += 1;
        }
    }
    let all: usize = bins.iter().map(|(_, count)| count).sum();
    bins.retain(|(_, count)| *count as f64 > LEAST * all as f64);
    bins.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut found: Vec<[f32; 3]> = Vec::new();
    for (sum, count) in bins {
        let mean = sum.map(|v| (v / count as f64) as f32);
        if found.iter().all(|&other| apart(mean, other) > APART) {
            found.push(mean);
        }
    }
    found
}

fn vivid([r, g, b, a]: [u8; 4]) -> Option<[f32; 3]> {
    let spread = r.max(g).max(b) - r.min(g).min(b);
    (a > 127 && spread > VIVID).then(|| [r, g, b].map(f32::from))
}

impl Given {
    pub fn read(picture: &Rgba8, world: DVec2) -> Self {
        let colours = palette(picture);
        let (h, w) = picture.shape();
        let names = Grid::par_from_fn(h, w, |y, x| {
            let Some(own) = vivid(picture[(y, x)]) else {
                return 0;
            };
            let beside = [
                (y.saturating_sub(1), x),
                ((y + 1).min(h - 1), x),
                (y, x.saturating_sub(1)),
                (y, (x + 1).min(w - 1)),
            ];
            let flat = beside.iter().all(|&at| {
                let [r, g, b, _] = picture[at].map(f32::from);
                apart(own, [r, g, b]) < FLAT
            });
            let near = colours
                .iter()
                .position(|&colour| apart(own, colour) < APART);
            near.filter(|_| flat).map_or(0, |at| at as u32 + 1)
        });
        Self {
            names,
            scale: dvec2(w as f64, h as f64) / world,
        }
    }

    fn at(&self, p: DVec2) -> u32 {
        let at = p * self.scale;
        let inside = at.cmpge(DVec2::ZERO).all()
            && at.x < self.names.w() as f64
            && at.y < self.names.h() as f64;
        if inside {
            self.names[(at.y as usize, at.x as usize)]
        } else {
            0
        }
    }

    /// The lock that lies all around each working pixel of `sheet` where
    /// `layer` shows.
    pub fn on(&self, stack: &Stack, layer: &Layer, sheet: &Sheet) -> Grid<u32> {
        let (h, w) = sheet.alpha.shape();
        let above = stack.layers.iter().filter(|l| {
            HairPiece::of(l).is_some() && l.rank > layer.rank && !l.tag.contains("shadow")
        });
        let step = DVec2::splat(1.0 / sheet.scale);
        let roof = opacity(above, sheet.origin, step, (h, w)).map(|&a| a > 0.3);
        let roof = grown(&roof, MISS / 2);
        let solid = sheet.solid();
        around(&Grid::par_from_fn(h, w, |y, x| {
            let p = sheet.to_canvas(dvec2(x as f64, y as f64) + 0.5);
            if solid[(y, x)] && !roof[(y, x)] {
                self.at(p)
            } else {
                0
            }
        }))
    }
}

/// The lock that lies all around each place, `SEVERAL` where one ends near it
/// and 0 where the picture tells nothing. It tells the locks apart but misses
/// their borders by a little.
fn around(names: &Grid<u32>) -> Grid<u32> {
    let near = (2 * MISS + 1, 2 * MISS + 1);
    let most = filter::maximum(names, near);
    let least = names.map(|&name| if name > 0 { name } else { SEVERAL });
    let least = filter::minimum(&least, near);
    most.zip(&least, |&most, &least| match most {
        0 => 0,
        _ if most == least => most,
        _ => SEVERAL,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_names_flat_colours_and_is_unsure_where_two_of_them_meet() {
        let picture = Rgba8::from_fn(60, 100, |y, x| {
            let noise = ((7 * x + 13 * y) % 11) as u8;
            match (y, x) {
                (0..20, _) => [250, 250, 245, 255],
                (_, 0..40) => [240 + noise, noise, 0, 255],
                (_, 40) => [128, noise, 128, 255],
                (_, 41..80) => [noise, 0, 240 + noise, 255],
                _ => [90, 90, 90 + noise, 255],
            }
        });
        let given = Given::read(&picture, dvec2(200.0, 120.0));
        let [red, blue] = [[40.0, 80.0], [120.0, 80.0]].map(|p| given.at(p.into()));
        assert!(red > 0 && blue > 0 && red != blue);
        for p in [
            [40.0, 20.0],
            [81.0, 80.0],
            [180.0, 80.0],
            [-3.0, 80.0],
            [40.0, 130.0],
        ] {
            assert_eq!(given.at(p.into()), 0, "{p:?}");
        }
        let around = around(&given.names);
        let across = [20, 32, 38, 43, 49, 70, 90].map(|x| around[(45, x)]);
        assert_eq!(across, [red, red, SEVERAL, SEVERAL, blue, blue, 0]);
    }
}
