//! Carries the neck on up behind the head, so that it is there when the jaw
//! moves away. A drawing does not show that part. Its layer often ends at the
//! jaw, or holds pieces of the ears and the hair there.

use std::ops::Range;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::{HEADBACK, Layer, Stack, onto, premultiplied};
use crate::grid::{Grid, Rgba8};
use crate::layers::{MAX_SIDE, Place};
use crate::ops::filter::{self, Edge};
use crate::ops::label::runs;
use crate::ops::math::{linspace, median, median_f32, median_rgb, smoothstep, smoothstep_f32};
use crate::ops::{morph, par, sample};

/// The smallest face whose neck tells how it goes on, in texels.
const SMALLEST: f64 = 50.0;

// Lengths are in face heights, and rows count from the chin down. A length with
// a count is in whole texels, and at least that many.

/// How far above the chin the neck goes at least, and the room beside the given
/// paint.
const ABOVE: f64 = 0.62;
const BESIDE: f64 = 0.12;

/// The rows in which the throat is looked for, how wide it is at least and how
/// far beside it the chin can lie.
const THROAT: [f64; 2] = [-0.05, 0.04];
const NARROW: f64 = 0.12;
const ASIDE: f64 = 0.06;

/// The highest row in which the jaw can leave the neck in view, and the lowest
/// ones in which an outline goes behind it or behind hair.
const HIGHEST: f64 = -0.45;
const LOWEST: [f64; 2] = [0.06, 0.02];
/// How far inside its outline the skin has to show for the outline to, and the
/// narrowest stretch of it that does.
const INSIDE: (f64, usize) = (0.012, 3);
const SLIVER: f64 = 0.025;
/// How wide a line of ink is, and how bright at most against the skin.
const INK: (f64, usize) = (0.008, 2);
const DARK: f32 = 0.72;
/// The shortest and the longest stretch that tells how an outline runs, and the
/// two for one that hair hides.
const STRETCH: [(f64, usize); 2] = [(0.012, 5), (0.07, 5)];
const COVERED: [(f64, usize); 2] = [(0.04, 5), (0.12, 5)];
/// The most that such a stretch leans, in columns a row.
const STEEP: f64 = 0.7;

/// The most that the two sides of a neck close in on the way down, on average.
/// What does more is the edge of an ear on its sheet.
const CLOSES: f64 = 0.3;

/// How many rows of an outline are faint where it ends at the jaw.
const END: (f64, usize) = (0.015, 3);
/// How far inwards the paint of an outline reaches.
const STROKE: (f64, usize) = (0.02, 4);
/// How far outwards it does, and the steps in which it is read, in texels.
const OUTSIDE: f64 = 1.5;
const STEP: f64 = 0.25;
/// How many rows of skin give a tone.
const UNDER: (f64, usize) = (0.03, 3);
/// How many tones there are across the throat, and over what share of it each is
/// smoothed.
const TONES: usize = 65;
const BLUR: f64 = 0.05;

/// The most that a grown outline leans, in columns a row, and how long a stretch
/// tells its lean for sure.
const LEAN: f64 = 0.45;
const SURE: f64 = 0.03;
/// How far up a grown outline keeps its own lean, over how much more it eases to
/// the one that both share, and how far up they begin to close.
const OWN: f64 = 0.08;
const EASE: f64 = 0.25;
const CLOSE: f64 = 0.12;

/// How far around where an outline goes behind the head gaps are filled and
/// specks go.
const CORNER: f64 = 0.06;
/// How far apart paint is, of 1, that may be of something else, and that surely
/// is.
const OTHER: [f64; 2] = [0.08, 0.2];

/// `stack` with its neck carried on up behind the head. A neck without a throat
/// at the chin, or with a side that shows no outline, stays as it is.
pub fn with_neck_under_face(mut stack: Stack, a: &Anchors) -> Stack {
    if let Some(at) = stack.position("neck")
        && let Some(neck) = carried_up(&stack, &stack.layers[at], a)
    {
        stack.layers[at] = neck;
    }
    stack
}

fn carried_up(stack: &Stack, neck: &Layer, a: &Anchors) -> Option<Layer> {
    let sheet = Sheet::of(stack, neck, a)?;
    let middle = sheet.throat()?;
    let width = sheet.paint.w() as f64;
    // The right side is read in a mirror, and its columns count from there.
    let sides = [
        Side::of(&sheet, middle)?,
        Side::of(&sheet.mirrored(), width - middle)?,
    ];
    if sides.iter().map(|side| side.line.lean).sum::<f64>() > 2.0 * CLOSES {
        return None;
    }
    let lines = Lines::of(&sides, &sheet);
    let [left, right] = sides.each_ref().map(|side| side.stroke.as_ref());
    let fresh = Fresh {
        // A side that hair hides takes the stroke of the other.
        strokes: [left.or(right)?.clone(), right.or(left)?.clone()],
        tones: sheet.tones(&lines)?,
        depth: sheet.texels(STROKE) as f64,
    };
    let image = sheet.repainted(&sides, &lines, &fresh);
    let texels = image.bounds_where(|paint| paint[3] > 0)?;
    let grown = neck.showing(sheet.place, image);
    Some(grown.showing(grown.place_of(texels), grown.image.crop(texels)))
}

/// The paint of a neck with room to grow, and what hides it at rest.
struct Sheet {
    place: Place,
    /// Premultiplied.
    paint: Grid<[f32; 4]>,
    /// How much of each texel is painted, and how much of that is in view.
    alpha: Grid<f32>,
    view: Grid<f32>,
    /// How much of it the layers over the neck hide, and how much the head does.
    cover: Grid<f32>,
    head: Grid<f32>,
    chin: DVec2,
    /// A face height in texels.
    face: f64,
}

impl Sheet {
    fn of(stack: &Stack, neck: &Layer, a: &Anchors) -> Option<Self> {
        let scale = neck.texels_per_unit();
        let face = a.face.h() * scale.y;
        let chin = neck.to_texel(a.roll.to_canvas(dvec2(a.cx, a.chin_y)));
        let room = dvec2(BESIDE * face, ABOVE * face - chin.y);
        let room = room.ceil().max(DVec2::ZERO);
        let size = neck.size() + room * dvec2(2.0, 1.0);
        let over = stack.layers.iter();
        let over = over.filter(|layer| layer.rank > neck.rank && layer.plain());
        let (head, rest): (Vec<_>, Vec<_>) = over.partition(|layer| {
            let tag = layer.tag.as_str();
            matches!(tag, "face" | "head" | HEADBACK) || tag.starts_with("ears")
        });
        if head.is_empty() || !(face >= SMALLEST && size.max_element() <= MAX_SIDE as f64) {
            return None;
        }
        let (above, beside) = (room.y as usize, room.x as usize);
        let paint = premultiplied(&neck.image).pad(above, 0, beside, beside, [0.0; 4]);
        let (corner, extent) = (neck.to_canvas(-room), size / scale);
        let place = [corner.x, corner.y, extent.x, extent.y];
        let [head, rest] = [head, rest].map(|layers| hidden(&layers, place, paint.shape()));
        let cover = head.zip(&rest, |a, b| a.max(*b));
        let alpha = paint.map(|paint| paint[3]);
        Some(Self {
            place,
            paint,
            view: alpha.zip(&cover, |alpha, cover| alpha * (1.0 - cover)),
            alpha,
            cover,
            head,
            chin: chin + room,
            face,
        })
    }

    fn mirrored(&self) -> Self {
        fn flip<T: Copy>(grid: &Grid<T>) -> Grid<T> {
            grid.like(|(y, x)| grid[(y, grid.w() - 1 - x)])
        }
        Self {
            paint: flip(&self.paint),
            alpha: flip(&self.alpha),
            view: flip(&self.view),
            cover: flip(&self.cover),
            head: flip(&self.head),
            ..*self
        }
    }

    fn texels(&self, (length, least): (f64, usize)) -> usize {
        ((length * self.face).round() as usize).max(least)
    }

    /// The row so far below the chin.
    fn row(&self, below: f64) -> usize {
        ((self.chin.y + below * self.face) as usize).min(self.paint.h())
    }

    /// The middle of the narrowest stretch of paint at the chin.
    fn throat(&self) -> Option<f64> {
        let [narrow, aside] = [NARROW, ASIDE].map(|length| length * self.face);
        let fits = |run: &Range<usize>| {
            let reach = run.start as f64 - aside..=run.end as f64 + aside;
            run.len() as f64 > narrow && reach.contains(&self.chin.x)
        };
        let widest = |y| {
            let runs = stretches(self.alpha.row(y)).into_iter();
            runs.filter(fits).max_by_key(ExactSizeIterator::len)
        };
        let [from, to] = THROAT.map(|below| self.row(below));
        let throat = (from..to)
            .filter_map(widest)
            .min_by_key(ExactSizeIterator::len)?;
        Some((throat.start + throat.end) as f64 / 2.0)
    }

    /// Where the neck ends to the left of its `middle` in row `y`.
    fn border(&self, y: usize, middle: f64) -> Option<Border> {
        let around = |run: &Range<usize>| run.start as f64 <= middle && middle < run.end as f64;
        let run = stretches(self.alpha.row(y)).into_iter().find(around)?;
        let ink = self.ink(y, &run);
        let edge = || crossing(run.start, 0.5, |x| self.alpha[(y, x)]);
        let x = ink.unwrap_or_else(edge);
        let mut inside = (run.start + self.texels(INSIDE)..).take(3);
        Some(Border {
            x,
            shown: ink.is_some() || inside.any(|x| self.cover[(y, x)] < 0.3),
            inked: ink.is_some(),
            bare: self.head[(y, x as usize + 3)] < 0.3,
        })
    }

    /// The outer side of the line of ink that ends what shows of the stretch
    /// `run` of row `y` on the left, where its paint goes on past that.
    fn ink(&self, y: usize, run: &Range<usize>) -> Option<f64> {
        let (width, least) = (self.texels(INK), SLIVER * self.face);
        let mut shown = stretches(self.view.row(y)).into_iter();
        let shown = shown.find(|shown| shown.len() as f64 > least && run.contains(&shown.start))?;
        let end = shown.start;
        if end - run.start <= width || self.head[(y, end - 2)] >= 0.5 {
            return None;
        }
        let light = |x: usize| {
            let [r, g, b, a] = self.paint[(y, x)];
            (r + g + b) / a.max(1e-3)
        };
        let near = run.start.max(end - 2 * width)..run.end.min(end + 2 * width + 1);
        let dark = near.min_by(|&a, &b| light(a).total_cmp(&light(b)))?;
        let skin = dark + 2 * width..run.end.min(dark + 5 * width + 1);
        let skin = median_f32(&skin.map(light).collect::<Vec<_>>());
        let half = f32::midpoint(light(dark), skin);
        let outer = (0..width).map(|by| dark - by);
        let outer = outer.take_while(|&x| light(x) <= half).last()?;
        (light(dark) < DARK * skin).then(|| crossing(outer, half, light))
    }

    /// The tones of the skin across the throat, from its left outline to its
    /// right one, as they show along the jaw. Where too little does, they are
    /// those of the given paint.
    fn tones(&self, lines: &Lines) -> Option<Grid<[f64; 4]>> {
        let read = |hidden| -> Vec<_> {
            let columns = 0..self.paint.w();
            let tones = columns.filter_map(|x| self.tone(lines, x, hidden));
            tones.collect()
        };
        let mut read = [false, true].into_iter().map(read);
        let tones = read.find(|tones| tones.len() >= 5)?;
        Some(smoothed(&tones, &linspace(0.0, 1.0, TONES), BLUR))
    }

    /// The tone of the skin in column `x` just under the jaw, or where the paint
    /// starts if it may be `hidden`, and how far across the throat that is.
    fn tone(&self, lines: &Lines, x: usize, hidden: bool) -> Option<(f64, [f32; 4])> {
        let share = if hidden { &self.alpha } else { &self.view };
        let fits = |y: &usize| share[(*y, x)] > 0.95;
        let top = (self.row(HIGHEST)..self.row(LOWEST[0])).find(fits)? + 2;
        let rows = top..self.paint.h().min(top + self.texels(UNDER));
        let skin: Vec<_> = rows.filter(fits).map(|y| self.paint[(y, x)]).collect();
        let jaw = |y| self.head[(y, x)] >= 0.5;
        if skin.len() < 3 || !(hidden || (top.saturating_sub(6)..top).any(jaw)) {
            return None;
        }
        let [left, right] = lines.inward((top, x));
        let clear = left.min(right) > 2.0 * self.texels(STROKE) as f64;
        clear.then(|| (left / (left + right), median_rgb(&skin)))
    }

    fn repainted(&self, sides: &[Side; 2], lines: &Lines, fresh: &Fresh) -> Rgba8 {
        let deep = sample::distance(&self.cover.map(|&cover| cover > 0.95));
        // Right under the jaw the paint can hold what is left of its line. The
        // skin in view next to that goes on there instead.
        let seen = self
            .alpha
            .zip(&self.cover, |&alpha, &cover| alpha > 0.98 && cover < 0.02);
        let (far, nearest) = sample::nearest(&morph::erode(&seen, &morph::square(3), 1).not());
        let own = |at: (usize, usize)| {
            let own = self.paint[at];
            let share = smoothstep_f32((self.head[at] - 0.05) / 0.4);
            let near = far[at] < 2.0 * fresh.depth && nearest[at].0 >= at.0;
            let [left, right] = lines.inward(nearest[at]);
            if share <= 0.0 || !near || left.min(right) < fresh.depth {
                return own;
            }
            let next = self.paint[nearest[at]];
            std::array::from_fn(|c| own[c] + (next[c] - own[c]) * share)
        };
        self.paint.par_like(|at| {
            let inward = lines.inward(at);
            let (old, new) = (own(at).map(f64::from), fresh.at(inward));
            // Paint of something else goes at once.
            let off = (0..4).map(|c| (old[c] - new[c]).abs());
            let off = (off.fold(0.0, f64::max) - OTHER[0]) / (OTHER[1] - OTHER[0]);
            let fade = smoothstep(deep[at] / fresh.depth).max(smoothstep(off));
            let nearer = usize::from(inward[1] < inward[0]);
            let side = &sides[nearer];
            let mut share = self.share(at, side, inward[nearer], fresh.depth, fade);
            // The line runs out at its end, and the fresh one takes over there.
            let light = |[r, g, b, a]: [f64; 4]| r + g + b + 3.0 * (1.0 - a);
            let end = at.0.abs_diff(side.top) <= self.texels(END)
                && (-1.0..3.0).contains(&inward[nearer]);
            if end && light(new) < light(old) {
                share = 1.0;
            }
            let [r, g, b, a] = std::array::from_fn(|c| old[c] + (new[c] - old[c]) * share);
            let full = a.max(1e-3);
            [r / full, g / full, b / full, a].map(|v| (255.0 * v + 0.5) as u8)
        })
    }

    /// How much of the texel `at`, so far `inward` of the nearer outline, the
    /// fresh paint takes. Behind the head that is `fade`.
    fn share(&self, at: (usize, usize), side: &Side, inward: f64, depth: f64, fade: f64) -> f64 {
        let (y, cover) = (at.0, self.cover[at]);
        let above = y <= side.top;
        // Where the outline goes behind the head.
        let around = CORNER * self.face;
        let corner =
            y as f64 > side.top as f64 - around && (-around..depth + 2.0).contains(&inward);
        let specks = corner && y <= side.top + 3 && cover > 0.02;
        let beyond = inward < -1.0 && (specks || y <= side.clear && cover > 0.95);
        // Full paint past the outline is not a gap, and stays where it shows.
        let gap = corner && above && (self.alpha[at] < 0.9 || (0.5..3.0).contains(&inward));
        if beyond || gap {
            1.0
        } else if cover <= 0.5 || !above && (self.head[at] <= 0.95 || inward < depth) {
            0.0
        } else {
            fade
        }
    }
}

/// How much of each texel the one of `layers` hides that hides the most.
fn hidden(layers: &[&Layer], place: Place, (h, w): (usize, usize)) -> Grid<f32> {
    let alphas = par::map(layers, |layer| {
        let (texels, from) = layer.window(place)?;
        let alpha = layer.image.crop(texels).alpha_unit();
        Some(onto(&alpha, from, place, (h, w)))
    });
    let alphas: Vec<_> = alphas.into_iter().flatten().collect();
    let most = |at| alphas.iter().map(|alpha| alpha[at]).fold(0.0, f32::max);
    Grid::par_from_fn(h, w, |y, x| most((y, x)))
}

/// The stretches of a row that hold more than half.
fn stretches(row: &[f32]) -> Vec<Range<usize>> {
    runs(&row.iter().map(|&share| share > 0.5).collect::<Vec<_>>())
}

/// Where `share` passes `level` between column `x` and the one to its left, or
/// that one if it does not.
fn crossing(x: usize, level: f32, share: impl Fn(usize) -> f32) -> f64 {
    let (own, next) = (share(x), share(x - 1));
    let part = Some((level - own) / (next - own)).filter(|part| (0.0..1.0).contains(part));
    x as f64 + 0.5 - f64::from(part.unwrap_or(1.0))
}

/// What was `read` at places along a line, at even `steps` along it: the mean of
/// all, by how near each is for its `reach`.
fn smoothed(read: &[(f64, [f32; 4])], steps: &[f64], reach: f64) -> Grid<[f64; 4]> {
    let mean = |step: &f64| {
        let near = |at: f64| (-0.5 * ((at - step) / reach).powi(2)).exp();
        let shares: Vec<_> = read.iter().map(|read| near(read.0)).collect();
        let total: f64 = shares.iter().sum();
        std::array::from_fn(|c| {
            let parts = shares.iter().zip(read);
            let parts = parts.map(|(share, read)| share * f64::from(read.1[c]));
            parts.sum::<f64>() / total
        })
    };
    filter::line(&steps.iter().map(mean).collect::<Vec<_>>())
}

/// Where the left side of a neck ends in one row.
#[derive(Clone, Copy)]
struct Border {
    x: f64,
    /// Whether the skin just inside it shows.
    shown: bool,
    /// Whether it is a line of ink that the paint goes on past.
    inked: bool,
    /// Whether the head leaves it free.
    bare: bool,
}

/// The left side of a neck.
struct Side {
    borders: Vec<Option<Border>>,
    /// How it runs where it goes behind the head, in row `top` at column `at`.
    line: Line,
    top: usize,
    at: f64,
    /// The row down to which hidden paint beyond a line of ink goes.
    clear: usize,
    /// The paint across it from `OUTSIDE` inwards. Missing where hair hides it.
    stroke: Option<Grid<[f64; 4]>>,
}

impl Side {
    fn of(sheet: &Sheet, middle: f64) -> Option<Self> {
        let highest = sheet.row(HIGHEST);
        let border = |y| (y >= highest).then(|| sheet.border(y, middle)).flatten();
        let borders: Vec<_> = (0..sheet.paint.h()).map(border).collect();
        let rows = |fits: fn(&Border) -> bool| -> Vec<bool> {
            let borders = borders.iter();
            borders
                .map(|border| border.as_ref().is_some_and(fits))
                .collect()
        };
        let [shortest, longest] = STRETCH.map(|length| sheet.texels(length));
        let shown = rows(|border| border.shown);
        let starts = runs(&shown[..sheet.row(LOWEST[0])]).into_iter();
        let in_view = starts.filter(|run| run.len() >= 4).find_map(|run| {
            let rows = run.start..run.start + longest;
            Line::find(&borders, &shown, rows, shortest)
        });
        // Where hair hides it the paint tells how it runs, but for what the head
        // hides as well, where that can be anything.
        let covered = || {
            let bare = rows(|border| border.bare);
            let [least, most] = COVERED.map(|length| sheet.texels(length));
            let mut ends = runs(&bare[..sheet.row(LOWEST[1])]).into_iter();
            let run = ends.rfind(|run| run.len() >= least)?;
            let from = run.start.max(run.end.saturating_sub(most));
            Line::find(&borders, &bare, from..run.end, shortest)
        };
        let shows = in_view.is_some();
        let line = in_view.or_else(covered)?;
        let (top, near) = if shows {
            (line.points.first()?.y as usize, sheet.texels(STROKE))
        } else {
            (line.points.last()?.y as usize - 2, line.points.len())
        };
        let near = line.points.iter().take(near);
        let near = near.map(|p| p.x - line.lean * (p.y - top as f64));
        let mut ink = runs(&rows(|border| border.inked)[top..]).into_iter();
        let ink = ink.find(|run| run.start <= 3);
        Some(Self {
            top,
            at: median(&near.collect::<Vec<_>>()),
            clear: ink.map_or(top, |run| top + run.end),
            stroke: shows.then(|| stroke(sheet, &line, &borders)).flatten(),
            borders,
            line,
        })
    }
}

/// The paint across an outline that shows, in steps of `STEP` from `OUTSIDE`
/// inwards.
fn stroke(sheet: &Sheet, line: &Line, borders: &[Option<Border>]) -> Option<Grid<[f64; 4]>> {
    let depth = sheet.texels(STROKE);
    // The jaw shades the first rows.
    let rows = &line.points[(line.points.len() / 4).min(2)..];
    let read = rows.iter().flat_map(|p| {
        let (y, x) = (p.y as usize, p.x as usize);
        let columns = x.saturating_sub(depth + 2)..sheet.paint.w().min(x + depth + 3);
        // Paint past a line of ink is of something else.
        let inked = borders[y].is_some_and(|border| border.inked);
        columns.map(move |x| {
            let inward = x as f64 + 0.5 - p.x;
            let own = if inked {
                (inward + 0.5).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (inward, sheet.paint[(y, x)].map(|v| v * own as f32))
        })
    });
    let read: Vec<_> = read.collect();
    let count = ((depth as f64 + OUTSIDE) / STEP) as usize + 1;
    let steps: Vec<_> = (0..count).map(|i| i as f64 * STEP - OUTSIDE).collect();
    let medians = steps.iter().filter_map(|&step| {
        let near = read.iter().filter(|read| (read.0 - step).abs() <= STEP);
        let near: Vec<_> = near.map(|read| read.1).collect();
        (near.len() > 1).then(|| (step, median_rgb(&near)))
    });
    let medians: Vec<_> = medians.collect();
    (!medians.is_empty()).then(|| smoothed(&medians, &steps, 0.85 * STEP))
}

/// A straight stretch of an outline.
struct Line {
    /// How many columns inwards it goes in a row.
    lean: f64,
    points: Vec<DVec2>,
}

impl Line {
    /// The longest one from the start of `rows` on, of `least` rows or more, by
    /// the `borders` that fit.
    fn find(
        borders: &[Option<Border>],
        fits: &[bool],
        rows: Range<usize>,
        least: usize,
    ) -> Option<Self> {
        let mut count = rows.len();
        while count >= least {
            let held = (rows.start..borders.len()).take(count);
            let held = held.filter(|&y| fits[y]);
            let held: Vec<_> = held
                .filter_map(|y| Some(dvec2(borders[y]?.x, y as f64)))
                .collect();
            if held.len() >= 4 && 10 * held.len() >= 7 * count {
                let apart = (held.len() / 3).max(1);
                let pairs = (apart..held.len()).flat_map(|by| held.iter().zip(&held[by..]));
                let leans = pairs.map(|(a, b)| (b.x - a.x) / (b.y - a.y));
                let lean = median(&leans.collect::<Vec<_>>());
                let off = |p: &DVec2| p.x - lean * p.y;
                let middle = median(&held.iter().map(off).collect::<Vec<_>>());
                let mut points = held.clone();
                points.retain(|p| (off(p) - middle).abs() <= 1.0);
                if 4 * points.len() >= 3 * held.len() && lean.abs() < STEEP {
                    return Some(Self { lean, points });
                }
            }
            count = count * 4 / 5;
        }
        None
    }
}

/// How both outlines run: how far each lies from its own side of a sheet of that
/// `width`, row by row.
struct Lines {
    xs: [Vec<f64>; 2],
    width: f64,
}

impl Lines {
    /// Above where they go behind the head they run on along themselves, ease to
    /// the lean they share and close in a cap.
    fn of(sides: &[Side; 2], sheet: &Sheet) -> Self {
        let (width, face) = (sheet.paint.w() as f64, sheet.face);
        let leans = [0, 1].map(|i| {
            let [own, other] = [i, 1 - i].map(|i| sides[i].line.lean.clamp(-LEAN, LEAN));
            // A short stretch tells little.
            let sure = (sides[i].line.points.len() as f64 / (SURE * face)).min(1.0);
            own * sure - other * (1.0 - sure)
        });
        let mut xs = [0, 1].map(|i| {
            let side = &sides[i];
            let shared = (leans[i] - leans[1 - i]) / 2.0;
            let mut xs = vec![side.at; side.borders.len()];
            for y in (0..side.top).rev() {
                let up = (side.top - y - 1) as f64 / face;
                let own = 1.0 - smoothstep((up - OWN) / EASE);
                xs[y] = xs[y + 1] - shared - (leans[i] - shared) * own;
            }
            for y in side.top + 1..xs.len() {
                xs[y] = side.borders[y].map_or(xs[y - 1], |border| border.x);
            }
            xs
        });
        let first = sides[0].top.min(sides[1].top);
        let cap = first as f64 - CLOSE * face;
        // Paint that reaches above the face takes the neck no farther.
        let end = sheet.row(-1.0) as f64;
        for y in 0..first {
            let rise = ((cap - y as f64) / (cap - end)).clamp(0.0, 1.0);
            let half = (width - xs[0][y] - xs[1][y]) / 2.0;
            let closed = half * (1.0 - (1.0 - rise.powi(4)).sqrt());
            for xs in &mut xs {
                xs[y] += closed;
            }
        }
        Self { xs, width }
    }

    /// How far inwards of either a texel lies.
    fn inward(&self, (y, x): (usize, usize)) -> [f64; 2] {
        let x = x as f64 + 0.5;
        [x - self.xs[0][y], self.width - x - self.xs[1][y]]
    }
}

/// What the neck is painted with behind the head.
struct Fresh {
    strokes: [Grid<[f64; 4]>; 2],
    /// Across the throat.
    tones: Grid<[f64; 4]>,
    /// How far inwards the strokes reach, in texels.
    depth: f64,
}

impl Fresh {
    /// Its paint so far inwards of both outlines.
    fn at(&self, inward: [f64; 2]) -> [f64; 4] {
        if inward[0].min(inward[1]) < -OUTSIDE {
            return [0.0; 4];
        }
        let across = (inward[0] / (inward[0] + inward[1]).max(1e-3)).clamp(0.0, 1.0);
        let steps = (self.tones.w() - 1) as f64;
        let mut paint = sample::at_rgb(&self.tones, 0.0, across * steps, Edge::Nearest);
        paint[3] = 1.0;
        for (stroke, inward) in self.strokes.iter().zip(inward) {
            let share = 1.0 - smoothstep((inward / self.depth - 0.4) / 0.6);
            let line = sample::at_rgb(stroke, 0.0, (inward + OUTSIDE) / STEP, Edge::Nearest);
            for (paint, line) in paint.iter_mut().zip(line) {
                *paint += (line - *paint) * share;
            }
        }
        paint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::frame::measure;

    const NONE: [u8; 4] = [0; 4];
    const SKIN: [u8; 4] = [220, 170, 150, 255];
    const LINE: [u8; 4] = [70, 40, 40, 255];
    const HAIR: [u8; 4] = [90, 90, 120, 255];

    /// A layer painted by where a point lies and by how far inwards it does of
    /// the neck's left and right outline. The neck slants, narrows on the way
    /// down and widens into the shoulders.
    fn layer(name: &str, paint: impl Fn(DVec2, [f64; 2]) -> [u8; 4]) -> Layer {
        let page = Rgba8::from_fn(260, 200, |y, x| {
            let at = dvec2(x as f64 + 0.5, y as f64 + 0.5);
            let (down, shoulder) = (at.y - 180.0, 1.7 * (at.y - 215.0).max(0.0));
            let left = 74.0 + 0.3 * down - shoulder;
            let right = 126.0 + 0.1 * down + shoulder;
            paint(at, [at.x - left, right - at.x])
        });
        let held = page.bounds_where(|paint| paint[3] > 0).unwrap();
        let place = [held.x0, held.y0, held.w(), held.h()].map(|v| v as f64);
        Layer::new(name, place, page.crop(held))
    }

    fn mixed(a: [u8; 4], b: [u8; 4], share: f64) -> [u8; 4] {
        let share = share.clamp(0.0, 1.0);
        let mix = |c: usize| f64::from(a[c]) * (1.0 - share) + f64::from(b[c]) * share;
        std::array::from_fn(|c| mix(c).round() as u8)
    }

    /// The neck from behind the eyes down, with soft lines of ink along its sides.
    fn neck(at: DVec2, [left, right]: [f64; 2]) -> [u8; 4] {
        let inward = left.min(right);
        let [r, g, b, _] = mixed(LINE, SKIN, (inward - 1.0) / 2.0);
        let paint = mixed([r, g, b, 0], [r, g, b, 255], (inward + 1.0) / 2.0);
        if at.y > 100.0 { paint } else { NONE }
    }

    /// How far out a point lies in the head, whose chin is in row 180, from its
    /// middle to its outline.
    fn out(at: DVec2) -> f64 {
        ((at - dvec2(100.0, 100.0)) / dvec2(60.0, 80.0)).length()
    }

    /// `neck` under a head, and `over` that.
    fn figure(neck: Layer, over: Option<Layer>) -> Stack {
        let skin = [245, 215, 200, 255];
        let face = layer("face", |at, _| if out(at) < 1.0 { skin } else { NONE });
        let layers = [neck, face].into_iter().chain(over);
        Stack::new(dvec2(200.0, 260.0), layers.collect())
    }

    /// The premultiplied paint of `layers` over each other.
    fn page(layers: &[Layer]) -> Grid<[f32; 4]> {
        let page = Grid::new(260, 200, [0.0; 4]);
        layers.iter().fold(page, |page, layer| {
            let paint = premultiplied(&layer.image);
            let paint = onto(&paint, layer.place, [0.0, 0.0, 200.0, 260.0], page.shape());
            let over = |over: &[f32; 4], under: &[f32; 4]| {
                std::array::from_fn(|c| over[c] + under[c] * (1.0 - over[3]))
            };
            paint.zip(&page, over)
        })
    }

    /// The most that `a` and `b` differ in `rows`.
    fn apart(a: &Grid<[f32; 4]>, b: &Grid<[f32; 4]>, rows: Range<usize>) -> f32 {
        let texels = rows.flat_map(|y| a.row(y).iter().zip(b.row(y)));
        let apart = texels.flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs()));
        apart.fold(0.0, f32::max)
    }

    /// The neck of `stack` carried on up. It has to show at rest as before, but
    /// for the corners at the jaw, and to go on behind that as if it had been
    /// drawn there.
    fn carried_on(stack: &Stack) -> Grid<[f32; 4]> {
        let after = with_neck_under_face(stack.clone(), &measure(stack).unwrap());
        let (drawn, shown) = (page(&stack.layers), page(&after.layers));
        for (rows, most) in [(0..168, 0.003), (168..180, 0.08), (180..260, 0.003)] {
            let off = apart(&drawn, &shown, rows.clone());
            assert!(off < most, "at rest in rows {rows:?}: {off}");
        }
        let grown = page(&after.layers[..1]);
        let off = apart(&grown, &page(&[layer("neck", neck)]), 156..170);
        assert!(off < 0.25, "behind the jaw: {off}");
        grown
    }

    #[test]
    fn a_neck_cut_at_the_jaw_goes_on_along_its_outlines_and_closes() {
        for speck in [false, true] {
            let cut = layer("neck", |at, sides| match out(at) {
                // Pieces of ears.
                ..0.95 if sides[0].abs() < 8.0 && (120.0..150.0).contains(&at.y) => HAIR,
                ..0.95 => NONE,
                _ if speck && at.distance(dvec2(100.0, 8.0)) < 2.0 => HAIR,
                _ => neck(at, sides),
            });
            let grown = carried_on(&figure(cut, None));
            let width = |y: usize| grown.row(y).iter().map(|paint| paint[3]).sum::<f32>();
            let top = (12..180).find(|&y| width(y) > 0.0).unwrap();
            // Paint above the head takes it no farther than the top of the face.
            assert_eq!(top, if speck { 25 } else { 80 });
            for y in top + 40..180 {
                let step = (width(y) - width(y + 1)).abs();
                assert!(step < 0.5, "row {y}: {step}");
            }
        }
    }

    #[test]
    fn an_outline_that_ends_short_of_the_jaw_reaches_it() {
        let short = |at, [left, right]: [f64; 2]| {
            let gap = out(at) < 1.03 && left.min(right) < 4.0;
            if gap { NONE } else { neck(at, [left, right]) }
        };
        let hair = layer("front hair", |_, [left, right]| {
            if left.min(right) > 4.0 { HAIR } else { NONE }
        });
        let [short, whole] = [layer("neck", short), layer("neck", neck)]
            .map(|neck| figure(neck, Some(hair.clone())));
        let after = with_neck_under_face(short.clone(), &measure(&short).unwrap());
        let off = apart(&page(&after.layers), &page(&whole.layers), 0..260);
        assert!(off < 0.25, "{off}");
    }

    #[test]
    fn a_neck_that_widens_toward_an_ear_on_its_sheet_stays_as_it_is() {
        let widens = layer("neck", |at, sides| {
            let out = 0.35 * (200.0 - at.y).max(0.0);
            neck(at, sides.map(|side| side + out))
        });
        let stack = figure(widens, None);
        let after = with_neck_under_face(stack.clone(), &measure(&stack).unwrap());
        assert!(after == stack);
    }

    #[test]
    fn paint_past_a_line_of_ink_goes_where_hair_hides_it() {
        let past = layer("neck", |at, sides| {
            let [r, g, b, a] = neck(at, sides);
            let on = at.y > 100.0 && (-12.0..1.0).contains(&sides[1]);
            if on {
                mixed(SKIN, [r, g, b, 255], f64::from(a) / 255.0)
            } else {
                [r, g, b, a]
            }
        });
        let hair = layer(
            "front hair",
            |_, [_, right]| if right < -1.0 { HAIR } else { NONE },
        );
        let grown = carried_on(&figure(past, Some(hair)));
        // Below the jaw too, as far as the hair hides it.
        assert!((150..210).all(|y| grown.row(y)[130][3] == 0.0));
    }

    #[test]
    fn a_side_that_hair_hides_goes_on_by_its_paint_and_the_line_of_the_other() {
        // To the middle, and to where too little skin shows to tell its tones.
        for shows in [f64::INFINITY, 10.0] {
            let bare = layer("neck", |at, sides| {
                let [r, g, b, a] = neck(at, sides);
                if sides[0] < sides[1] {
                    [SKIN[0], SKIN[1], SKIN[2], a]
                } else {
                    [r, g, b, a]
                }
            });
            let hair = layer("front hair", |_, [left, right]| {
                if left < right || right > shows {
                    HAIR
                } else {
                    NONE
                }
            });
            carried_on(&figure(bare, Some(hair)));
        }
    }

    #[test]
    fn what_a_neck_has_of_the_line_of_the_jaw_gives_way_to_its_skin() {
        let under = |at: DVec2, sides: [f64; 2]| {
            let jaw = at.y > 100.0 && (0.97..1.0).contains(&out(at));
            jaw && sides[0].min(sides[1]) > 8.0
        };
        let lined = layer("neck", |at, sides| {
            if under(at, sides) {
                LINE
            } else {
                neck(at, sides)
            }
        });
        let grown = carried_on(&figure(lined, None));
        let there = page(&[layer("neck", |at, sides| {
            if under(at, sides) { [255; 4] } else { NONE }
        })]);
        let skin = SKIN.map(|v| f32::from(v) / 255.0);
        for (paint, there) in grown.data().iter().zip(there.data()) {
            let off = (0..4).map(|c| (paint[c] - skin[c]).abs());
            assert!(there[3] < 1.0 || off.fold(0.0, f32::max) < 0.05);
        }
    }

    #[test]
    fn a_neck_that_does_not_tell_how_it_goes_on_stays_as_it_is() {
        let stack = figure(layer("neck", neck), None);
        let a = measure(&stack).unwrap();
        assert_ne!(with_neck_under_face(stack.clone(), &a), stack);
        let stays = |stack: Stack, a: &Anchors| {
            assert_eq!(with_neck_under_face(stack.clone(), a), stack);
        };
        let block = |place: Place, (h, w): (usize, usize), paint| {
            let neck = Layer::new("neck", place, Rgba8::new(h, w, paint));
            stays(figure(neck, None), &a);
        };
        block([70.0, 150.0, 60.0, 90.0], (90, 60), NONE);
        block([70.0, 150.0, 60.0, 90.0], (1, 1), SKIN);
        block([70.0, 150.0, 60.0, 90.0], (25, 60), SKIN);
        block([100.0, 170.0, 1.0, 1.0], (1, 1), SKIN);
        block([900.0, 150.0, 60.0, 90.0], (90, 60), SKIN);
        block([70.0, -900.0, 60.0, 90.0], (90, 60), SKIN);
        let over = stack.layers.iter().rev().cloned();
        stays(Stack::new(stack.world, over.collect()), &a);
        let mut flat = a.clone();
        flat.face.y0 = flat.face.y1;
        stays(stack, &flat);
    }
}
