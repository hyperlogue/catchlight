//! The line between a character's closed lips, drawn again as sharp as the
//! pictures of the open mouth. A drawing has it only a pixel or two thick, so
//! next to them it is blurred. Measured across it, the blurred line gives a
//! stroke with as much ink of the same colours, which bends and tapers evenly
//! where the pixels of the drawing were too coarse for that.

use glam::{DVec2, DVec3, DVec4, dvec2};

use crate::grid::Grid;
use crate::ops::filter::{Edge, median_1d, smooth};
use crate::ops::math::{arange, argmax, gradient, median, quantile, smoothstep};

// All lengths are in pixels of the drawing.

/// How far apart the line is measured, and what is seen across it there, and
/// how far that goes past its ends and to either side.
const STEP: f64 = 0.2;
const FINE: f64 = 0.1;
const PAST: f64 = 2.5;
const ASIDE: f64 = 5.2;
/// Over what lengths the line bends, the paint beside it changes and its ink does.
const BEND: f64 = 3.0;
const PAINT: f64 = 5.0;
const INK: f64 = 2.0;
/// How far from its edges the pale rim round the line ends that enlarging or
/// sharpening a drawing leaves.
const RIMMED: f64 = 2.5;
/// How wide a hair seems by how blurred it is.
const HAIR: f64 = 2.5;

/// The lips' paint, times its alpha, and the face under it. They mix by their
/// values.
pub type Look = (DVec4, DVec3);

fn seen((lips, face): Look) -> DVec3 {
    lips.truncate() + face * (1.0 - lips.w)
}

fn light(colour: DVec3) -> f64 {
    colour.dot(DVec3::new(0.299, 0.587, 0.114))
}

fn smoothed(values: &[f64], weights: &[f64], wave: f64) -> Vec<f64> {
    let values: Vec<_> = values.iter().map(|&value| [value]).collect();
    let smooth = smooth(&values, weights, wave / STEP);
    smooth.into_iter().map(|[value]| value).collect()
}

fn evened(values: &[f64], wave: f64) -> Vec<f64> {
    smoothed(values, &vec![1.0; values.len()], wave)
}

fn evened_colours(colours: &[DVec3], wave: f64) -> Vec<DVec3> {
    let values: Vec<_> = colours.iter().map(DVec3::to_array).collect();
    let smooth = smooth(&values, &vec![1.0; values.len()], wave / STEP);
    smooth.into_iter().map(DVec3::from_array).collect()
}

/// What is seen across the line, in a row for each place along it.
struct Across {
    asides: Vec<f64>,
    look: Grid<Look>,
    slope: Vec<f64>,
    /// How far from the middle of its row the line is, how dark by where it is
    /// darkest, and how blurred its edges are.
    off: Vec<f64>,
    dark: Vec<f64>,
    soft: Vec<f64>,
}

impl Across {
    fn read(look: impl Fn(&Grid<DVec2>) -> Grid<Look>, xs: &[f64], ys: &[f64]) -> Self {
        /// How far off the line is looked for.
        const NEAR: f64 = 1.2;
        let asides = arange(-ASIDE, ASIDE + FINE / 2.0, FINE);
        let slope = gradient(ys, STEP);
        let look = look(&Grid::from_fn(xs.len(), asides.len(), |i, j| {
            dvec2(xs[i], ys[i]) + asides[j] * dvec2(-slope[i], 1.0).normalize()
        }));
        let line = |i: usize| {
            let row = asides.iter().zip(look.row(i));
            let near = row.filter(|(aside, _)| aside.abs() < NEAR);
            let near: Vec<_> = near
                .map(|(&aside, &look)| (aside, light(seen(look))))
                .collect();
            let lights = near.iter().map(|&(_, light)| light);
            let [palest, darkest] = [
                lights.clone().fold(f64::MIN, f64::max),
                lights.fold(f64::MAX, f64::min),
            ];
            let steps = near.windows(2).map(|pair| (pair[1].1 - pair[0].1).abs());
            let steepest = steps.fold(1e-6, f64::max);
            let (mut sum, mut weights) = (0.0, 0.0);
            for (aside, light) in near {
                let weight = (f64::midpoint(palest, darkest) - light).max(0.0);
                sum += weight * aside;
                weights += weight;
            }
            let dark = palest - darkest;
            (
                sum / weights.max(1e-6),
                dark,
                dark * FINE / (HAIR * steepest),
            )
        };
        let line: Vec<_> = (0..xs.len()).map(line).collect();
        let dark: Vec<f64> = line.iter().map(|line| line.1).collect();
        Self {
            asides,
            look,
            slope,
            off: line.iter().map(|line| line.0).collect(),
            dark: by_most(&dark),
            soft: line.iter().map(|line| line.2).collect(),
        }
    }

    /// What is seen so far above the middle of a row, or below it.
    fn beside(
        &self,
        i: usize,
        side: usize,
        [from, to]: [f64; 2],
    ) -> impl Iterator<Item = Look> + '_ {
        let away = [-1.0, 1.0][side];
        let row = self.asides.iter().zip(self.look.row(i));
        let within = row.filter(move |(aside, _)| (from..=to).contains(&(away * **aside)));
        within.map(|(_, &look)| look)
    }

    /// That on average over half a pixel.
    fn band(&self, i: usize, side: usize, from: f64) -> Look {
        let (mut lips, mut face, mut count) = (DVec4::ZERO, DVec3::ZERO, 0.0);
        for look in self.beside(i, side, [from, from + 0.5]) {
            lips += look.0;
            face += look.1;
            count += 1.0;
        }
        (lips / count, face / count)
    }
}

/// How long a smooth step is that is as soft as an edge with such a blur.
fn edge_length(blur: f64) -> f64 {
    20.0_f64.sqrt() * blur
}

/// The values where the line is at least so `strong`.
fn clear(values: &[f64], strong: &[f64], least: f64) -> Vec<f64> {
    let clear = values.iter().zip(strong);
    let clear = clear.filter(|(_, strong)| **strong > least);
    clear.map(|(&value, _)| value).collect()
}

fn by_most(values: &[f64]) -> Vec<f64> {
    let most = quantile(values, 0.95).max(1e-6);
    values.iter().map(|value| value / most).collect()
}

/// The paint on one side of the line.
struct Side {
    /// Right beside it, and beyond its rim.
    near: Vec<DVec4>,
    far: Vec<DVec4>,
    /// The first of them on the face.
    seen: Vec<DVec3>,
    /// How much paler than beyond it the rim is.
    paler: Vec<f64>,
}

impl Side {
    fn read(across: &Across, half: &[f64], blurred: f64, side: usize) -> Self {
        let read = |i: usize| {
            let (near, face) = across.band(i, side, half[i] + blurred);
            let (far, _) = across.band(i, side, half[i] + RIMMED);
            let beyond = light(seen((far, face)));
            let rimmed = light(seen((near, face))) > beyond;
            let rim = across.beside(i, side, [half[i], half[i] + RIMMED]);
            let palest = rim.map(|look| light(seen(look))).fold(beyond, f64::max);
            (if rimmed { far } else { near }, far, face, palest - beyond)
        };
        let read: Vec<_> = (0..half.len()).map(read).collect();
        // Without the glosses, which are shorter than half of this.
        let even = |paint: &dyn Fn(usize) -> DVec4| -> Vec<DVec4> {
            let channel = |c: usize| {
                let values: Vec<f64> = (0..read.len()).map(|i| paint(i)[c]).collect();
                let size = (PAINT / STEP) as usize | 1;
                evened(&median_1d(&values, size, Edge::Nearest), PAINT)
            };
            let [r, g, b, a] = [0, 1, 2, 3].map(channel);
            let paint = |i: usize| DVec4::new(r[i], g[i], b[i], a[i]);
            (0..read.len()).map(paint).collect()
        };
        let near = even(&|i| read[i].0);
        let on_face = near
            .iter()
            .zip(&read)
            .map(|(&near, read)| seen((near, read.2)));
        Self {
            seen: on_face.collect(),
            paler: read.iter().map(|read| read.3).collect(),
            far: even(&|i| read[i].1),
            near,
        }
    }
}

/// The ink of the line.
struct Ink {
    sides: [Side; 2],
    /// The paint where the line is darkest, and what is seen in its place.
    paper: Vec<DVec3>,
    drawn: Vec<DVec3>,
    /// How much darker that is, also by its most, and how wide the line would
    /// be if all of it were.
    dark: Vec<f64>,
    strong: Vec<f64>,
    seems: Vec<f64>,
    /// That without its jitter, and half of it.
    wide: Vec<f64>,
    half: Vec<f64>,
}

impl Ink {
    /// Of a line that reaches about `half` as far from its middle, and its blur
    /// so much further.
    fn read(across: &Across, half: &[f64], blurred: f64) -> Self {
        let sides = [0, 1].map(|side| Side::read(across, half, blurred, side));
        let (mut paper, mut drawn) = (Vec::new(), Vec::new());
        let (mut dark, mut seems) = (Vec::new(), Vec::new());
        for (i, half) in half.iter().enumerate() {
            let paint = |aside: f64| sides[usize::from(aside >= 0.0)].seen[i];
            let row = across.asides.iter().zip(across.look.row(i));
            let lack = row.map(|(&aside, &look)| {
                let within = aside.abs() < half + blurred;
                f64::from(within) * (light(paint(aside)) - light(seen(look)))
            });
            let lack: Vec<f64> = lack.collect();
            let at = argmax(&lack);
            let most = lack[at].max(1e-4);
            paper.push(paint(across.asides[at]));
            drawn.push(seen(across.look[(i, at)]));
            dark.push(most);
            seems.push((lack.iter().sum::<f64>() * FINE / most).clamp(0.0, ASIDE));
        }
        let strong = by_most(&dark);
        let weights: Vec<f64> = strong.iter().map(|strong| strong * strong).collect();
        let wide = smoothed(&seems, &weights, BEND);
        let half = wide.iter().map(|wide| (wide / 2.0).clamp(0.4, 1.8));
        Self {
            half: half.collect(),
            sides,
            paper,
            drawn,
            dark,
            strong,
            seems,
            wide,
        }
    }

    /// How much paler than the paint what is taken for the line's rim can be, by how
    /// much darker the line is. A gloss is more than that.
    fn rim(&self) -> f64 {
        let on_side = |side: &Side| {
            let paler = side.paler.iter().zip(&self.dark);
            let paler: Vec<f64> = paler.map(|(paler, dark)| paler / dark).collect();
            median(&clear(&paler, &self.strong, 0.5))
        };
        let [above, below] = self.sides.each_ref().map(on_side);
        (1.5 * above.max(below)).clamp(0.15, 0.4)
    }

    /// How wide the line seems where it is clear to see.
    fn widths(&self) -> Vec<f64> {
        clear(&self.seems, &self.strong, 0.5)
    }

    /// How blurred the line is. Where it is thinnest that is all of its width,
    /// unless its edges are far too sharp for that.
    fn blur(&self, across: &Across) -> f64 {
        let hair = (quantile(&self.widths(), 0.15) / HAIR).min(0.6);
        let edges = median(&clear(&across.soft, &across.dark, 0.5));
        if edges < 0.4 * hair { edges } else { hair }
    }

    /// The stroke that seems like this once it is blurred: its width and colour.
    fn stroke(&self, blur: f64) -> Vec<(f64, DVec3)> {
        /// How much darker than it seems a stroke is at most by itself, and how
        /// thin where it is as dark as the rest of the line.
        const DARKER: f64 = 1.8;
        const THIN: f64 = 0.4;
        let lack = self.paper.iter().zip(&self.drawn);
        let lack: Vec<DVec3> = lack.map(|(&paper, &drawn)| paper - drawn).collect();
        let [paper, lack] = [&self.paper, &lack].map(|colours| evened_colours(colours, INK));
        let black = |i: usize| {
            let darker = paper[i] / lack[i].max(DVec3::splat(1e-3));
            darker.min_element().max(1.0)
        };
        let by_width = |wide: f64| {
            let whole = 1.0 - (HAIR * blur / wide.max(1e-3)).powi(3);
            whole.max(1e-3).cbrt().recip().min(DARKER)
        };
        let own = |i: usize| by_width(self.wide[i]).min(black(i));
        let full: Vec<DVec3> = (0..lack.len()).map(|i| own(i) * lack[i]).collect();
        let most = DVec3::from_array([0, 1, 2].map(|c| {
            let full: Vec<f64> = full.iter().map(|full| full[c]).collect();
            median(&clear(&full, &self.strong, 0.85))
        }));
        // Ink of another hue is no thin stretch of the same line, nor is what turns
        // into it.
        let other = |i: usize| {
            let turn = full[i].normalize_or_zero().dot(most.normalize_or_zero());
            smoothstep((turn.clamp(-1.0, 1.0).acos().to_degrees() - 5.0) / 7.0)
        };
        let other: Vec<f64> = (0..lack.len()).map(other).collect();
        let clearly = |i: usize| other[i] * smoothstep((self.strong[i] - 0.1) / 0.15);
        let clearly: Vec<f64> = (0..lack.len()).map(clearly).collect();
        let near = (INK / STEP) as usize;
        let turning = |i: usize| {
            let near = &clearly[i.saturating_sub(near)..(i + near + 1).min(clearly.len())];
            near.iter().copied().fold(0.0, f64::max)
        };
        let turning = evened(&(0..lack.len()).map(turning).collect::<Vec<_>>(), INK / 2.0);
        // How wide that is where it is thin says too little of the blur in it.
        let even = evened(&self.wide, 2.0 * PAINT);
        let stroke = |i: usize| {
            let share = full[i].dot(most) / most.length_squared();
            let same = own(i) / share.clamp(0.05, 1.0);
            let same = same.min(self.wide[i] / THIN).max(own(i));
            let other = other[i].max(turning[i]);
            let apart = own(i) + (by_width(even[i]) - own(i)) * turning[i];
            let darker = (same + (apart - same) * other).min(black(i));
            let colour = paper[i] - darker * lack[i];
            (self.wide[i] / darker, colour.clamp(DVec3::ZERO, DVec3::ONE))
        };
        (0..lack.len()).map(stroke).collect()
    }
}

/// The line at one place along it.
#[derive(Debug, Clone, Copy)]
struct Knot {
    y: f64,
    slope: f64,
    /// How far from its middle it seems to reach.
    half: f64,
    /// The stroke that it is drawn again as.
    width: f64,
    colour: DVec3,
    /// The paint above and below: right beside it, and beyond its rim.
    paint: [[DVec4; 2]; 2],
    /// How much paler than that its rim can be.
    rim: f64,
    /// Whether there is a line at all, from 0 to 1.
    sure: f64,
}

impl Knot {
    fn mix(&self, next: &Self, t: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        let paint = |side: usize, far: usize| self.paint[side][far].lerp(next.paint[side][far], t);
        Self {
            y: mix(self.y, next.y),
            slope: mix(self.slope, next.slope),
            half: mix(self.half, next.half),
            width: mix(self.width, next.width),
            colour: self.colour.lerp(next.colour, t),
            paint: [0, 1].map(|side| [0, 1].map(|far| paint(side, far))),
            rim: mix(self.rim, next.rim),
            sure: mix(self.sure, next.sure),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LipLine {
    knots: Vec<Knot>,
    start: f64,
    ends: [f64; 2],
    /// How blurred it is drawn, and how far from its edges that can be seen.
    pub blur: f64,
    blurred: f64,
}

impl LipLine {
    /// Measures the line that `look` shows along `course`, from one x to another.
    /// `None` when they are too close together for that, when nothing is to be
    /// seen there, and when it zigzags or is so thick that a drawing has it sharp
    /// enough.
    pub fn measure(
        look: impl Fn(&Grid<DVec2>) -> Grid<Look>,
        course: impl Fn(f64) -> f64,
        [from, to]: [f64; 2],
    ) -> Option<Self> {
        if to - from < 2.0 * PAST {
            return None;
        }
        let xs = arange(from - PAST, to + PAST, STEP);
        let count = xs.len();
        let known = |x: &f64| f64::from((from..=to).contains(x));
        let known: Vec<f64> = xs.iter().map(known).collect();
        let course: Vec<f64> = xs.iter().map(|&x| course(x)).collect();
        let mut ys = smoothed(&course, &known, PAINT);
        for _ in 0..3 {
            let found = Across::read(&look, &xs, &ys);
            let at = |i: usize| ys[i] + found.off[i] * found.slope[i].hypot(1.0);
            let at: Vec<f64> = (0..count).map(at).collect();
            let weights: Vec<f64> = found.dark.iter().map(|dark| dark.powi(3)).collect();
            ys = smoothed(&at, &weights, BEND);
        }
        let across = Across::read(&look, &xs, &ys);
        let off: Vec<f64> = across.off.iter().map(|off| off.abs()).collect();
        let off = quantile(&clear(&off, &across.dark, 0.3), 0.9);
        if off.is_nan() || off > 0.2 {
            return None;
        }

        let ink = Ink::read(&across, &vec![0.6; count], 0.7);
        let blurred = (1.9 * ink.blur(&across)).clamp(0.7, 1.2);
        let ink = Ink::read(&across, &ink.half, blurred);
        if median(&ink.widths()) > 2.2 {
            return None;
        }
        let blur = ink.blur(&across);

        let sure = (0..count).map(|i| {
            let strong = smoothstep((ink.strong[i] - 0.06) / 0.12);
            strong * (1.0 - smoothstep((across.off[i].abs() - 0.35) / 0.35))
        });
        let sure: Vec<f64> = sure.collect();
        let sure = evened(&median_1d(&sure, 5, Edge::Nearest), 1.5);
        let dark = evened(&ink.dark, INK);
        let (stroke, rim) = (ink.stroke(blur), ink.rim());
        let knot = |i: usize| Knot {
            y: ys[i],
            slope: across.slope[i],
            half: ink.half[i],
            width: stroke[i].0,
            colour: stroke[i].1,
            paint: ink.sides.each_ref().map(|side| [side.near[i], side.far[i]]),
            rim: (rim * dark[i]).max(2.0 / 255.0),
            sure: sure[i].clamp(0.0, 1.0),
        };
        let knots: Vec<Knot> = (0..count).map(knot).collect();

        // It ends where it has half of the ink that it has just inside.
        let inner = (PAST / STEP) as usize + 3;
        let inner = inner..inner + (0.05 * (to - from) / STEP) as usize + 3;
        let end = |dark: &[f64]| {
            let least = 0.5 * median(&dark[inner.clone()]);
            dark.iter().position(|&dark| dark >= least).unwrap_or(0)
        };
        let first = end(&dark);
        let last = count - 1 - end(&dark.iter().rev().copied().collect::<Vec<_>>());
        let round = |i: usize| 0.35 * knots[i].width / knots[i].slope.hypot(1.0);
        Some(Self {
            ends: [xs[first] + round(first), xs[last] - round(last)],
            start: xs[0],
            knots,
            blur,
            blurred,
        })
    }

    fn at(&self, x: f64) -> Knot {
        let last = self.knots.len() - 1;
        let at = ((x - self.start) / STEP).clamp(0.0, last as f64);
        let first = (at as usize).min(last - 1);
        self.knots[first].mix(&self.knots[first + 1], at - first as f64)
    }

    /// How far below `p`, which is on it, the line reaches when it is as sharp as
    /// `blur`.
    pub fn below(&self, p: DVec2, blur: f64) -> f64 {
        let line = self.at(p.x.clamp(self.ends[0], self.ends[1]));
        let reach = line.width / 2.0 + edge_length(blur) / 2.0;
        let below = line.y + reach * line.slope.hypot(1.0) - p.y;
        below.max(0.0) * smoothstep(line.sure / 0.2)
    }

    /// The lips' paint at `p`, where they have the given look, with the line as
    /// sharp as `blur`.
    pub fn redrawn(&self, p: DVec2, (lips, face): Look, blur: f64) -> DVec4 {
        let mut x = p.x;
        for _ in 0..2 {
            let line = self.at(x);
            x += (p.x - x + (p.y - line.y) * line.slope) / (1.0 + line.slope * line.slope);
        }
        let x = x.clamp(self.ends[0], self.ends[1]);
        let line = self.at(x);
        let off = p - dvec2(x, line.y);
        let away = off.length();
        let beyond = away - line.half;
        if beyond > RIMMED + 0.6 {
            return lips;
        }
        let [near, far] = {
            let below = (off.y / 0.3 + 0.5).clamp(0.0, 1.0);
            [0, 1].map(|far| line.paint[0][far].lerp(line.paint[1][far], below))
        };
        let further = smoothstep((beyond - self.blurred + 0.3) / 0.5);
        let paint = near.lerp(far, further);
        let paler = light(seen((lips, face))) - light(seen((paint, face)));
        let rimmed = f64::from(paler > 0.0) * (1.0 - smoothstep((beyond - RIMMED + 0.6) / 1.2));
        let gloss = smoothstep(paler / line.rim - 1.0);
        let clean = lips.lerp(paint, (1.0 - further).max(rimmed) * (1.0 - gloss));
        let edge = |inside: f64| smoothstep(0.5 + inside / edge_length(blur));
        let ink = edge(line.width / 2.0 - away) - edge(-line.width / 2.0 - away);
        let drawn = clean.lerp(line.colour.extend(1.0), ink.clamp(0.0, 1.0));
        lips.lerp(drawn, line.sure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::resample::{bilinear, gaussian};

    type Picture = Grid<[f32; 4]>;

    const SKIN: DVec3 = DVec3::new(0.99, 0.89, 0.81);
    const LIP: DVec3 = DVec3::new(0.98, 0.78, 0.72);
    const GLOSS: DVec3 = DVec3::new(1.0, 0.97, 0.95);
    const DARK: DVec3 = DVec3::new(0.25, 0.1, 0.06);
    const PINK: DVec3 = DVec3::new(0.84, 0.57, 0.51);
    const GLOSSY: DVec2 = dvec2(30.0, 13.0);
    /// How many texels of the test's pictures there are to a pixel.
    const TEXELS: f64 = 10.0;

    /// Closed lips whose line tapers from its ends at 10 and 50 to `thin` or a
    /// gap in the middle.
    struct Lips {
        course: fn(f64) -> f64,
        thin: f64,
        gap: f64,
        /// How long the stretch in the middle is whose ink is pink.
        pink: Option<f64>,
        /// How much paler than the paint the rim round the line is, by how much
        /// darker that is.
        rim: f64,
    }

    fn bent(x: f64) -> f64 {
        10.0 - 0.006 * (x - 30.0).powi(2)
    }

    fn place(y: usize, x: usize) -> DVec2 {
        dvec2(x as f64 + 0.5, y as f64 + 0.5) / TEXELS
    }

    fn paint(pixel: [f32; 4]) -> DVec4 {
        DVec4::from_array(pixel.map(f64::from))
    }

    impl Lips {
        const BENT: Self = Self {
            course: bent,
            thin: 0.4,
            gap: 0.0,
            pink: None,
            rim: 0.0,
        };

        fn picture(&self, blur: f64) -> Picture {
            let crisp = Grid::from_fn(180, 600, |y, x| {
                let p = place(y, x);
                let middle = (p.x - 30.0).abs();
                let off = p.y - (self.course)(p.x);
                let lined = middle < 20.0 && 2.0 * middle > self.gap;
                let colour = if lined && off.abs() < self.thin / 2.0 + 0.03 * middle {
                    let pink = |long: f64| smoothstep((long / 2.0 - middle) / 9.0 + 0.5);
                    DARK.lerp(PINK, self.pink.map_or(0.0, pink))
                } else if p.distance(GLOSSY) < 1.0 {
                    GLOSS
                } else if off > 0.0 && off < 5.0 - 0.02 * middle * middle {
                    LIP
                } else {
                    SKIN
                };
                colour.extend(1.0).as_vec4().to_array()
            });
            let soft = gaussian(&crisp, blur * TEXELS);
            let softer = gaussian(&soft, TEXELS);
            soft.zip(&softer, |&soft, &softer| {
                let paler = |c: usize| (soft[c] - softer[c]).max(0.0);
                [0, 1, 2, 3].map(|c| soft[c] + self.rim as f32 * paler(c))
            })
        }

        fn line(&self, drawn: &Picture) -> Option<LipLine> {
            let look = |points: &Grid<DVec2>| {
                points.map(|p| {
                    let at = *p * TEXELS - 0.5;
                    (paint(bilinear(drawn, at.x, at.y)), SKIN)
                })
            };
            LipLine::measure(look, self.course, [10.0, 50.0])
        }

        /// The picture blurred by half a pixel, and with its line drawn again.
        fn redrawn(&self) -> [Picture; 2] {
            let drawn = self.picture(0.5);
            let line = self.line(&drawn).unwrap();
            let again = Grid::from_fn(drawn.h(), drawn.w(), |y, x| {
                let look = (paint(drawn[(y, x)]), SKIN);
                line.redrawn(place(y, x), look, 0.2).as_vec4().to_array()
            });
            [drawn, again]
        }
    }

    /// How much lighter or darker one picture is than another on average, where
    /// `within`.
    fn apart(a: &Picture, b: &Picture, within: impl Fn(DVec2) -> bool) -> f64 {
        let cells = a.cells().filter(|&(y, x, _)| within(place(y, x)));
        let apart = cells.map(|(y, x, &pixel)| light((paint(pixel) - paint(b[(y, x)])).truncate()));
        let apart: Vec<f64> = apart.map(f64::abs).collect();
        apart.iter().sum::<f64>() / apart.len() as f64
    }

    #[test]
    fn a_blurred_line_is_drawn_again_as_it_was() {
        let crisp = Lips::BENT.picture(0.2);
        let [drawn, again] = Lips::BENT.redrawn();
        let near = |p: DVec2| (10.0..50.0).contains(&p.x) && (p.y - bent(p.x)).abs() < 1.5;
        let [was, is] = [&drawn, &again].map(|picture| apart(picture, &crisp, near));
        assert!(is < was / 4.0, "{was} {is}");
        let line = Lips::BENT.line(&drawn).unwrap();
        assert!((line.blur - 0.5).abs() < 0.1, "{}", line.blur);
        // It is 1.3 wide here.
        let below = line.below(dvec2(15.0, bent(15.0)), 0.2);
        let reach = 0.65 + edge_length(0.2) / 2.0;
        assert!((below - reach).abs() < 0.1, "{below} {reach}");
    }

    #[test]
    fn a_wide_line_with_sharp_edges_is_not_taken_for_a_blurred_hair() {
        for thin in [0.8, 1.2] {
            let lips = Lips { thin, ..Lips::BENT };
            let blur = lips.line(&lips.picture(0.12)).unwrap().blur;
            assert!(blur < 0.2, "{thin} {blur}");
        }
    }

    #[test]
    fn only_the_blur_and_the_pale_rim_of_the_line_go() {
        let away = |p: DVec2| (p.y - bent(p.x)).abs();
        let glossy = |p: DVec2| p.distance(GLOSSY) < 1.0;
        let above = |p: DVec2| (12.0..48.0).contains(&p.x) && p.y < bent(p.x);
        let beside = |p: DVec2| above(p) && (1.6..2.4).contains(&away(p));
        let clean = Lips::BENT.picture(0.2);
        for rim in [0.25, 0.8] {
            let [drawn, again] = Lips { rim, ..Lips::BENT }.redrawn();
            assert_eq!(apart(&again, &drawn, |p| away(p) > 4.5), 0.0);
            assert!(apart(&again, &drawn, glossy) < 0.02 + 0.03 * rim);
            let [was, is] = [&drawn, &again].map(|picture| apart(picture, &clean, beside));
            assert!(was > 0.04 * rim && is < was / 5.0, "{rim} {was} {is}");
        }
    }

    #[test]
    fn a_gap_in_the_line_stays() {
        let parted = Lips {
            gap: 8.0,
            ..Lips::BENT
        };
        let [drawn, again] = parted.redrawn();
        let gap = |p: DVec2| (p.x - 30.0).abs() < 2.5 && (p.y - bent(p.x)).abs() < 2.0;
        assert!(apart(&again, &drawn, gap) < 0.01);
    }

    #[test]
    fn a_line_is_not_pinched_where_its_ink_turns_pink() {
        let lips = Lips {
            thin: 0.8,
            pink: Some(20.0),
            ..Lips::BENT
        };
        let line = lips.line(&lips.picture(0.5)).unwrap();
        let mut widest: f64 = 0.0;
        for x in (14..=30).rev() {
            let width = line.at(f64::from(x)).width;
            assert!(width > 0.98 * widest, "{x} {width} {widest}");
            widest = widest.max(width);
        }
    }

    #[test]
    fn zigzags_and_thick_lines_are_left_as_they_are() {
        let zigzag = Lips {
            course: |x| 7.0 + 2.0 * ((x - 30.0).abs() % 6.0 - 3.0).abs(),
            ..Lips::BENT
        };
        let [thick, thicker] = [2.4, 6.0].map(|thin| Lips { thin, ..Lips::BENT });
        for lips in [zigzag, thick, thicker] {
            assert!(lips.line(&lips.picture(0.5)).is_none());
        }
        let blank = Grid::new(180, 600, SKIN.extend(1.0).as_vec4().to_array());
        assert!(Lips::BENT.line(&blank).is_none());
    }
}
