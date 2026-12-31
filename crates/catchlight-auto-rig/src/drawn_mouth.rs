//! Open mouths drawn from a character's own closed mouth, for a drawing that
//! comes without a mouth sheet or mouth pictures. The drawn line parts into
//! the opening's upper and lower edges, each the line itself moved, and a
//! cavity, teeth and a tongue fill the space between. The pictures share the
//! closed mouth's pixel scale, as [`crate::ExpressionPictures`] wants.

use std::f64::consts::PI;

use crate::grid::{Grid, Mask, Rgba8};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::paint::contact;
use crate::rig::expression_guides::MouthName;

/// How tall the widest opening is, as a share of the line's length.
const OPEN_HEIGHT: f64 = 0.62;
/// How much of an opening the upper edge makes by rising; the lower edge
/// drops the rest.
const OPEN_LIFT: f64 = 0.1;
/// A rounded mouth's width as a share of the line's, and its height as a
/// share of its own width.
const ROUND_WIDTH: f64 = 0.6;
const ROUND_HEIGHT: f64 = 0.95;
const ROUND_LIFT: f64 = 0.38;
/// Interior colours, mixed with the line's own colour for the cavity.
const CAVITY: [f64; 3] = [0.42, 0.10, 0.13];
const TEETH: [f64; 3] = [0.97, 0.95, 0.94];
const TONGUE: [f64; 3] = [0.88, 0.52, 0.52];

/// The drawn line: its centre row in each column it crosses.
struct Line {
    centre: Vec<f64>,
    start: usize,
    end: usize,
    half: f64,
    /// How much each pixel is the line rather than the lips or skin a
    /// mouth layer may also hold, 0 to 1.
    ink: Grid<f64>,
    darkest: [f64; 3],
}

fn light([r, g, b, _]: [u8; 4]) -> f64 {
    (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)) / 255.0
}

impl Line {
    fn measure(closed: &Rgba8) -> Option<Self> {
        let (h, w) = closed.shape();
        let mut shown: Vec<f64> = closed
            .data()
            .iter()
            .filter(|p| p[3] >= 128)
            .map(|&p| light(p))
            .collect();
        if shown.is_empty() {
            return None;
        }
        shown.sort_by(f64::total_cmp);
        let darkest = shown[0];
        // The lightest paint is the skin or lips around the line; a layer of
        // line alone has none, and its whole stroke counts.
        let paper = shown[shown.len() * 9 / 10].max(darkest + 0.35);
        if paper - darkest < 0.2 || darkest > 0.75 {
            return None;
        }
        let ink = closed.map(|&p| {
            f64::from(p[3]) / 255.0 * ((paper - light(p)) / (paper - darkest)).clamp(0.0, 1.0)
        });
        let mut centre = vec![f64::NAN; w];
        let mut thickest = 0usize;
        // The shadow under the lips can be as dark as their line.
        let seam = contact::seam(closed);
        let on_line = |y: usize, x: usize| seam.as_ref().is_none_or(|seam| seam.covers(y, x));
        for (x, at) in centre.iter_mut().enumerate() {
            let mut column = ink.column(x);
            for (y, ink) in column.iter_mut().enumerate() {
                *ink *= f64::from(u8::from(on_line(y, x)));
            }
            let most = column.iter().copied().fold(0.0, f64::max);
            if most < 0.6 {
                continue;
            }
            let (mut sum, mut weight) = (0.0, 0.0);
            for (y, &d) in column.iter().enumerate().filter(|(_, d)| **d >= 0.6 * most) {
                sum += y as f64 * d;
                weight += d;
            }
            *at = sum / weight;
            thickest = thickest.max(column.iter().filter(|&&d| d >= 0.5 * most).count());
        }
        let start = centre.iter().position(|c| c.is_finite())?;
        let end = centre.iter().rposition(|c| c.is_finite())?;
        if end < start + 4 || h < 2 {
            return None;
        }
        let known: Vec<(f64, f64)> = (start..=end)
            .filter(|&x| centre[x].is_finite())
            .map(|x| (x as f64, centre[x]))
            .collect();
        let (xs, ys): (Vec<f64>, Vec<f64>) = known.into_iter().unzip();
        let filled: Vec<f64> = (start..=end)
            .map(|x| crate::ops::math::interp(x as f64, &xs, &ys))
            .collect();
        let smooth = gaussian_1d(&filled, 1.5, Edge::Reflect);
        for (x, y) in (start..=end).zip(smooth) {
            centre[x] = y;
        }
        let mut sum = [0.0; 3];
        let mut count = 0.0_f64;
        for (y, x, &d) in ink.cells() {
            if d >= 0.9 {
                let [r, g, b, _] = closed[(y, x)];
                for (s, v) in sum.iter_mut().zip([r, g, b]) {
                    *s += f64::from(v) / 255.0;
                }
                count += 1.0;
            }
        }
        Some(Self {
            centre,
            start,
            end,
            half: (thickest as f64 / 2.0 + 1.0).max(1.5),
            ink,
            darkest: sum.map(|s| s / count.max(1.0)),
        })
    }

    const fn length(&self) -> f64 {
        (self.end - self.start) as f64
    }

    fn centre_at(&self, x: f64) -> f64 {
        let x = x.clamp(self.start as f64, self.end as f64);
        let i = (x.floor() as usize).min(self.end - 1);
        let f = x - i as f64;
        self.centre[i] * (1.0 - f) + self.centre[i + 1] * f
    }

    fn cavity(&self) -> [f64; 3] {
        let mixed: [f64; 3] = std::array::from_fn(|c| 0.55 * self.darkest[c] + 0.45 * CAVITY[c]);
        let light = mixed.iter().sum::<f64>() / 3.0;
        if light > 0.4 {
            mixed.map(|v| v * 0.4 / light)
        } else {
            mixed
        }
    }
}

#[derive(Clone, Copy)]
struct Opening {
    /// Share of the line's length the opening spans.
    width: f64,
    height: f64,
    lift: f64,
    round: bool,
}

impl Opening {
    /// How far the upper edge rises and the lower edge drops at `u`, 0 to 1
    /// from corner to corner, in pixels.
    fn edges(&self, u: f64, length: f64) -> (f64, f64) {
        let height = self.height * self.width * length;
        if self.round {
            let s = (1.0 - (2.0 * u - 1.0).powi(2)).max(0.0).sqrt();
            return (self.lift * height * s, (1.0 - self.lift) * height * s);
        }
        let s = (PI * u).sin().max(0.0);
        (
            self.lift * height * s.powf(0.8),
            (1.0 - self.lift) * height * s.powf(0.55),
        )
    }
}

fn over(top: [f64; 4], under: [f64; 4]) -> [f64; 4] {
    let alpha = top[3] + under[3] * (1.0 - top[3]);
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let mix = |c: usize| (top[c] * top[3] + under[c] * under[3] * (1.0 - top[3])) / alpha;
    [mix(0), mix(1), mix(2), alpha]
}

/// The colour inside a mouth and whether it is a tooth's.
fn interior(line: &Line, u: f64, v: f64, height: f64, round: bool) -> ([f64; 3], bool) {
    let side = (2.0 * u - 1.0).abs();
    if !round && v < 0.22 && side < 0.75 && height > 4.0 {
        return (TEETH.map(|c| c * (0.92 + 0.08 * v / 0.22)), true);
    }
    let tongue = (v - 0.62) / 0.38;
    if tongue > 0.0 && (side / 0.62).powi(2) + (1.0 - tongue).powi(2) < 1.0 {
        return (TONGUE, false);
    }
    (line.cavity(), false)
}

/// A picture of a mouth in which everything painted is the opening.
#[derive(Debug, Clone)]
pub struct Drawn {
    pub name: MouthName,
    pub image: Rgba8,
    /// Where its upper teeth are, the only ones it has.
    pub teeth: Mask,
}

fn paint(name: MouthName, closed: &Rgba8, line: &Line, opening: Opening) -> Drawn {
    let (h, w) = closed.shape();
    let length = line.length();
    let (_, deepest) = opening.edges(0.5, length);
    let (highest, _) = opening.edges(0.5, length);
    let pad = (highest + line.half).ceil() as usize + 2;
    let out_h = h + (deepest + line.half).ceil() as usize + 2 * pad;
    let middle = (line.start + line.end) as f64 / 2.0;
    let sample = |x: f64, y: f64| -> Option<[f64; 4]> {
        if y < 0.0 || y > (h - 1) as f64 || x < 0.0 || x > (w - 1) as f64 {
            return None;
        }
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        let mut pixel = [0.0; 4];
        let mut ink = 0.0;
        for (yy, xx, k) in [
            (y0, x0, (1.0 - fx) * (1.0 - fy)),
            (y0, x1, fx * (1.0 - fy)),
            (y1, x0, (1.0 - fx) * fy),
            (y1, x1, fx * fy),
        ] {
            let p = closed[(yy, xx)].map(f64::from);
            let a = p[3] / 255.0;
            for c in 0..3 {
                pixel[c] += k * a * p[c] / 255.0;
            }
            pixel[3] += k * a;
            ink += k * line.ink[(yy, xx)];
        }
        if pixel[3] <= 0.0 {
            return None;
        }
        for c in 0..3 {
            pixel[c] /= pixel[3];
        }
        // Only the line moves: the lips and skin around it stay behind.
        pixel[3] = ink * crate::ops::math::smoothstep((ink - 0.2) / 0.5);
        Some(pixel)
    };
    let painted = Grid::from_fn(out_h, w, |y, x| {
        let u = if opening.round {
            (x as f64 - middle) / (opening.width * length) + 0.5
        } else {
            (x as f64 - line.start as f64) / length
        };
        if !(0.0..=1.0).contains(&u) {
            return ([0; 4], false);
        }
        let from = line.start as f64 + u * length;
        let centre = line.centre_at(from);
        let (rise, drop) = opening.edges(u, length);
        let row = y as f64 - pad as f64;
        let (top, bottom) = (centre - rise, centre + drop);
        let mut pixel = [0.0; 4];
        let mut tooth = false;
        if (top..=bottom).contains(&row) {
            let v = (row - top) / (bottom - top).max(1e-6);
            let (colour, white) = interior(line, u, v, bottom - top, opening.round);
            let [r, g, b] = colour;
            pixel = [r, g, b, 1.0];
            tooth = white;
        }
        for moved in [row + rise, row - drop] {
            if (moved - centre).abs() <= line.half
                && let Some(stroke) = sample(from, moved)
            {
                tooth &= stroke[3] < 0.1;
                pixel = over(stroke, pixel);
            }
        }
        let pixel = pixel.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        (pixel, tooth)
    });
    Drawn {
        name,
        image: painted.map(|&(pixel, _)| pixel),
        teeth: painted.map(|&(_, tooth)| tooth),
    }
}

/// The open and rounded mouths drawn from `closed`, the drawing's closed
/// mouth, or `None` when it shows no line to part.
#[must_use]
pub fn pictures(closed: &Rgba8) -> Option<[Drawn; 2]> {
    let line = Line::measure(closed)?;
    let open = Opening {
        width: 1.0,
        height: OPEN_HEIGHT,
        lift: OPEN_LIFT,
        round: false,
    };
    let round = Opening {
        width: ROUND_WIDTH,
        height: ROUND_HEIGHT,
        lift: ROUND_LIFT,
        round: true,
    };
    Some([
        paint(MouthName::Open, closed, &line, open),
        paint(MouthName::Round, closed, &line, round),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slightly smiling dark line on transparency, with pink lips around it.
    fn closed() -> Rgba8 {
        Grid::from_fn(24, 80, |y, x| {
            let u = (x as f64 - 40.0) / 36.0;
            let line = 11.0 - 3.0 * (1.0 - u * u);
            let d = (y as f64 - line).abs();
            if u.abs() > 1.0 {
                [0; 4]
            } else if d < 1.6 {
                [70, 20, 25, 255]
            } else if d < 6.0 {
                [240, 170, 170, 200]
            } else {
                [0; 4]
            }
        })
    }

    fn painted_rows(image: &Rgba8, x: usize) -> (usize, usize) {
        let rows: Vec<usize> = (0..image.h()).filter(|&y| image[(y, x)][3] > 100).collect();
        (rows[0], *rows.last().unwrap())
    }

    #[test]
    fn the_line_parts_into_both_edges_of_an_opening_with_teeth_and_a_tongue() {
        let closed = closed();
        let drawn = pictures(&closed).unwrap();
        assert_eq!(
            drawn.each_ref().map(|mouth| mouth.name),
            [MouthName::Open, MouthName::Round]
        );
        assert!(drawn[0].teeth.any() && !drawn[1].teeth.any());
        let [open, round] = drawn.map(|mouth| mouth.image);
        let (top, bottom) = painted_rows(&open, 40);
        // About 0.62 of the 72-pixel line tall, most of it below the line.
        assert!((40..52).contains(&(bottom - top)), "{top}..{bottom}");
        // Both edges are the drawn line's colour; the lips' pink is left.
        for y in [top + 1, bottom - 1] {
            let [r, g, b, _] = open[(y, 40)];
            assert!(r < 140 && g < 90 && b < 90, "{y}: {:?}", open[(y, 40)]);
        }
        let column: Vec<[u8; 4]> = (top..=bottom).map(|y| open[(y, 40)]).collect();
        assert!(
            column.iter().any(|p| p[..3].iter().all(|&v| v > 220)),
            "teeth"
        );
        assert!(
            column
                .iter()
                .any(|&[r, g, b, _]| r > 200 && (110..160).contains(&g) && b < 160),
            "tongue"
        );
        // The corners stay nearly closed.
        let (middle_top, middle_bottom) = painted_rows(&open, 40);
        let (top, bottom) = painted_rows(&open, 5);
        assert!(
            4 * (bottom - top) < middle_bottom - middle_top,
            "{top}..{bottom}"
        );
        // The rounded mouth is narrower and nearly as tall as it is wide.
        let wide: Vec<usize> = (0..round.w())
            .filter(|&x| (0..round.h()).any(|y| round[(y, x)][3] > 100))
            .collect();
        let span = wide.last().unwrap() - wide[0];
        let (top, bottom) = painted_rows(&round, 40);
        assert!((38..50).contains(&span), "{span}");
        assert!((bottom - top) as f64 > 0.8 * span as f64, "{top}..{bottom}");
    }

    #[test]
    fn a_shadow_as_dark_as_the_lips_line_does_not_part_with_it() {
        let shaded = Grid::from_fn(24, 80, |y, x| {
            let shadow = (15..18).contains(&y) && (28..52).contains(&x);
            if shadow {
                [72, 22, 28, 255]
            } else {
                closed()[(y, x)]
            }
        });
        let [plain, shaded] = [closed(), shaded].map(|mouth| Line::measure(&mouth).unwrap());
        for x in 10..70 {
            let off = (plain.centre[x] - shaded.centre[x]).abs();
            assert!(off < 0.5, "{x}: {off}");
        }
        assert!((plain.half - shaded.half).abs() < 0.6);
    }

    #[test]
    fn a_blank_mouth_has_no_line_to_part() {
        assert!(pictures(&Rgba8::new(10, 30, [250, 240, 240, 255])).is_none());
        assert!(pictures(&Rgba8::new(10, 30, [0; 4])).is_none());
    }
}
