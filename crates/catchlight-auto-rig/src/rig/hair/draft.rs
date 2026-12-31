//! A hair layer laid out for cutting: which lock each cell belongs to, and
//! how far back in the drawing it lies.
//!
//! At rest the locks have to cover exactly what the layer covered. A lock
//! that hangs behind the head in one place and over it in another therefore
//! comes in up to three pictures, one for each level.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use super::sheet::{FACE, Head, Sheet, Strokes, Under};
use super::split::{Split, commonest};
use super::stacking::{self, Hang};
use super::zones::BEHIND;
use super::{Part, far_from, grown, opened};
use crate::grid::{Gray, Grid, Mask, Rgb, Window};
use crate::layers::Place;
use crate::ops::label::label;
use crate::ops::math::{median, smoothstep};
use crate::ops::{filter, morph, par, resample, sample};
use crate::rig::layers::{HairPiece, Layer, Stack, opacity, premultiplied, span};

/// Over everything the layer lies over.
pub const TOP: u8 = 0;
/// Behind the head, over the neck and the clothes.
pub const REAR: u8 = 1;
/// Behind those too.
pub const BOTTOM: u8 = 2;

pub const CAP: i32 = -1;

/// Cells a face is laid out in at least. A finer drawing is cut at this
/// detail and painted at its own.
const DETAIL: f64 = 300.0;
/// The same for a drawing with fewer texels, which are divided. The cut would
/// have steps otherwise.
const COARSE: f64 = 250.0;
/// Paint fainter than this is dropped.
const HAZE: f32 = 0.02;
/// The least area of a piece.
const LEAST: f64 = 0.004;
/// The share of that which is enough of a lock whose tip lies on the neck.
const TIP: f64 = 0.25;
/// Slivers this thin along an outline are painted on what they lie on.
const LAP: f64 = 0.05;
/// A lock behind the head with less than this in view has nothing to swing
/// clear of.
const SEEN: f64 = 0.02;
/// Hair that rests behind the head is cut back this far from the figure's
/// outline, unless hair in view is this near.
pub const TUCK: f64 = 0.12;
/// Gaps this wide in what covers it are cracks between layers.
const CRACK: f64 = 0.02;
const NEAR: f64 = 0.18;
/// Cells in contact, for the width of the face, that hold a lock behind the
/// clothes.
const TUCKED: f64 = 0.15;
/// A lock with less room than this for its end beneath another is caught
/// there.
const CAUGHT: f64 = 0.10;
/// Working pixels up and down the hair by which a border is straightened.
const STRAIGHT: usize = 14;
/// How wide an end is that another lock cuts off, against the lock just
/// before it.
const BLUNT: f64 = 0.6;

pub struct Draft {
    /// Texels along the side of a cell, or one part of a texel.
    pub by: f64,
    /// Cells across a face.
    pub face: f64,
    pub origin: DVec2,
    /// A cell's size on the canvas.
    pub step: DVec2,
    /// Cells along the side of a texel, or 1 where a cell has more of these.
    pub fine: f64,
    pub rgb: Rgb,
    /// What the layer covers, and what of it the pieces are to cover.
    pub drawn: Gray,
    pub alpha: Gray,
    /// The lock of each cell, [`CAP`], or 0 where there is no hair near.
    pub locks: Grid<i32>,
    /// The place of each lock from back to front, by name. The cap is on top.
    pub rank: Vec<usize>,
    /// How much of each cell a lock holds, over the cells near it.
    pub shares: BTreeMap<i32, (Window, Gray)>,
    pub level: Grid<u8>,
    /// Hair of a lock over the neck or clothes that these still cover.
    pub under: Mask,
    /// Where a cheek comes between two pieces of a lock.
    pub apart: Mask,
    /// Whether the hair lies over the face, and what covers it otherwise.
    pub front: bool,
    pub veil: Gray,
    pub skin: Gray,
    /// The neck and the clothes.
    pub body: Gray,
    /// Other hair under the layer that stays over what is at [`REAR`] and at
    /// [`BOTTOM`].
    hair: [Gray; 2],
    /// Whether the layer's own place is over those two.
    over: [bool; 2],
    /// Where the hair of the layers above hides everything.
    pub roof: Mask,

    /// How far inside the outline of what covers each level a cell lies: the
    /// hair, with the head, and with the clothes.
    pub shore: [Grid<f64>; 3],
    pub line: Gray,
    /// The way the hair runs, either way along it.
    pub flow: Grid<DVec2>,
    /// How far along the hair from the cap each cell lies, in face widths.
    pub far: Grid<f64>,
    /// Hair to paint on the skin or the clothes it lay over: slivers taken off
    /// it, and what now hangs behind their edges.
    pub laps: Mask,
}

fn is_hair(layer: &Layer) -> bool {
    HairPiece::of(layer).is_some() && !layer.tag.contains("shadow") && layer.opacity >= 1.0
}

/// What a cell covers of an image, in colour times alpha and alpha.
fn means(layer: &Layer, by: f64) -> Grid<[f32; 4]> {
    let image = &layer.image;
    if by < 1.0 {
        let parts = by.recip().round() as usize;
        let paint = premultiplied(image);
        return resample::resize_linear(&paint, (parts * image.h(), parts * image.w()));
    }
    let by = by as usize;
    let (h, w) = (image.h().div_ceil(by), image.w().div_ceil(by));
    let share = 1.0 / (by * by) as f32 / 255.0;
    Grid::par_from_fn(h, w, |y, x| {
        let mut sum = [0.0; 4];
        for y in y * by..((y + 1) * by).min(image.h()) {
            for texel in &image.row(y)[x * by..((x + 1) * by).min(image.w())] {
                let [r, g, b, a] = texel.map(f32::from);
                let a = a / 255.0;
                for (sum, v) in sum.iter_mut().zip([r * a, g * a, b * a, 255.0 * a]) {
                    *sum += v * share;
                }
            }
        }
        sum
    })
}

/// How a lock ends.
pub struct End {
    /// Along the hair from the cap.
    pub tip: f64,
    /// Cells across, just above it.
    pub width: f64,
    /// Whether it is cut off, and no tip.
    pub blunt: bool,
}

impl End {
    pub fn of(own: &Mask, far: &Grid<f64>) -> Self {
        let tip = far.select(own).into_iter().fold(0.0, f64::max);
        let (mut before, mut end) = (0.0_f64, 0.0_f64);
        for (&deep, &far) in sample::inset(own).data().iter().zip(far.data()) {
            if far > tip - 0.06 {
                end = end.max(deep);
            } else if far > tip - 0.25 && far < tip - 0.10 {
                before = before.max(deep);
            }
        }
        Self {
            tip,
            width: 2.0 * end,
            blunt: end > BLUNT * before,
        }
    }
}

/// Hands names on from cell to cell through `on`.
fn creep(names: &mut Grid<i32>, on: &Mask, steps: usize) {
    let (h, w) = names.shape();
    let beside = |at: (usize, usize)| {
        let order = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
            (1, 1),
        ];
        order.into_iter().filter_map(move |(dy, dx)| {
            let (y, x) = (at.0.checked_add_signed(dy)?, at.1.checked_add_signed(dx)?);
            (y < h && x < w).then_some((y, x))
        })
    };
    let first = |names: &Grid<i32>, at| {
        let mut held = beside(at).map(|at| names[at]);
        held.find(|&name| name != 0)
    };
    let mut open = on.points();
    open.retain(|&at| names[at] == 0 && first(names, at).is_some());
    for _ in 0..steps {
        let found: Vec<_> = open
            .iter()
            .filter_map(|&at| Some((at, first(names, at)?)))
            .collect();
        if found.is_empty() {
            return;
        }
        for &(at, name) in &found {
            names[at] = name;
        }
        open = found.iter().flat_map(|&(at, _)| beside(at)).collect();
        open.retain(|&at| on[at] && names[at] == 0);
        open.sort_unstable();
        open.dedup();
    }
}

/// The name with the largest softened share at each target cell, given by
/// the rows and columns it reads, and the share of every name around it.
fn winners(
    names: &Grid<i32>,
    (rows, columns): (&[f64], &[f64]),
    sigma: f64,
) -> (Grid<i32>, BTreeMap<i32, (Window, Gray)>) {
    let mut windows = BTreeMap::<i32, Window>::new();
    for (y, x, &name) in names.cells() {
        let held = windows.entry(name).or_insert(Window {
            y0: y,
            y1: y + 1,
            x0: x,
            x1: x + 1,
        });
        held.y1 = y + 1;
        held.x0 = held.x0.min(x);
        held.x1 = held.x1.max(x + 1);
    }
    let windows: Vec<_> = windows.into_iter().collect();
    let reach = (3.0 * sigma + 3.0) as usize;
    let shares = par::map(&windows, |&(name, window)| {
        let window = window.grown(reach, names.shape());
        let own = names
            .crop(window)
            .map(|&held| f32::from(u8::from(held == name)));
        let own = resample::gaussian(&own, sigma);
        let span = |at: &[f64], from: usize, to: usize| {
            let end = |v: usize| at.partition_point(|&at| at < v as f64 - 0.5);
            end(from)..end(to)
        };
        let (ys, xs) = (
            span(rows, window.y0, window.y1),
            span(columns, window.x0, window.x1),
        );
        let share = Grid::from_fn(ys.len(), xs.len(), |y, x| {
            let y = rows[ys.start + y] - window.y0 as f64;
            let x = columns[xs.start + x] - window.x0 as f64;
            sample::at(&own, y, x, filter::Edge::Nearest) as f32
        });
        let target = Window {
            y0: ys.start,
            y1: ys.end,
            x0: xs.start,
            x1: xs.end,
        };
        (name, (target, share))
    });
    let mut out = Grid::new(rows.len(), columns.len(), 0);
    let mut best = Grid::new(rows.len(), columns.len(), -1.0_f32);
    for (name, (window, share)) in &shares {
        for (y, x, &share) in share.cells() {
            let at = window.at((y, x));
            if share > best[at] {
                (best[at], out[at]) = (share, *name);
            }
        }
    }
    (out, shares.into_iter().collect())
}

/// The inked outline between two locks goes to the one on top.
fn ink_up(names: &mut Grid<i32>, rank: &[usize], solid: &Mask, inked: &Mask) {
    let mut by_rank = vec![0; rank.len() + 1];
    for (name, &rank) in rank.iter().enumerate().skip(1) {
        by_rank[rank] = name as i32;
    }
    let inked = inked.and(solid);
    for _ in 0..(0.014 * FACE).round() as usize {
        let height = names.zip(solid, |&name, &solid| {
            if solid && name > 0 {
                rank[name as usize]
            } else {
                0
            }
        });
        let top = filter::maximum(&height, (3, 3));
        let mut changed = false;
        for (at, name) in names.data_mut().iter_mut().enumerate() {
            let top = top.data()[at];
            if inked.data()[at] && *name > 0 && top > rank[*name as usize] {
                (*name, changed) = (by_rank[top], true);
            }
        }
        if !changed {
            return;
        }
    }
}

/// Takes the steps out of the borders between locks: they run along the hair.
fn straightened(names: &Grid<i32>, flow: &Grid<DVec2>, line: &Grid<f64>) -> Grid<i32> {
    let (h, w) = names.shape();
    let low = filter::minimum(names, (7, 7));
    let high = filter::maximum(names, (7, 7));
    Grid::par_from_fn(h, w, |y, x| {
        let own = names[(y, x)];
        if low[(y, x)] == high[(y, x)] || own <= 0 {
            return own;
        }
        let mut votes = vec![(own, 1.0)];
        for sign in [1.0, -1.0] {
            let (mut p, mut at) = (dvec2(x as f64, y as f64), (y, x));
            let mut way = sign * flow[at];
            for step in 1..=STRAIGHT {
                p += way;
                let q = p.round();
                if q.x < 0.0 || q.y < 0.0 || q.x >= w as f64 || q.y >= h as f64 {
                    break;
                }
                at = (q.y as usize, q.x as usize);
                if names[at] <= 0 || line[at] > line[(y, x)] + 0.3 {
                    break;
                }
                way = flow[at] * flow[at].dot(way).signum();
                let near = 1.0 - step as f64 / (STRAIGHT + 1) as f64;
                match votes.iter_mut().find(|(name, _)| *name == names[at]) {
                    Some((_, votes)) => *votes += near,
                    None => votes.push((names[at], near)),
                }
            }
        }
        let most = votes.iter().max_by(|a, b| a.1.total_cmp(&b.1));
        most.map_or(own, |&(name, _)| name)
    })
}

/// What the lock of each cell is, and whether the splitter found it behind.
struct Named {
    locks: Grid<i32>,
    shares: BTreeMap<i32, (Window, Gray)>,
    behind: Mask,
    /// The working pixel in each cell.
    pixels: (Vec<f64>, Vec<f64>),
}

fn named(
    split: &Split,
    sheet: &Sheet,
    strokes: &Strokes,
    rank: &[usize],
    (origin, step): (DVec2, DVec2),
    (h, w): (usize, usize),
) -> Named {
    let mut names = split.labels.zip(
        &split.cap,
        |&name, &cap| {
            if cap { CAP } else { name as i32 }
        },
    );
    let steps = (0.35 * FACE) as usize;
    creep(&mut names, &sheet.alpha.map(|&a| a > 0.03), steps);
    // Only solid hair has a zone. Faint paint beside it goes along.
    let zoned = names.zip(&split.zones.map, |&name, &zone| name != 0 && zone != 0);
    let nearest = sample::nearest_cell(&zoned.not());
    let behind = nearest.map(|&at| {
        let hidden = split.zones.under[at] || split.zones.map[at] == BEHIND;
        f32::from(u8::from(names[at] > 0 && hidden))
    });
    let nearest = sample::nearest_cell(&names.map(|&name| name == 0));
    let full = nearest.map(|&at| names[at]);
    let own = |n: usize| (0..n).map(|i| i as f64).collect::<Vec<_>>();
    let (mut full, _) = winners(&full, (&own(full.h()), &own(full.w())), 1.6);
    let solid = sheet.alpha.map(|&a| a > 0.9);
    // A dark patch is no line.
    let inked = strokes.line.map(|&v| v > 0.16);
    let inked = inked.and_not(&opened(&inked, (0.01 * FACE).round() as usize));
    ink_up(&mut full, rank, &solid, &inked);
    for _ in 0..2 {
        full = straightened(&full, &strokes.flow, &strokes.line);
    }
    let pixel = |i: usize, axis: usize| {
        (origin[axis] + (i as f64 + 0.5) * step[axis] - sheet.origin[axis]) * sheet.scale - 0.5
    };
    let rows: Vec<_> = (0..h).map(|y| pixel(y, 1)).collect();
    let columns: Vec<_> = (0..w).map(|x| pixel(x, 0)).collect();
    let (locks, shares) = winners(&full, (&rows, &columns), 0.8);
    let behind = resample::gaussian(&behind, 1.6);
    let behind = Grid::par_from_fn(h, w, |y, x| {
        sample::at(&behind, rows[y], columns[x], filter::Edge::Nearest) > 0.5
    });
    Named {
        locks,
        shares,
        behind,
        pixels: (rows, columns),
    }
}

/// The bits of a mask, each with some room around it.
fn bits(mask: &Mask) -> Vec<(Window, Mask)> {
    let found = label(mask, true);
    let windows = found.windows().into_iter().enumerate();
    let bits = windows.map(|(i, window)| {
        let window = window.grown(1, mask.shape());
        (window, found.map.crop(window).map(|&n| n as usize == i + 1))
    });
    bits.collect()
}

/// The cells right around a bit.
fn ring(bit: &Mask) -> Mask {
    grown(bit, 1).and_not(bit)
}

/// Gives each bit of the `still` hair smaller than `least`, and so never in
/// view by that measure, to the lock it touches most, which would leave it
/// behind as it swings. Says which cells these are. One that touches the cap
/// most rests with it.
fn join_scraps(names: &mut Grid<i32>, still: &Mask, hair: &Mask, least: f64) -> Mask {
    let mut joined = still.like(|_| false);
    for (window, bit) in bits(still) {
        if bit.count() as f64 >= least {
            continue;
        }
        let beside = ring(&bit).and(&hair.crop(window));
        let (most, _) = commonest(&names.crop(window).select(&beside));
        if most > 0 {
            for at in bit.points() {
                names[window.at(at)] = most;
                joined[window.at(at)] = true;
            }
        }
    }
    joined
}

/// A lock and the levels found so far for its cells.
struct Levels {
    window: Window,
    held: Mask,
    /// Those of them with paint.
    own: Mask,
    level: Grid<u8>,
    /// Where neck, clothes or hair over them cover it.
    body: Mask,
}

impl Levels {
    /// From what covers it cell by cell, or nothing for a lock that is all
    /// over the head.
    fn of(draft: &Draft, name: i32, window: Window, behind: &Mask) -> Option<Self> {
        let sigma = (0.02 * draft.face).max(1.0);
        let held = draft.locks.crop(window).map(|&held| held == name);
        let own = held.zip(&draft.alpha.crop(window), |&held, &a| held && a > HAZE);
        let behind = behind.crop(window);
        if !own.and(&behind).any() {
            return None;
        }
        let blur = |mask: &Mask| resample::gaussian(&mask.to_gray(), sigma);
        let all = blur(&own);
        let covers = |cover: &Gray, hair: &Gray| {
            let cover = cover
                .crop(window)
                .zip(&hair.crop(window), |&a, &b| a.max(b) > 0.5);
            let part = blur(&cover.and(&own));
            let share = part.zip(&all, |&part, &all| part / all.max(1e-3) > 0.5);
            (cover, share)
        };
        let (_, on_skin) = covers(&draft.skin, &draft.hair[0]);
        let (body, on_body) = covers(&draft.body, &draft.hair[1]);
        let level = own.like(|at| match (on_skin[at], behind[at], on_body[at]) {
            (true, ..) | (_, false, _) => TOP,
            (false, true, true) => REAR,
            (false, true, false) => BOTTOM,
        });
        Some(Self {
            window,
            held,
            own,
            level,
            body,
        })
    }

    /// A cell of the layer.
    const fn cell(&self, at: (usize, usize)) -> (usize, usize) {
        self.window.at(at)
    }

    fn at(&self, level: u8) -> Mask {
        self.level.zip(&self.own, |&at, &own| own && at == level)
    }

    /// What is thin and runs along its own deeper hair goes down to that: it
    /// laps over the outline of a jaw, an ear or a sleeve.
    fn sink_laps(&mut self, draft: &Draft, laps: &mut Mask) {
        let apart = draft.apart.crop(self.window);
        for from in [TOP, REAR] {
            let flat = self.at(from);
            let thin = flat.and_not(&opened(&flat, (0.5 * LAP * draft.face).round() as usize));
            for (part, bit) in bits(&thin) {
                let ring = ring(&bit);
                let levels = self.level.crop(part);
                let deep = ring.zip(&levels, |&ring, &level| ring && level > from);
                let deep = deep.and(&self.held.crop(part)).and_not(&apart.crop(part));
                if deep.count() as f64 > 0.25 * ring.count() as f64 {
                    let (to, _) = commonest(&levels.select(&deep));
                    for (y, x) in bit.points() {
                        let at = (part.y0 + y, part.x0 + x);
                        let cell = self.cell(at);
                        laps[cell] = draft.hides(to, cell) > 0.97;
                        self.level[at] = to;
                    }
                }
            }
        }
    }

    /// What is too small to be a piece of its own moves up a level, never
    /// down, or the drawing would lose it at rest.
    fn lift_scraps(&mut self, draft: &mut Draft) {
        let small = draft.cells(LEAST);
        for from in [BOTTOM, REAR, TOP] {
            let found = bits(&self.at(from));
            let all: usize = found.iter().map(|(_, bit)| bit.count()).sum();
            for (part, bit) in found {
                if bit.count() as f64 >= small {
                    continue;
                }
                let ring = ring(&bit);
                let levels = self.level.crop(part);
                let up = ring.zip(&levels, |&ring, &level| ring && level < from);
                let up = up.and(&self.own.crop(part));
                let place = |(y, x): (usize, usize)| (part.y0 + y, part.x0 + x);
                if up.any() {
                    let (to, _) = commonest(&levels.select(&up));
                    for at in bit.points() {
                        self.level[place(at)] = to;
                    }
                } else if from == TOP && (all as f64) < small {
                    self.hand_over(
                        draft,
                        bit.points().into_iter().map(place).collect(),
                        ring.points().into_iter().map(place).collect(),
                    );
                }
            }
        }
    }

    /// Gives a bit of it to the lock beside it, if any is in its `ring`.
    fn hand_over(
        &mut self,
        draft: &mut Draft,
        bit: Vec<(usize, usize)>,
        ring: Vec<(usize, usize)>,
    ) {
        let beside = ring.into_iter().filter_map(|at| {
            let cell = self.cell(at);
            let other = draft.locks[cell];
            (!self.held[at] && draft.alpha[cell] > 0.5 && other != 0).then_some(other)
        });
        let beside: Vec<_> = beside.collect();
        if beside.is_empty() {
            return;
        }
        let (to, _) = commonest(&beside);
        for at in bit {
            draft.locks[self.cell(at)] = to;
            self.held[at] = false;
        }
    }

    /// Faint cells go along with the nearest ones that have paint.
    fn settle(&mut self) {
        if self.own.any() {
            let nearest = sample::nearest_cell(&self.own.not());
            self.level = nearest.map(|&at| self.level[at]);
        }
        self.own = self.own.and(&self.held);
    }

    /// Whether what of it goes behind the head comes down over neck or
    /// clothes.
    fn falls_over(&self, draft: &Draft) -> bool {
        let far = draft.far.crop(self.window);
        let below = self.own.zip(&self.level, |&own, &level| own && level > TOP);
        let below = far.select(&below);
        if below.is_empty() {
            return false;
        }
        let half = median(&below);
        let falls = self.own.and(&self.body);
        let falls = falls.zip(&far, |&on, &far| on && far > half).count() as f64;
        let tip = End::of(&self.own, &far).tip;
        let end = self.own.zip(&far, |&own, &far| own && far > tip - 0.06);
        let ends_on = 2 * end.and(&self.body).count() > end.count();
        let least = draft.cells(LEAST);
        let share = falls / below.len() as f64;
        // The edge of what the clothes hide lies on them, too.
        ends_on && falls > TIP * least && share > 0.05 || falls > least && share > 0.12
    }

    /// Lays it over neck and clothes all the way. What it hides beneath them
    /// still goes there.
    fn lie_over(&mut self, draft: &mut Draft) {
        for at in self.held.points() {
            if self.level[at] == BOTTOM {
                draft.under[self.cell(at)] = true;
            }
        }
        self.level = self.level.map(|&level| level.min(REAR));
    }

    /// Its slivers that lap over a collar or a neck stay there as paint.
    fn leave_slivers(&mut self, draft: &Draft, laps: &mut Mask) {
        for (part, bit) in bits(&self.at(REAR)) {
            if bit.count() as f64 >= draft.cells(LEAST) {
                continue;
            }
            let deep = sample::inset(&bit);
            let deep = deep.data().iter().copied().fold(0.0, f64::max);
            for (y, x) in bit.points() {
                let at = (part.y0 + y, part.x0 + x);
                self.level[at] = BOTTOM;
                laps[self.cell(at)] |= 2.0 * deep <= 1.2 * LAP * draft.face;
            }
        }
    }
}

/// A layer in cells, all of it on top, and which hair the splitter found behind
/// the head.
pub(super) struct Plan {
    draft: Draft,
    behind: Mask,
}

impl Plan {
    /// The layer of `part` over the drafts in `below`. Takes the locks that rest
    /// out of its `hangs`.
    pub(super) fn over(
        self,
        stack: &Stack,
        part: &mut Part,
        head: &Head,
        below: &[Draft],
        over: [bool; 2],
    ) -> Draft {
        let Self { mut draft, behind } = self;
        let (hangs, rank) = (&mut part.hangs, part.layer.rank);
        let (place, shape) = (draft.place(), draft.locks.shape());
        draft.over = over;
        draft.hair = [REAR, BOTTOM].map(|level| {
            Grid::par_from_fn(shape.0, shape.1, |y, x| {
                let p = draft.middle((y, x));
                below.iter().map(|d| d.stays(level, p)).fold(0.0, f32::max)
            })
        });
        let on = |kind: &(dyn Fn(&Layer) -> bool + Sync)| {
            opacity(stack.layers.iter().filter(|&l| kind(l)), place, shape)
        };
        draft.gather_wisps();
        let body = on(&|l| Under::of(l) == Some(Under::Body));
        if draft.front {
            draft.skin = on(&|l| Under::of(l) == Some(Under::Skin));
            draft.body = on(&|l| matches!(Under::of(l), Some(Under::Neck | Under::Body)));

            let roof = on(&|l| is_hair(l) && l.rank > rank);
            let roof = resample::gaussian(&roof, 1.5).map(|&a| a > 0.92);
            let roof = morph::close(&roof, &morph::square(5), 1);
            draft.roof = morph::open(&roof, &morph::square(7), 1);
            draft.find_levels(&behind, hangs);
        } else {
            let veil = on(&|l| {
                let front = is_hair(l) && HairPiece::of(l).is_some_and(HairPiece::front);
                front || Under::of(l).is_some()
            });
            draft.rest_hidden(&veil, &body, head, hangs);
            draft.veil = veil;
        }
        draft.find_tucked(&body, hangs);
        if draft.front {
            draft.find_ends(&behind, &body, hangs);
        }
        let names: Vec<_> = hangs.keys().copied().collect();
        let caught = par::map(&names, |&name| Some((name, draft.catcher(name)?)));
        stacking::catch(hangs, caught.into_iter().flatten().collect());
        draft
    }
}

impl Draft {
    pub(super) fn laid_out(stack: &Stack, part: &Part, head: &Head) -> Plan {
        let (layer, split, strokes) = (&part.layer, &part.split, &part.strokes);
        let texels = layer.texels_per_unit();
        let face = 2.0 * head.half * texels.x;
        let by = if face < DETAIL {
            (COARSE / face).ceil().recip()
        } else {
            (face / DETAIL).floor()
        };
        let paint = means(layer, by);
        let (h, w) = paint.shape();
        let origin = dvec2(layer.place[0], layer.place[1]);
        let step = by / texels;
        let mut rank = vec![0; split.count + 1];
        for (place, &name) in part.order.iter().enumerate() {
            rank[name as usize] = place + 1;
        }
        let named = named(split, &part.sheet, strokes, &rank, (origin, step), (h, w));
        let alpha = paint.map(|p| if p[3] < HAZE { 0.0 } else { p[3] });
        // What the working pixel in each cell says.
        let (rows, columns) = &named.pixels;
        let pixel = |(y, x): (usize, usize), (h, w): (usize, usize)| {
            let at = |at: f64, n: usize| (at.round().max(0.0) as usize).min(n - 1);
            (at(rows[y], h), at(columns[x], w))
        };
        let line = strokes.line.map(|&v| v as f32);
        let line = Grid::par_from_fn(h, w, |y, x| {
            sample::at(&line, rows[y], columns[x], filter::Edge::Nearest) as f32
        });
        let flow = Grid::from_fn(h, w, |y, x| {
            strokes.flow[pixel((y, x), strokes.flow.shape())]
        });
        let far = Grid::from_fn(h, w, |y, x| {
            let far = split.far[pixel((y, x), split.far.shape())];
            if far.is_finite() { far } else { 0.0 }
        });
        let apart = Mask::from_fn(h, w, |y, x| {
            split.zones.tapered[pixel((y, x), split.far.shape())]
        });
        let place = span(origin, step, (h, w));
        let shore = [None, Some(Under::Skin), Some(Under::Body)].map(|most| {
            let covers = |l: &&Layer| {
                is_hair(l) && l.rank > layer.rank
                    || Under::of(l).is_some_and(|under| match most {
                        None => false,
                        Some(Under::Skin) => under == Under::Skin,
                        Some(_) => true,
                    })
            };
            let cover = opacity(stack.layers.iter().filter(covers), place, (h, w));
            sample::inset(&cover.zip(&alpha, |&a, &b| a.max(b) > 0.5))
        });
        let nowhere = || Mask::new(h, w, false);
        let clear = || Gray::new(h, w, 0.0);
        let draft = Self {
            by,
            face: face / by,
            origin,
            step,
            fine: by.recip().max(1.0),
            rgb: paint.map(|&[r, g, b, a]| [r, g, b].map(|v| v / a.max(1e-3))),
            drawn: paint.map(|p| p[3]),
            alpha,
            locks: named.locks,
            rank,
            shares: named.shares,
            level: Grid::new(h, w, TOP),
            under: nowhere(),
            apart,
            front: HairPiece::of(layer).is_some_and(HairPiece::front),
            veil: clear(),
            skin: clear(),
            body: clear(),
            hair: [clear(), clear()],
            over: [false; 2],
            roof: nowhere(),
            shore,
            line,
            flow,
            far,
            laps: nowhere(),
        };
        Plan {
            draft,
            behind: named.behind,
        }
    }

    /// How much of the layer stays over what is at `level`, at a place on the
    /// canvas.
    fn stays(&self, level: u8, p: DVec2) -> f32 {
        let Some(at) = self.cell(p) else {
            return 0.0;
        };
        let over = match self.level[at] {
            TOP => self.over[usize::from(level - REAR)],
            own => own < level,
        };
        if over { self.alpha[at] } else { 0.0 }
    }

    /// Where it lies on the canvas.
    pub fn place(&self) -> Place {
        span(self.origin, self.step, self.locks.shape())
    }

    /// The cell at a place on the canvas.
    fn cell(&self, p: DVec2) -> Option<(usize, usize)> {
        let cell = (p - self.origin) / self.step;
        let (h, w) = self.locks.shape();
        let within = cell.cmpge(DVec2::ZERO).all() && cell.y < h as f64 && cell.x < w as f64;
        within.then_some((cell.y as usize, cell.x as usize))
    }

    /// Whether hair in front lies on skin at a place on the canvas.
    pub fn on_skin(&self, p: DVec2) -> bool {
        self.cell(p).is_some_and(|at| self.skin[at] > 0.5)
    }

    /// The lock painted at a place on the canvas, or [`CAP`].
    pub fn lock_at(&self, p: DVec2) -> Option<i32> {
        let at = self.cell(p)?;
        Some(self.locks[at]).filter(|&name| name != 0 && self.alpha[at] > 0.5)
    }

    /// The same with its colour, where the layer covers what lies under it.
    pub fn paint_at(&self, p: DVec2) -> Option<(i32, [f32; 3])> {
        let at = self.cell(p)?;
        (self.locks[at] != 0 && self.drawn[at] > 0.5).then(|| (self.locks[at], self.rgb[at]))
    }

    /// The way the hair runs at a place on the canvas, either way along it.
    pub fn flow_at(&self, p: DVec2) -> DVec2 {
        self.cell(p).map_or(DVec2::ZERO, |at| self.flow[at])
    }

    /// The strongest line drawn within `reach` face widths of a place on the
    /// canvas.
    pub fn line_near(&self, p: DVec2, reach: f64) -> f32 {
        let Some((y, x)) = self.cell(p) else {
            return 0.0;
        };
        let (by, (h, w)) = ((reach * self.face).ceil() as usize, self.line.shape());
        let rows = y.saturating_sub(by)..(y + by + 1).min(h);
        let cells = rows.flat_map(|y| {
            let columns = x.saturating_sub(by)..(x + by + 1).min(w);
            columns.map(move |x| (y, x))
        });
        cells.map(|at| self.line[at]).fold(0.0, f32::max)
    }

    fn cells(&self, area: f64) -> f64 {
        area * self.face * self.face
    }

    /// Faint loose wisps go whole with one lock.
    fn gather_wisps(&mut self) {
        let found = label(&self.alpha.map(|&a| a > HAZE), true);
        let areas = found.areas();
        for (i, window) in found.windows().into_iter().enumerate() {
            if areas[i] as f64 >= self.cells(0.02) {
                continue;
            }
            let own = found.map.crop(window).map(|&name| name as usize == i + 1);
            let (most, _) = commonest(&self.locks.crop(window).select(&own));
            for (y, x) in own.points() {
                self.locks[window.at((y, x))] = most;
            }
        }
    }

    /// Locks hidden behind the head have nothing to swing clear of. What lies
    /// hidden close to the outline would show beside the locks before it once
    /// they part, though hair may come out from behind the clothes.
    fn rest_hidden(
        &mut self,
        veil: &Gray,
        body: &Gray,
        head: &Head,
        hangs: &mut BTreeMap<u32, Hang>,
    ) {
        let shown = veil.zip(&self.alpha, |&veil, &a| veil < 0.5 && a > 0.5);
        let mut seen = vec![0; self.rank.len()];
        for (&name, &shown) in self.locks.data().iter().zip(shown.data()) {
            if shown && name > 0 {
                seen[name as usize] += 1;
            }
        }
        let least = self.cells(SEEN);
        hangs.retain(|&name, _| f64::from(seen[name as usize]) >= least);
        let still = self
            .locks
            .map(|&name| name > 0 && !hangs.contains_key(&(name as u32)));
        let hair = self.alpha.map(|&a| a > HAZE);
        let joined = join_scraps(&mut self.locks, &still.and(&hair), &hair, least);
        let still = still.and_not(&joined);
        self.locks.fill_where(&still, CAP);
        let clear = opened(&shown, (0.006 * self.face).round() as usize);
        let away = far_from(&clear);
        let face = self.face;
        // A crack in what covers it is no outline.
        let covered = self.shore[usize::from(BOTTOM)].map(|&deep| deep > 0.0);
        let crack = morph::ellipse(((CRACK * face).round() as usize).max(1));
        let shore = sample::inset(&morph::close(&covered, &crack, 1));
        let off = still.like(|at| {
            let near = shore[at] < TUCK * face;
            let hidden = still[at] && near && veil[at] > 0.5 && body[at] < 0.5;
            let off = hidden && away[at] > NEAR * face && head.at(self.middle(at)).y > -0.5;
            f32::from(u8::from(off))
        });
        let off = resample::gaussian(&off, (0.008 * face).max(1.0));
        for ((alpha, &off), &still) in self
            .alpha
            .data_mut()
            .iter_mut()
            .zip(off.data())
            .zip(still.data())
        {
            if still {
                *alpha *= 1.0 - smoothstep((f64::from(off) - 0.4) / 0.2) as f32;
            }
        }
    }

    /// The middle of a cell on the canvas.
    pub fn middle(&self, (y, x): (usize, usize)) -> DVec2 {
        self.origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * self.step
    }

    /// Which level each cell of a lock goes to, from what is painted beneath
    /// it.
    fn find_levels(&mut self, behind: &Mask, hangs: &BTreeMap<u32, Hang>) {
        let shape = self.locks.shape();
        let mut windows = BTreeMap::<i32, Window>::new();
        for (name, (window, _)) in &self.shares {
            windows.insert(*name, *window);
        }
        let mut laps = Mask::new(shape.0, shape.1, false);
        for &name in hangs.keys() {
            let name = name as i32;
            let Some(&window) = windows.get(&name) else {
                continue;
            };
            if window.h() == 0 || window.w() == 0 {
                continue;
            }
            let Some(mut levels) = Levels::of(self, name, window, behind) else {
                continue;
            };
            levels.sink_laps(self, &mut laps);
            levels.lift_scraps(self);
            levels.settle();
            if levels.falls_over(self) {
                levels.lie_over(self);
            } else {
                levels.leave_slivers(self, &mut laps);
            }
            for at in levels.held.points() {
                self.level[levels.cell(at)] = levels.level[at];
            }
        }
        let firm = |at| {
            let (skin, body): (f32, f32) = (self.skin[at], self.body[at]);
            let bare = self.hair[1][at] < HAZE;
            bare && skin.max(body) > 0.97 && (skin > 0.97 || !self.under[at])
        };
        let laps = Mask::from_fn(shape.0, shape.1, |y, x| laps[(y, x)] && firm((y, x)));
        let edges = Mask::from_fn(shape.0, shape.1, |y, x| {
            let at = (y, x);
            self.hides(self.level[at], at).min(self.alpha[at]) > HAZE
        });
        self.laps = laps.or(&edges);
        self.skin.fill_where(&laps, 1.0);
        self.alpha.fill_where(&laps, 0.0);
    }

    /// The lock right ahead of where another one ends: the one that covers it
    /// and is too slim to hide more of it, or the one it was cut off from.
    fn catcher(&self, name: u32) -> Option<u32> {
        let (window, _) = self.shares.get(&(name as i32))?;
        let deep = CAUGHT * self.face;
        let window = window.grown(deep as usize + 3, self.locks.shape());
        let own = window.each(|at| self.locks[at] == name as i32 && self.alpha[at] > 0.5);
        let far = self.far.crop(window);
        let end = End::of(&own, &far);
        let place = |(y, x): (usize, usize)| dvec2(x as f64, y as f64);
        let middle = |from: f64, to: f64| {
            let band = own.zip(&far, |&own, &far| {
                own && far >= end.tip - from && far <= end.tip - to
            });
            let cells = band.points();
            let sum: DVec2 = cells.iter().map(|&at| place(at)).sum();
            (!cells.is_empty()).then(|| sum / cells.len() as f64)
        };
        let down = middle(0.03, 0.0)? - middle(0.12, 0.05)?;
        // A curl may turn off in its last bit.
        let last = own.zip(&far, |&own, &far| own && far > end.tip - 0.03);
        let ways = self.flow.crop(window).select(&last).into_iter();
        let ahead: DVec2 = ways.map(|way| way * way.dot(down).signum()).sum();
        let ahead = ahead.normalize_or_zero();
        let height = |at: (usize, usize)| {
            let name = usize::try_from(self.locks[at])
                .ok()
                .filter(|&name| name > 0)?;
            let solid = self.alpha[at] > 0.5;
            solid.then(|| (std::cmp::Reverse(self.level[at]), self.rank[name]))
        };
        let (gap, nearest) = sample::nearest(&own.not());
        let last = |at: (usize, usize)| far[nearest[at]] > end.tip - 0.05;
        let touching = |at: &(usize, usize)| {
            let way = place(*at) - place(nearest[*at]);
            gap[*at] > 0.0 && gap[*at] < 1.6 && last(*at) && way.dot(ahead) > 0.5 * way.length()
        };
        let mut cells = Mask::new(own.h(), own.w(), true).points();
        cells.retain(|&at| gap[at] > 0.0 && last(at) && height(window.at(at)).is_some());
        let others = cells.iter().filter(|at| touching(at));
        let others: Vec<_> = others.map(|&at| self.locks[window.at(at)]).collect();
        let (by, count) = commonest(&others);
        if by <= 0 || (count as f64) < 0.5 * end.width {
            return None;
        }
        let of =
            |cells: Vec<(usize, usize)>| cells.into_iter().filter_map(|at| height(window.at(at)));
        let mine = of(own.points()).max()?;
        let level = usize::from(mine.0.0);
        cells.retain(|&at| height(window.at(at)) > Some(mine));
        let covers = cells.iter().filter(|at| touching(at)).count();
        let hidden = cells
            .iter()
            .filter(|&&at| self.shore[level][window.at(at)] >= gap[at]);
        let hidden = hidden.map(|&at| gap[at]).fold(0.0, f64::max);
        let caught = if 2 * covers > count {
            hidden < deep
        } else {
            end.blunt
        };
        caught.then_some(by as u32)
    }

    /// Marks the locks that go behind the head on their way down and hang
    /// there without lying on the clothes.
    fn find_ends(&self, behind: &Mask, body: &Gray, hangs: &mut BTreeMap<u32, Hang>) {
        for (&name, hang) in hangs.iter_mut().filter(|(_, hang)| !hang.behind) {
            let Some(&(window, _)) = self.shares.get(&(name as i32)) else {
                continue;
            };
            let own = self.locks.crop(window).map(|&held| held == name as i32);
            let own = own.zip(&self.alpha.crop(window), |&own, &a| own && a > 0.5);
            let far = self.far.crop(window);
            let cells = far.select(&own);
            if cells.is_empty() {
                continue;
            }
            let half = median(&cells);
            let lower = own.zip(&far, |&own, &far| own && far > half);
            let past = behind
                .crop(window)
                .zip(&body.crop(window), |&behind, &body| behind && body < 0.5);
            hang.ends_behind = 5 * past.and(&lower).count() > 3 * lower.count();
        }
    }

    /// Marks the locks whose paint ends where the clothes cover them.
    fn find_tucked(&self, body: &Gray, hangs: &mut BTreeMap<u32, Hang>) {
        let edge = body.zip(&self.alpha, |&body, &a| body > 0.5 && a < 0.5);
        let edge = grown(&edge, 2);
        let mut cut = vec![0; self.rank.len()];
        for (at, &name) in self.locks.data().iter().enumerate() {
            let over = match self.level.data()[at] {
                TOP => self.over[1],
                level => level < BOTTOM,
            };
            let beneath = !over || self.under.data()[at];
            let ends = edge.data()[at] && beneath && self.alpha.data()[at] > 0.5;
            if name > 0 && ends {
                cut[name as usize] += 1;
            }
        }
        for (&name, hang) in hangs {
            hang.tucked = f64::from(cut[name as usize]) > TUCKED * self.face;
        }
    }

    /// How much of the head and the clothes covers what is at `level`.
    fn hides(&self, level: u8, at: (usize, usize)) -> f32 {
        match level {
            TOP => 0.0,
            REAR => self.skin[at],
            _ => self.skin[at].max(self.body[at]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_scrap_goes_with_the_lock_it_hangs_from() {
        // The cap over a lock that hangs down the left. Two hidden bits touch
        // the lock and a third the cap.
        let mut names = Grid::from_fn(60, 40, |y, x| match (y, x) {
            (0..10, _) => CAP,
            (10..40, 0..10) => 1,
            (40..46, 0..10) => 2,
            (15..35, 10..30) => 3,
            (10..14, 30..36) => 4,
            _ => 0,
        });
        let hair = names.map(|&name| name != 0);
        let still = names.map(|&name| name > 1);
        let joined = join_scraps(&mut names, &still, &hair, 100.0);
        let now = [(43, 5), (25, 20), (12, 33)].map(|at| (names[at], joined[at]));
        assert_eq!(now, [(1, true), (3, false), (4, false)]);
    }

    #[test]
    fn a_frayed_border_between_locks_is_drawn_straight_along_the_hair() {
        let names = Grid::from_fn(60, 40, |y, x| {
            let border = if y % 5 == 2 { 24 } else { 20 };
            if x < border { 1 } else { 2 }
        });
        let flow = Grid::new(60, 40, DVec2::Y);
        let straight = straightened(&names, &flow, &Grid::new(60, 40, 0.0));
        let steps = |names: &Grid<i32>| {
            let border = |y| (0..40).filter(|&x| names[(y, x)] == 1).count();
            (15..45).filter(|&y| border(y) != border(y + 1)).count()
        };
        assert!(
            steps(&names) == 12 && steps(&straight) == 0,
            "{}",
            steps(&straight)
        );
        assert_eq!((straight[(30, 10)], straight[(30, 30)]), (1, 2));
    }
}
