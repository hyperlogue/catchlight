//! Gaps, tears and detached pieces, frame by frame.
//!
//! Background inside the figure is found two ways: a hole the outside does
//! not reach, and a crack, background narrower than [`NARROW`] between paint
//! on both sides. Each such pixel is carried back to rest along its
//! narrowest crossing, between where the paint on either side lay at rest:
//! only where the drawing had paint there is it a problem, so a gap the
//! drawing itself leaves, between two locks of hair say, is none. A crack
//! that opens beside paint a part in front hid at rest is a limb moving off
//! what it covered, which no drawing paints. A crack between two parts whose
//! paint met at rest, both in sight, is a tear; anything else a gap.
//!
//! Sizes are in thousandths of the character's height, a pixel or so as a
//! person sees the whole character.

use std::collections::HashMap;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{CheckLevel, CheckProblemKind, CheckedRun, SeamsCheck};
use catchlight_extension_animations::Clip;
use catchlight_player::{Coverage, NO_PART, PartPoints, Raster, drawn_bounds};

use super::play::{Run, play};
use super::{Finding, MAX_PROBLEMS, Played, Subject, Tuning, centre_of, ordered, owner_at, worst};

/// Pixels across the character's height a frame is drawn at.
const RASTER: f32 = 1600.0;
/// Paint this opaque hides the background; anything less lets it show
/// through, as a faint seam does.
const OPAQUE: f32 = 0.9;
/// Paint this faint still holds two pieces of the figure together.
const JOINED: f32 = 0.05;
/// The widest background that counts as a crack.
const NARROW: f32 = 3.0;
/// The widest crossing a hole is carried back to rest by.
const REACH: f32 = 32.0;
/// A hole between two parts whose sides lay at most this share of its
/// width apart at rest opened there.
const OPENED: f32 = 0.35;
/// Paint of two parts this close at rest met there.
const JOIN: f32 = 2.0;
/// How far inside the drawing's paint a point carried back to rest must
/// land.
const DEEP: f32 = 1.0;
/// Problems this close at rest are the same one; between the same parts,
/// pieces of one seam this far apart are.
const SAME_PLACE: f32 = 4.0;
const SAME_SEAM: f32 = 24.0;
/// How well a drawing must match the rest pose's paint to stand for it.
pub const AGREEMENT: f32 = 0.8;

/// Where the drawing had paint, in the world, and how plainly the
/// background would show against it: 0 for none, 255 for black.
pub struct Reference {
    raster: Raster,
    contrast: Vec<u8>,
}

impl Reference {
    /// What `coverage` draws.
    pub fn of_coverage(coverage: &Coverage) -> Self {
        Self {
            raster: coverage.raster,
            contrast: (0..coverage.raster.len())
                .map(|i| if coverage.solid(i) { u8::MAX } else { 0 })
                .collect(),
        }
    }

    /// `contrast`, row by row from the top, laid over `raster`.
    pub const fn of_pixels(raster: Raster, contrast: Vec<u8>) -> Self {
        Self { raster, contrast }
    }

    /// Only paint [`DEEP`] thousandths of the character's height `unit`
    /// inside its edge, as far as a point carried back to rest may stray
    /// from where it lay.
    pub fn eroded(self, unit: f32) -> Self {
        let raster = self.raster;
        let by = (DEEP * unit * raster.scale).round() as usize;
        if by == 0 {
            return self;
        }
        let (w, h) = (raster.width, raster.height);
        // All of a window of 2 * by + 1 along a line is paint.
        let deep = |line: &[bool]| -> Vec<bool> {
            let mut sum = vec![0usize; line.len() + 1];
            for (i, &p) in line.iter().enumerate() {
                sum[i + 1] = sum[i] + usize::from(p);
            }
            (0..line.len())
                .map(|i| {
                    let (lo, hi) = (i.saturating_sub(by), (i + by + 1).min(line.len()));
                    hi - lo == 2 * by + 1 && sum[hi] - sum[lo] == hi - lo
                })
                .collect()
        };
        let mut across = Vec::with_capacity(w * h);
        for row in self.contrast.chunks(w) {
            let painted: Vec<bool> = row.iter().map(|&c| c > 0).collect();
            across.extend(deep(&painted));
        }
        let mut contrast = vec![0; w * h];
        let mut column = vec![false; h];
        for x in 0..w {
            for y in 0..h {
                column[y] = across[y * w + x];
            }
            for (y, deep) in deep(&column).into_iter().enumerate() {
                if deep {
                    contrast[y * w + x] = self.contrast[y * w + x];
                }
            }
        }
        Self { raster, contrast }
    }

    /// How plainly the background shows where the drawing had paint at
    /// `world`, 0..=1.
    pub fn contrast(&self, world: Vec2) -> f32 {
        self.raster.pixel(world).map_or(0.0, |(col, row)| {
            f32::from(self.contrast[row * self.raster.width + col]) / 255.0
        })
    }

    fn painted(&self, world: Vec2) -> bool {
        self.contrast(world) > 0.0
    }

    /// How much of the paint this and `other` show they share.
    pub fn agreement(&self, other: &Coverage) -> f32 {
        let (mut both, mut either) = (0u64, 0u64);
        let raster = other.raster;
        for row in 0..raster.height {
            for col in 0..raster.width {
                let drawn = other.solid(row * raster.width + col);
                let painted = self.painted(raster.centre(col, row));
                both += u64::from(drawn && painted);
                either += u64::from(drawn || painted);
            }
        }
        if either == 0 {
            1.0
        } else {
            both as f32 / either as f32
        }
    }
}

/// The rest pose's coverage, and its connected pieces, for telling paint
/// cut off in motion from paint drawn apart.
pub struct Rest {
    coverage: Coverage,
    piece: Vec<u32>,
    sizes: Vec<u32>,
}

impl Rest {
    pub fn of(coverage: Coverage) -> Self {
        let (piece, sizes) = label(&joined(&coverage), coverage.raster);
        Self {
            coverage,
            piece,
            sizes,
        }
    }

    /// Square world units of the rest piece at `world`; 0 off the figure.
    fn area_at(&self, world: Vec2) -> f32 {
        let raster = self.coverage.raster;
        raster
            .pixel(world)
            .map(|(col, row)| self.piece[row * raster.width + col])
            .filter(|&piece| piece != NONE)
            .map_or(0.0, |piece| {
                self.sizes[piece as usize] as f32 / (raster.scale * raster.scale)
            })
    }

    /// Whether `part`'s paint at rest position `world` was in front there.
    fn in_sight(&self, part: u32, world: Vec2) -> bool {
        owner_at(&self.coverage, world) == Some(part)
    }
}

/// One problem in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: CheckProblemKind,
    /// Node slots, the most involved first.
    pub parts: Vec<u32>,
    pub min: Vec2,
    pub max: Vec2,
    /// The box round where it was at rest, which stays put however the
    /// frames move it.
    pub was: (Vec2, Vec2),
    /// Square world units.
    pub area: f32,
    /// The widest crossing, in world units.
    pub width: f32,
    /// World units.
    pub length: f32,
}

const NONE: u32 = u32::MAX;

/// Pixels per world unit: [`RASTER`] across the character, but no finer
/// than its textures' texels.
fn scale_of(subject: &Subject) -> f32 {
    let across = RASTER / (subject.unit() * 1000.0);
    match subject.paint.density() {
        texels if texels > 0.0 => across.min(texels),
        _ => across,
    }
}

/// The rest pose drawn as frames are.
pub fn rest_coverage(subject: &Subject) -> Coverage {
    let scale = scale_of(subject);
    let pad = Vec2::splat(4.0 / scale);
    let raster = Raster::over(subject.rest_min - pad, subject.rest_max + pad, scale);
    Coverage::draw(
        &subject.model,
        &subject.rest_puppet(),
        &subject.paint,
        raster,
    )
}

/// What looking for seams in one frame needs: the rest pose and what it
/// already shows, and the raster frames are drawn at.
pub struct Looking<'a> {
    subject: &'a Subject,
    reference: &'a Reference,
    rest: Rest,
    at_rest: Vec<Found>,
    unit: f32,
    scale: f32,
}

impl<'a> Looking<'a> {
    pub fn new(subject: &'a Subject, reference: &'a Reference) -> Self {
        let rest = Rest::of(rest_coverage(subject));
        let unit = subject.unit();
        let at_rest = find(&rest.coverage, reference, &rest, unit, &subject.tuning);
        Self {
            subject,
            reference,
            rest,
            at_rest,
            unit,
            scale: scale_of(subject),
        }
    }

    /// Which of the `own` frames of `clip` seams are looked for in.
    pub fn picking(&self, clip: &Clip, own: u32) -> Picking {
        let tuning = &self.subject.tuning;
        let step = if clip.timestep > 0.0 {
            ((1.0 / (clip.timestep * tuning.seam_rate)).floor() as u32).max(1)
        } else {
            1
        };
        let mut keys: Vec<u32> = clip
            .lanes
            .iter()
            .flat_map(|lane| {
                lane.keyframes()
                    .iter()
                    .map(|key| key.frame.min(own.max(1) - 1))
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        Picking {
            step,
            own,
            keys,
            moved: tuning.seam_moved * self.unit,
            last: None,
        }
    }

    /// What one posed frame shows.
    pub fn found(&self, puppet: &catchlight_core::Puppet) -> Vec<Found> {
        let subject = self.subject;
        let Some(bounds) = drawn_bounds(&subject.model, puppet) else {
            return Vec::new();
        };
        let (rest_min, rest_max) = (subject.rest_min, subject.rest_max);
        // A rig that flings a vertex far off would otherwise ask for a frame
        // the size of its fling.
        let reach = (rest_max - rest_min) * 0.5;
        let pad = Vec2::splat(4.0 / self.scale);
        let min = bounds.min.max(rest_min - reach) - pad;
        let max = bounds.max.min(rest_max + reach) + pad;
        let raster = Raster::over(min, max, self.scale);
        let coverage = Coverage::draw(&subject.model, puppet, &subject.paint, raster);
        find(
            &coverage,
            self.reference,
            &self.rest,
            self.unit,
            &subject.tuning,
        )
    }
}

/// Which frames of one clip seams are looked for in: at most `seam_rate`
/// a second, and of those only where a part moved `seam_moved` since the
/// last frame looked at, as a seam shows at much the same size a pixel
/// either way; always the clip's first and last frames and its keyframes,
/// where it holds an extreme.
pub struct Picking {
    step: u32,
    own: u32,
    /// Sorted.
    keys: Vec<u32>,
    /// World units.
    moved: f32,
    /// Where the parts were in the last frame looked at.
    last: Option<Vec<PartPoints>>,
}

impl Picking {
    fn ends(&self, frame: u32) -> bool {
        frame == 0 || frame + 1 == self.own || self.keys.binary_search(&frame).is_ok()
    }

    /// Whether `frame` may be looked at, whatever moved.
    pub fn candidate(&self, frame: u32) -> bool {
        frame < self.own && (frame.is_multiple_of(self.step) || self.ends(frame))
    }

    /// Whether to look at candidate `frame`, whose parts are at `points`.
    pub fn take(&mut self, frame: u32, points: &[PartPoints]) -> bool {
        let take = self.ends(frame)
            || self
                .last
                .as_deref()
                .is_none_or(|last| moved(last, points) >= self.moved);
        if take {
            self.last = Some(points.to_vec());
        }
        take
    }
}

/// The farthest any followed point moved between `from` and `to`; without
/// end where a part came or went.
fn moved(from: &[PartPoints], to: &[PartPoints]) -> f32 {
    if from.len() != to.len() {
        return f32::INFINITY;
    }
    from.iter()
        .zip(to)
        .map(|(a, b)| {
            if a.slot != b.slot || a.points.len() != b.points.len() {
                return f32::INFINITY;
            }
            a.points
                .iter()
                .zip(&b.points)
                .map(|(p, q)| p.distance(*q))
                .fold(0.0, f32::max)
        })
        .fold(0.0, f32::max)
}

/// What each looked-at frame of one run showed, by frame.
pub type Seen = Vec<(u32, Vec<Found>)>;

/// Seams over the frames of `runs` picked, against where `reference` had
/// paint.
pub fn check(
    subject: &Subject,
    runs: &mut [Played],
    reference: &Reference,
) -> (SeamsCheck, Vec<Finding>) {
    let looking = Looking::new(subject, reference);
    let playing = runs
        .iter_mut()
        .map(|played| Run {
            played,
            look: true,
            follow: false,
        })
        .collect();
    let seen = play(subject, Some(&looking), playing)
        .into_iter()
        .map(|shown| shown.seen)
        .collect();
    judge(&looking, runs, seen)
}

/// The seams of `runs` from what each run's frames showed.
pub fn judge(
    looking: &Looking<'_>,
    runs: &[Played],
    seen: Vec<Seen>,
) -> (SeamsCheck, Vec<Finding>) {
    let subject = looking.subject;
    let (unit, scale) = (looking.unit, looking.scale);
    // What the rest pose already shows is told once, at rest; a frame
    // tells it again only where it has opened further.
    let tuning = &subject.tuning;
    let at_rest = &looking.at_rest;
    let opened_further = |found: &Found| {
        at_rest.iter().all(|r| {
            !(r.was.0.cmple(found.was.1).all() && found.was.0.cmple(r.was.1).all())
                || found.area > r.area * tuning.seam_grown
        })
    };
    let mut merged: Vec<(usize, Merged)> = Vec::new();
    let mut checked = Vec::new();
    for (run, (played, frames)) in runs.iter().zip(seen).enumerate() {
        checked.push(CheckedRun {
            source: played.source(),
            frames: played.own_len(),
        });
        let (near, seam) = (SAME_PLACE * unit, SAME_SEAM * unit);
        let posed = matches!(played, Played::Poses(_));
        for (frame, found) in frames {
            // The first standard pose is rest itself.
            let rest_pose = posed && frame == 0;
            for found in found {
                if !(rest_pose || opened_further(&found)) {
                    continue;
                }
                let Some(level) = level_of(subject, &found, unit) else {
                    continue;
                };
                let same = merged.iter_mut().find(|(r, m)| {
                    let near = if pair(&m.found) == pair(&found) {
                        seam
                    } else {
                        near
                    };
                    *r == run
                        && m.found.kind == found.kind
                        && m.level == level
                        && m.was.0.cmple(found.was.1 + near).all()
                        && found.was.0.cmple(m.was.1 + near).all()
                });
                match same {
                    Some((_, m)) => m.add(frame, &found),
                    None => merged.push((
                        run,
                        Merged {
                            was: found.was,
                            found,
                            level,
                            frame,
                            first: frame,
                            last: frame,
                        },
                    )),
                }
            }
        }
    }
    let findings: Vec<Finding> = merged
        .into_iter()
        .map(|(run, m)| m.finding(subject, run))
        .collect();
    let findings = ordered(findings);
    let count = |kind| findings.iter().filter(|f| f.kind == kind).count() as u32;
    let mut check = SeamsCheck {
        level: worst(findings.iter().map(|f| f.level)),
        gaps: count(CheckProblemKind::Gap),
        tears: count(CheckProblemKind::Tear),
        detached: count(CheckProblemKind::Detached),
        runs: checked,
        scale,
        problems: Vec::new(),
    };
    let findings: Vec<Finding> = findings.into_iter().take(MAX_PROBLEMS).collect();
    check.problems = findings.iter().map(|f| super::told(f, runs)).collect();
    (check, findings)
}

/// The two parts most involved in `found`, the lesser first.
fn pair(found: &Found) -> (Option<u32>, Option<u32>) {
    let (a, b) = (found.parts.first().copied(), found.parts.get(1).copied());
    (a.min(b), a.max(b))
}

/// How plain `found` is, or `None` for a seam the tuning does not tell.
fn level_of(subject: &Subject, found: &Found, unit: f32) -> Option<CheckLevel> {
    let tuning = &subject.tuning;
    let free = found
        .parts
        .iter()
        .filter(|&&slot| subject.free(slot))
        .count();
    let plain = match found.kind {
        CheckProblemKind::Detached => found.area >= tuning.piece_fail_area * unit * unit,
        _ if free > 0 => {
            let free_tear = found.kind == CheckProblemKind::Tear
                && free == found.parts.len()
                && found.length >= tuning.free_least_length * unit
                && found.area >= tuning.free_least_area * unit * unit;
            if !free_tear {
                return None;
            }
            false
        }
        _ => {
            found.width >= tuning.seam_fail_width * unit
                && found.area >= tuning.seam_fail_area * unit * unit
                && found.length >= found.width
                && !arm_off(subject, found)
        }
    };
    Some(if plain {
        CheckLevel::Fail
    } else {
        CheckLevel::Warn
    })
}

/// Whether `found` lies between an arm and what its shoulder does not
/// carry. An arm moving off the torso or legs it hung beside shows the
/// background between them, as any drawing of an arm held out does, so it
/// warns: whether the edge it bares was drawn is for a person to judge.
/// Legs share a garment at the crotch, and a crack between them fails.
fn arm_off(subject: &Subject, found: &Found) -> bool {
    let arms: Vec<Option<u8>> = found.parts.iter().map(|&slot| subject.arm(slot)).collect();
    arms.iter()
        .flatten()
        .any(|&arm| arms.iter().any(|other| *other != Some(arm)))
}

/// One problem over the frames it shows in.
struct Merged {
    /// Where it is biggest.
    found: Found,
    level: CheckLevel,
    /// Where it was at rest in any frame.
    was: (Vec2, Vec2),
    frame: u32,
    first: u32,
    last: u32,
}

impl Merged {
    fn add(&mut self, frame: u32, found: &Found) {
        self.first = self.first.min(frame);
        self.last = self.last.max(frame);
        self.was = (self.was.0.min(found.was.0), self.was.1.max(found.was.1));
        if found.area > self.found.area {
            self.found = found.clone();
            self.frame = frame;
        }
    }

    fn finding(self, subject: &Subject, run: usize) -> Finding {
        let found = &self.found;
        let names = subject.names(&found.parts);
        let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
        let line = match found.kind {
            CheckProblemKind::Tear => format!(
                "tear between {}, {:.0} long and {:.1} wide",
                quoted.join(" and "),
                found.length,
                found.width
            ),
            CheckProblemKind::Detached => format!(
                "a piece of {} cut off, {:.0} across",
                quoted.join(", "),
                found.length
            ),
            _ => format!(
                "gap{} {:.0} long and {:.1} wide",
                if quoted.is_empty() {
                    String::new()
                } else {
                    format!(" beside {}", quoted.join(", "))
                },
                found.length,
                found.width
            ),
        };
        Finding {
            kind: found.kind,
            level: self.level,
            line,
            parts: names,
            min: found.min,
            max: found.max,
            size: found.area,
            at: Some((run, self.frame)),
            first: self.first,
            last: self.last,
        }
    }
}

/// Labels `on`'s pixels by 8-connected piece; the sizes by label.
fn label(on: &[bool], raster: Raster) -> (Vec<u32>, Vec<u32>) {
    let runs = Runs::of(on, raster, true);
    let mut piece = vec![NONE; on.len()];
    // Numbered as a fill in reading order would number them: by the first
    // pixel of each.
    let mut ids = vec![NONE; runs.spans.len()];
    let mut sizes = Vec::new();
    for (at, &(row, from, to)) in runs.spans.iter().enumerate() {
        let root = runs.root(at);
        if ids[root] == NONE {
            ids[root] = sizes.len() as u32;
            sizes.push(0);
        }
        let id = ids[root];
        sizes[id as usize] += (to - from) as u32;
        piece[row * raster.width + from..row * raster.width + to].fill(id);
    }
    (piece, sizes)
}

/// Background the frame's edge reaches, 4-connected.
fn outside(solid: &[bool], raster: Raster) -> Vec<bool> {
    let (w, h) = (raster.width, raster.height);
    let background: Vec<bool> = solid.iter().map(|&s| !s).collect();
    let runs = Runs::of(&background, raster, false);
    let mut reached = vec![false; runs.spans.len()];
    for (at, &(row, from, to)) in runs.spans.iter().enumerate() {
        if row == 0 || row + 1 == h || from == 0 || to == w {
            reached[runs.root(at)] = true;
        }
    }
    let mut out = vec![false; solid.len()];
    for (at, &(row, from, to)) in runs.spans.iter().enumerate() {
        if reached[runs.root(at)] {
            out[row * w + from..row * w + to].fill(true);
        }
    }
    out
}

/// The runs of `on` row by row, and which touch: across a corner too
/// where `corners`.
struct Runs {
    /// Row, first column and the column past the last, in reading order.
    spans: Vec<(usize, usize, usize)>,
    /// Each run's parent towards the root of its piece, rooted at its
    /// first run.
    parent: Vec<std::cell::Cell<usize>>,
}

impl Runs {
    fn of(on: &[bool], raster: Raster, corners: bool) -> Self {
        let (w, h) = (raster.width, raster.height);
        let mut spans = Vec::new();
        let mut parent: Vec<std::cell::Cell<usize>> = Vec::new();
        // The runs of the row above, by index.
        let mut above = 0..0;
        for row in 0..h {
            let line = &on[row * w..row * w + w];
            let first = spans.len();
            let mut col = 0;
            while col < w {
                if !line[col] {
                    col += 1;
                    continue;
                }
                let from = col;
                while col < w && line[col] {
                    col += 1;
                }
                let at = spans.len();
                spans.push((row, from, col));
                parent.push(std::cell::Cell::new(at));
                let reach = usize::from(corners);
                for up in above.clone() {
                    let (_, a, b) = spans[up];
                    if a < col + reach && from < b + reach {
                        union(&parent, up, at);
                    }
                }
            }
            above = first..spans.len();
        }
        Self { spans, parent }
    }

    fn root(&self, at: usize) -> usize {
        find_root(&self.parent, at)
    }
}

fn find_root(parent: &[std::cell::Cell<usize>], mut at: usize) -> usize {
    while parent[at].get() != at {
        let up = parent[parent[at].get()].get();
        parent[at].set(up);
        at = up;
    }
    at
}

/// Joins the pieces of runs `a` and `b`, rooted at the earlier.
fn union(parent: &[std::cell::Cell<usize>], a: usize, b: usize) {
    let (a, b) = (find_root(parent, a), find_root(parent, b));
    if a != b {
        let (first, last) = (a.min(b), a.max(b));
        parent[last].set(first);
    }
}

/// The shortest straight run of background through a pixel with paint at
/// both ends: its length in pixels and the paint at either end.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    len: f32,
    a: u32,
    b: u32,
}

/// Each background pixel's [`Crossing`], across, down and both diagonals,
/// of runs no longer than `reach` pixels.
fn crossings(solid: &[bool], raster: Raster, reach: f32) -> Vec<Crossing> {
    let (w, h) = (raster.width as isize, raster.height as isize);
    let mut best = vec![
        Crossing {
            len: f32::INFINITY,
            a: 0,
            b: 0,
        };
        solid.len()
    ];
    let diagonal = std::f32::consts::SQRT_2;
    for (dx, dy, step) in [
        (1isize, 0isize, 1.0f32),
        (0, 1, 1.0),
        (1, 1, diagonal),
        (1, -1, diagonal),
    ] {
        // Each line starts where the pixel before it is off the frame.
        let starts: Vec<(isize, isize)> = match (dx, dy) {
            (1, 0) => (0..h).map(|y| (0, y)).collect(),
            (0, 1) => (0..w).map(|x| (x, 0)).collect(),
            _ => {
                let edge = if dy < 0 { h - 1 } else { 0 };
                (0..h)
                    .map(|y| (0, y))
                    .chain((1..w).map(|x| (x, edge)))
                    .collect()
            }
        };
        let stride = dy * w + dx;
        for (mut x, mut y) in starts {
            let mut last: Option<usize> = None;
            // The background run since the last solid pixel, by count.
            let mut run = 0usize;
            while x >= 0 && y >= 0 && x < w && y < h {
                let at = (y * w + x) as usize;
                if solid[at] {
                    let len = run as f32 * step;
                    if let Some(from) = last
                        && run > 0
                        && len <= reach
                    {
                        let mut p = from as isize;
                        for _ in 0..run {
                            p += stride;
                            let p = p as usize;
                            if len < best[p].len {
                                best[p] = Crossing {
                                    len,
                                    a: from as u32,
                                    b: at as u32,
                                };
                            }
                        }
                    }
                    run = 0;
                    last = Some(at);
                } else {
                    run += 1;
                }
                x += dx;
                y += dy;
            }
        }
    }
    best
}

/// What one background pixel inside the figure is, carried back to rest.
#[derive(Debug, Clone, Copy)]
struct Opened {
    /// Node slots of the paint either side, the lesser first.
    pair: (u32, u32),
    /// Both sides are parts whose paint met at rest.
    joined: bool,
    enclosed: bool,
    /// World units.
    width: f32,
    /// How plainly the background shows through, 0..=1.
    clear: f32,
    /// Where it was at rest.
    was: Vec2,
}

/// The gaps, tears and detached pieces `coverage` shows, against where the
/// drawing had paint and how the figure lay at rest.
pub fn find(
    coverage: &Coverage,
    reference: &Reference,
    rest: &Rest,
    unit: f32,
    tuning: &Tuning,
) -> Vec<Found> {
    let raster = coverage.raster;
    let scale = raster.scale;
    let n = raster.len();
    let alpha = coverage.alpha();
    let solid: Vec<bool> = alpha.iter().map(|&a| a >= OPAQUE).collect();
    let out = outside(&solid, raster);
    let best = crossings(&solid, raster, REACH * unit * scale);
    let owner = coverage.owner();
    let places = coverage.rest();
    let w = raster.width;
    let xy = |i: usize| Vec2::new((i % w) as f32, (i / w) as f32);
    let join = (JOIN * unit).max(2.0 / scale);

    let mut opened: Vec<Option<Opened>> = vec![None; n];
    for i in 0..n {
        let crossing = best[i];
        if solid[i] || !crossing.len.is_finite() {
            continue;
        }
        let enclosed = !out[i];
        if !(enclosed || crossing.len <= NARROW * unit * scale) {
            continue;
        }
        let (a, b) = (crossing.a as usize, crossing.b as usize);
        let (oa, ob) = (owner[a], owner[b]);
        let (ra, rb) = (places[a], places[b]);
        if ra.is_nan() || rb.is_nan() {
            continue;
        }
        // A crack opening beside paint a part in front hid at rest is a limb
        // moving off what it covered, which no drawing paints; a hole with
        // paint all round it is never drawn so.
        let in_sight = rest.in_sight(oa, ra) && rest.in_sight(ob, rb);
        let joined = oa != ob && in_sight && ra.distance(rb) <= join;
        let t = xy(i).distance(xy(a)) / xy(a).distance(xy(b)).max(1.0);
        let was = ra.lerp(rb, t);
        // A hole between two parts counts where they lay close at rest: one
        // that was as wide then was a space something else filled, which
        // moving off it may rightly show. A hole inside one part counts
        // where its own paint was, or where it stayed and what covered it
        // moved off; one it carried off its cover is a space between its
        // strands.
        let parted = enclosed
            && if oa == ob {
                rest.in_sight(oa, was) || centre_of(raster, i).distance(was) <= crossing.len / scale
            } else {
                ra.distance(rb) <= (OPENED * crossing.len / scale).max(join)
            };
        if !(joined || parted) {
            continue;
        }
        let contrast = reference.contrast(was);
        if contrast <= 0.0 {
            continue;
        }
        opened[i] = Some(Opened {
            pair: (oa.min(ob), oa.max(ob)),
            joined,
            enclosed,
            width: crossing.len / scale,
            clear: (1.0 - alpha[i]) * contrast,
            was,
        });
    }

    let mut found = Vec::new();
    let marked: Vec<bool> = opened.iter().map(Option::is_some).collect();
    let (piece, sizes) = label(&marked, raster);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); sizes.len()];
    for (i, &p) in piece.iter().enumerate() {
        if p != NONE {
            members[p as usize].push(i);
        }
    }
    for pixels in members {
        let count = pixels.len() as f32;
        let clear: f32 = pixels
            .iter()
            .filter_map(|&i| opened[i])
            .map(|o| o.clear)
            .sum();
        // As much as shows: a faint seam counts for less than a white one.
        let area = clear / (scale * scale);
        if area < tuning.seam_least_area * unit * unit {
            continue;
        }
        let (mut enclosed, mut joined, mut width_sum, mut widest) =
            (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut pairs: HashMap<(u32, u32), usize> = HashMap::new();
        let (mut was_min, mut was_max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for &i in &pixels {
            let Some(o) = opened[i] else { continue };
            was_min = was_min.min(o.was);
            was_max = was_max.max(o.was);
            enclosed += f32::from(u8::from(o.enclosed));
            joined += f32::from(u8::from(o.joined));
            width_sum += o.width;
            widest = widest.max(o.width);
            *pairs.entry(o.pair).or_default() += 1;
        }
        let width = (width_sum / count).max(1.0 / scale);
        let length = count / (scale * scale) / width;
        if enclosed < count * 0.5 && length < tuning.seam_least_length * unit {
            continue;
        }
        let (min, max) = bounds(&pixels, raster);
        let mut pairs: Vec<((u32, u32), usize)> = pairs.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let (kind, parts) = if joined >= count * 0.5 {
            let (a, b) = pairs[0].0;
            (CheckProblemKind::Tear, vec![a, b])
        } else {
            let mut parts = Vec::new();
            for &((a, b), _) in &pairs {
                for part in [a, b] {
                    if part != NO_PART && !parts.contains(&part) {
                        parts.push(part);
                    }
                }
            }
            parts.truncate(3);
            (CheckProblemKind::Gap, parts)
        };
        found.push(Found {
            kind,
            parts,
            min,
            max,
            was: (was_min, was_max),
            area,
            width: widest,
            length,
        });
    }
    found.extend(detached(coverage, rest, unit, tuning));
    found
}

/// Pieces of the figure cut off from the piece they were part of at rest.
fn detached(coverage: &Coverage, rest: &Rest, unit: f32, tuning: &Tuning) -> Vec<Found> {
    let raster = coverage.raster;
    let scale = raster.scale;
    let (piece, sizes) = label(&joined(coverage), raster);
    let Some(main) = sizes.iter().copied().max() else {
        return Vec::new();
    };
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); sizes.len()];
    for (i, &p) in piece.iter().enumerate() {
        if p != NONE && sizes[p as usize] * 4 < main {
            members[p as usize].push(i);
        }
    }
    let mut found = Vec::new();
    for pixels in members {
        let area = pixels.len() as f32 / (scale * scale);
        if area < tuning.piece_least_area * unit * unit {
            continue;
        }
        let (mut known, mut cut_off) = (0usize, 0usize);
        let mut owners: HashMap<u32, usize> = HashMap::new();
        let (mut was_min, mut was_max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for &i in &pixels {
            let at = coverage.rest()[i];
            let owner = coverage.owner()[i];
            if owner != NO_PART {
                *owners.entry(owner).or_default() += 1;
            }
            if at.is_nan() {
                continue;
            }
            known += 1;
            was_min = was_min.min(at);
            was_max = was_max.max(at);
            // Its paint was part of a piece far bigger than it is now.
            cut_off += usize::from(rest.area_at(at) > area * 4.0);
        }
        if known == 0 || cut_off * 2 < known {
            continue;
        }
        let mut owners: Vec<(u32, usize)> = owners.into_iter().collect();
        owners.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let (min, max) = bounds(&pixels, raster);
        found.push(Found {
            kind: CheckProblemKind::Detached,
            parts: owners.into_iter().take(3).map(|(o, _)| o).collect(),
            min,
            max,
            was: (was_min, was_max),
            area,
            width: (max - min).min_element(),
            length: (max - min).max_element(),
        });
    }
    found
}

/// Pixels that hold paint together: a faint seam that shows does not cut
/// one piece from another.
fn joined(coverage: &Coverage) -> Vec<bool> {
    coverage.alpha().iter().map(|&a| a > JOINED).collect()
}

/// The world box of `pixels`.
fn bounds(pixels: &[usize], raster: Raster) -> (Vec2, Vec2) {
    let w = raster.width;
    let (mut c0, mut c1, mut r0, mut r1) = (usize::MAX, 0, usize::MAX, 0);
    for &i in pixels {
        let (c, r) = (i % w, i / w);
        c0 = c0.min(c);
        c1 = c1.max(c);
        r0 = r0.min(r);
        r1 = r1.max(r);
    }
    raster.world_box((c0, c1), (r0, r1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_and_a_crack_are_found_and_open_background_is_not() {
        let raster = Raster::over(Vec2::ZERO, Vec2::new(8.0, 6.0), 1.0);
        #[rustfmt::skip]
        let solid: Vec<bool> = [
            "........",
            ".######.",
            ".#..#.#.",
            ".######.",
            ".#.#.##.",
            "........",
        ]
        .iter()
        .flat_map(|row| row.chars().map(|c| c == '#'))
        .collect();
        let out = outside(&solid, raster);
        let holes: Vec<usize> = (0..solid.len()).filter(|&i| !solid[i] && !out[i]).collect();
        assert_eq!(holes, [18, 19, 21]);
        let best = crossings(&solid, raster, 10.0);
        assert_eq!(best[18].len, 1.0, "down across the two-wide hole");
        assert_eq!((best[18].a, best[18].b), (10, 26));
        assert_eq!((best[21].a, best[21].b), (20, 22), "across first");
        // Open below: bounded at the sides only.
        assert_eq!(best[34].len, 1.0);
        assert!(best[0].len.is_infinite(), "the frame's corner");
        let (piece, sizes) = label(&solid, raster);
        assert_eq!(sizes, [19]);
        assert_eq!(piece[9], 0);
    }

    fn grid(rows: &[&str]) -> (Vec<bool>, Raster) {
        let size = Vec2::new(rows[0].len() as f32, rows.len() as f32);
        let on = rows
            .iter()
            .flat_map(|row| row.chars().map(|c| c == '#'))
            .collect();
        (on, Raster::over(Vec2::ZERO, size, 1.0))
    }

    #[test]
    fn paint_joins_across_corners_and_background_does_not() {
        #[rustfmt::skip]
        let (on, raster) = grid(&[
            "#..#",
            ".#.#",
            "....",
            "##..",
        ]);
        let (piece, sizes) = label(&on, raster);
        assert_eq!(sizes, [2, 2, 2], "numbered by first pixel");
        assert_eq!((piece[0], piece[5], piece[3], piece[12]), (0, 0, 1, 2));
        #[rustfmt::skip]
        let (solid, raster) = grid(&[
            "..#..",
            ".#.#.",
            "#...#",
            ".#.#.",
            "..#..",
        ]);
        let out = outside(&solid, raster);
        let held: Vec<usize> = (0..solid.len()).filter(|&i| !solid[i] && !out[i]).collect();
        assert_eq!(held, [7, 11, 12, 13, 17]);
    }

    #[test]
    fn frames_held_still_are_skipped_but_not_the_ends_or_keys() {
        let at = |x: f32| {
            let point = Vec2::new(x, 0.0);
            vec![PartPoints {
                slot: 0,
                points: vec![point],
                min: point,
                max: point,
            }]
        };
        let mut picking = Picking {
            step: 2,
            own: 9,
            keys: vec![5],
            moved: 1.0,
            last: None,
        };
        let looked: Vec<u32> = (0..12)
            .filter(|&frame| {
                let x = if frame < 6 { 0.0 } else { frame as f32 };
                picking.candidate(frame) && picking.take(frame, &at(x))
            })
            .collect();
        assert_eq!(looked, [0, 5, 6, 8]);
    }
}
