//! Fits the back hair to what hides it. Behind a jaw, an ear or a lock it is
//! often painted only up to that outline, and the pieces would part over the
//! background as they turn at different depths. Along the figure's own
//! outline it is often a copy of the locks before it, and would show beside
//! them as a second edge. Behind the body it can be hair that the drawing
//! does not have.

use std::collections::VecDeque;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::{HairPiece, Layer, Rect, Stack, onto};
use crate::grid::{Grid, Mask};
use crate::layers::{Blend, MAX_SIDE};
use crate::ops::color::luma;
use crate::ops::filter::Edge;
use crate::ops::math::{linspace, percentile_f32, smoothstep};
use crate::ops::morph::{dilate, square};
use crate::ops::{par, sample};

/// Cells across a face radius in the maps of what hides what. The lengths
/// below are in face radii.
const CELLS: f64 = 40.0;
/// How far hair and skin slide apart on the widest turn.
const SLIDE: f64 = 0.5;
/// How far hidden hair keeps inside the figure's outline. Any closer and it
/// would show beyond the locks that hide it.
const INSET: f64 = 0.2;
/// The least depth inside the outline for any of it.
const THIN: f64 = 0.1;
/// Slits between strands up to twice this wide do not count as the outline.
const SLIT: f64 = 0.12;
/// How much of its own hidden root a lock in view keeps.
const ROOT: f64 = 0.15;
/// How far hair in view goes on behind the body. Any more would show past
/// its own tips once the head tilts away.
const LAP: f64 = 0.08;
/// The same for the locks of long hair, which come out again below.
const LAP_LONG: f64 = 0.4;

pub fn fit(stack: &mut Stack, a: &Anchors) {
    let Some(index) = stack.position("back hair") else {
        return;
    };
    let Some(back) = widened(&stack.layers[index], stack.world, a).filter(plain) else {
        return;
    };
    let maps = Maps::read(stack, index, &back, a);
    let long = rests_on_body(stack, a);
    let hem = if long { f64::INFINITY } else { maps.hem(a) };
    let (under_head, under_body) = par::join(|| maps.under_head(a, hem), || maps.under_body(long));
    let added = under_head.zip(&under_body, |a, b| a.max(*b));
    let kept = maps.kept(a, hem);
    let tones = tones(stack, index, &back, &maps);
    let (image, removed) = painted(stack, index, &back, &maps, &added, &kept, tones.as_ref());
    if let Some(removed) = removed {
        hand_over(stack, index, &back, &removed);
    }
    if let Some(image) = image {
        stack.layers[index] = Layer {
            alpha: image.alpha_unit(),
            image,
            ..back
        };
    }
}

/// Whether hair in view reaches so far below the shoulders that it rests on
/// the body, instead of hanging clear of it.
pub fn rests_on_body(stack: &Stack, a: &Anchors) -> bool {
    let hair = |layer: &&Layer| HairPiece::of(layer).is_some();
    let layers = || stack.layers.iter().filter(|layer| layer.opacity > 0.0);
    let ends = layers()
        .filter(hair)
        .flat_map(|layer| [layer.place[0], layer.place[0] + layer.place[2]]);
    let (x0, x1) = ends.fold((f64::INFINITY, f64::NEG_INFINITY), |(x0, x1), x| {
        (x0.min(x), x1.max(x))
    });
    let across = linspace(x0, x1, 256);
    [0.5, 0.6, 0.7].iter().any(|low| {
        let y = a.shoulder_y + low * a.face.h();
        across.iter().any(|&x| {
            let shown = layers().filter(|layer| layer.sample(dvec2(x, y)) > 0.5);
            shown
                .max_by_key(|layer| layer.rank)
                .is_some_and(|l| hair(&l))
        })
    })
}

fn plain(layer: &Layer) -> bool {
    layer.opacity == 1.0 && layer.blend == Blend::Normal && layer.masks.is_empty()
}

fn hair_in_front(layer: &Layer) -> bool {
    HairPiece::of(layer).is_some_and(HairPiece::front)
}

/// The skin that turns with the head, and the neck under it.
fn of_head(layer: &Layer) -> bool {
    matches!(layer.tag.as_str(), "face" | "ears" | "neck") || layer.tag.starts_with("ears-")
}

/// The solid layers painted over the back hair.
fn over(stack: &Stack, index: usize) -> impl Iterator<Item = &Layer> {
    let rank = stack.layers[index].rank;
    stack
        .layers
        .iter()
        .filter(move |layer| layer.rank > rank && plain(layer))
}

/// The back hair on a frame that also spans the head and the neck.
fn widened(back: &Layer, world: DVec2, a: &Anchors) -> Option<Layer> {
    let scale = back.texels_per_unit();
    let corners = [a.eye_y - 0.5 * a.ry, a.chin_y + 1.1 * a.rx]
        .map(|y| [-1.6, 1.6].map(|side| a.roll.to_canvas(dvec2(a.axis + side * a.rx, y))));
    let head = Rect::of(corners.as_flattened());
    let more = |missing: f64, scale: f64| (missing.max(0.0) * scale).ceil() as usize;
    let [x, y, w, h] = back.place;
    let left = more(x - head.x0.max(0.0), scale.x);
    let top = more(y - head.y0.max(0.0), scale.y);
    let right = more(head.x1.min(world.x) - x - w, scale.x);
    let bottom = more(head.y1.min(world.y) - y - h, scale.y);
    let image = back.image.pad(top, bottom, left, right, [0; 4]);
    (image.h().max(image.w()) <= MAX_SIDE).then(|| Layer {
        place: [
            x - left as f64 / scale.x,
            y - top as f64 / scale.y,
            image.w() as f64 / scale.x,
            image.h() as f64 / scale.y,
        ],
        alpha: image.alpha_unit(),
        image,
        ..back.clone()
    })
}

/// What hides the back hair where, on a coarse grid over its frame.
struct Maps {
    origin: DVec2,
    scale: f64,
    back: Mask,
    hair: Mask,
    head: Mask,
    body: Mask,
    /// How deep inside the figure's outline each cell lies, in cells.
    depth: Grid<f64>,
}

impl Maps {
    fn read(stack: &Stack, index: usize, back: &Layer, a: &Anchors) -> Self {
        let [x, y, w, h] = back.place;
        let (origin, scale) = (dvec2(x, y), CELLS / a.rx);
        let shape = (
            ((h * scale).ceil() as usize).max(1),
            ((w * scale).ceil() as usize).max(1),
        );
        let solid = |layer: &Layer| {
            Mask::from_fn(shape.0, shape.1, |y, x| {
                layer.sample(origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) / scale) > 0.5
            })
        };
        let layers: Vec<_> = over(stack, index).collect();
        let masks = par::map(&layers, |layer| solid(layer));
        let merged = |fits: &dyn Fn(&Layer) -> bool| {
            let mut out = Mask::new(shape.0, shape.1, false);
            for (_, mask) in layers.iter().zip(&masks).filter(|(layer, _)| fits(layer)) {
                out = out.or(mask);
            }
            out
        };
        let hair = merged(&hair_in_front);
        let head = merged(&of_head);
        let body = merged(&|l| !hair_in_front(l) && !of_head(l) && l.tag != "headwear");
        let back = solid(back);
        let open = hair.or(&head).or(&body).or(&back).not();
        let depth = if open.any() {
            let slit = SLIT * CELLS;
            let near = sample::distance(&open).map(|&far| far <= slit);
            sample::distance(&near).map(|&deep| (deep - slit).max(0.0))
        } else {
            Grid::new(shape.0, shape.1, f64::INFINITY)
        };
        Self {
            origin,
            scale,
            back,
            hair,
            head,
            body,
            depth,
        }
    }

    fn at(&self, map: &Grid<f64>, p: DVec2) -> f64 {
        let cell = (p - self.origin) * self.scale - 0.5;
        sample::at(map, cell.y, cell.x, Edge::Nearest)
    }

    // Hair ends in a clean edge, so the paint does too.
    fn inside(&self, at: (usize, usize)) -> f64 {
        smoothstep((self.depth[at] / CELLS - INSET) / 0.05 + 0.5)
    }

    /// The middle of a cell, aligned to the head's tilt.
    fn aligned(&self, a: &Anchors, (y, x): (usize, usize)) -> DVec2 {
        let p = dvec2(x as f64 + 0.5, y as f64 + 0.5) / self.scale;
        a.roll.to_aligned(self.origin + p)
    }

    /// The row where the hair in view ends beside the neck. Short hair goes
    /// no lower behind it.
    fn hem(&self, a: &Anchors) -> f64 {
        let shown = self.hair.or(&self.in_view(2.0)).points().into_iter();
        let beside = shown
            .map(|at| self.aligned(a, at))
            .filter(|p| (p.x - a.axis).abs() < 1.3 * a.rx);
        beside.map(|p| p.y).fold(a.chin_y, f64::max)
    }

    /// The back hair nothing hides, where it comes out at least `out` cells.
    fn in_view(&self, out: f64) -> Mask {
        let cover = self.hair.or(&self.head).or(&self.body);
        let far = sample::distance(&cover.not());
        let shown = self.back.and_not(&cover);
        // The rim of a copy also shows, but never strays from the original.
        let locks = far.map(|&far| far >= out).and(&shown);
        dilate(&locks, &square(3), out as usize + 1).and(&shown)
    }

    /// The cells where only the body hides the back hair.
    fn behind(&self) -> Mask {
        self.body.and_not(&self.hair.or(&self.head))
    }

    /// Where to paint more back hair behind the body, if the hair in view
    /// stops at its edge.
    fn under_body(&self, long: bool) -> Grid<f64> {
        let behind = self.behind();
        let (h, w) = behind.shape();
        let shown = self.in_view(2.0);
        let seam = dilate(&shown, &square(3), 1).and(&behind);
        let goes_on = seam.and(&self.back).points().len();
        if 2 * goes_on >= seam.points().len() {
            return Grid::new(h, w, 0.0);
        }
        let tips = shown.points().last().map_or(0.0, |&(y, _)| y as f64);
        let hair = sample::distance(&self.hair.or(&shown).not());
        let [from_tips, from_locks] =
            [shown, self.in_view(4.0)].map(|from| through(&behind, &from));
        Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if !behind[at] {
                return 0.0;
            }
            let near = |far: f64, lap: f64| smoothstep((lap - far / CELLS) / 0.04);
            let above = smoothstep((tips - y as f64) / (0.4 * CELLS));
            let lock = if long {
                near(from_locks[at], LAP_LONG) * above
            } else {
                0.0
            };
            // Not nearer to the background than to the hair.
            let known = smoothstep((self.depth[at] - hair[at]) / (0.1 * CELLS) + 0.5);
            near(from_tips[at], LAP).max(lock) * known
        })
    }

    /// Where to paint more back hair under the edges of hair and skin, as
    /// far as the two slide apart.
    fn under_head(&self, a: &Anchors, hem: f64) -> Grid<f64> {
        let skin = self.head.or(&self.body);
        let hidden = self.hair.or(&self.head);
        let (h, w) = hidden.shape();
        let locks = dilate(&self.hair.and_not(&skin), &square(3), 1);
        let starts = self.back.or(&skin.and_not(&self.hair).and(&locks));
        let along = through(&hidden, &starts);
        let (hair, skin) = par::join(|| sample::distance(&self.hair), || sample::distance(&skin));
        let [top, bottom] = [a.eye_y - 0.5 * a.ry, a.chin_y + 1.1 * a.rx];
        Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if !hidden[at] {
                return 0.0;
            }
            let height = self.aligned(a, at).y;
            let ends = ((height - top) / 0.3).min((bottom - height) / 0.5) / a.rx;
            let away = hair[at].max(skin[at]).max(along[at]) / (SLIDE * CELLS);
            // A thin lock hides hair as far as its middle.
            let deep = self.depth[at] / CELLS;
            let half =
                smoothstep((deep - along[at] / CELLS) / 0.05) * smoothstep((deep - THIN) / 0.05);
            let above = smoothstep((hem - height) / (0.05 * a.rx));
            smoothstep((1.0 - away) / 0.15) * self.inside(at).max(half) * smoothstep(ends) * above
        })
    }

    /// How much of the back hair to keep. Hidden along the figure's outline
    /// it only repeats what hides it.
    fn kept(&self, a: &Anchors, hem: f64) -> Grid<f64> {
        let long = hem.is_infinite();
        let locks = self.in_view(2.0);
        let (h, w) = locks.shape();
        let from = if locks.any() {
            sample::distance(&locks.not())
        } else {
            Grid::new(h, w, f64::INFINITY)
        };
        let behind = self.behind();
        Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            // Long hair swings out from behind the body.
            if behind[at] && long {
                return 1.0;
            }
            let root = 1.0 - smoothstep(from[at] / (ROOT * CELLS) - 1.0);
            let above = smoothstep((hem - self.aligned(a, at).y) / (0.05 * a.rx));
            let copy = if behind[at] {
                0.0
            } else {
                self.inside(at) * above
            };
            root.max(copy)
        })
    }
}

/// How far each cell of `within` lies from `starts` without leaving it.
fn through(within: &Mask, starts: &Mask) -> Grid<f64> {
    let (h, w) = within.shape();
    let mut far = Grid::new(h, w, f64::INFINITY);
    let mut open: VecDeque<_> = starts.points().into();
    for &at in &open {
        far[at] = 0.0;
    }
    while let Some(at) = open.pop_front() {
        let around = |v: usize, n: usize| v.saturating_sub(1)..(v + 2).min(n);
        for y in around(at.0, h) {
            for x in around(at.1, w) {
                let step = if y == at.0 || x == at.1 { 1.0 } else { 1.41 };
                if within[(y, x)] && far[at] + step < far[(y, x)] {
                    far[(y, x)] = far[at] + step;
                    open.push_back((y, x));
                }
            }
        }
    }
    far
}

/// The back hair with more paint where `added` says and less where `kept`
/// does not, and the paint taken off, in premultiplied colour.
#[expect(clippy::type_complexity, reason = "either half can stay as it was")]
fn painted(
    stack: &Stack,
    index: usize,
    back: &Layer,
    maps: &Maps,
    added: &Grid<f64>,
    kept: &Grid<f64>,
    tones: Option<&Grid<[f64; 3]>>,
) -> (Option<Grid<[u8; 4]>>, Option<Grid<[f32; 4]>>) {
    let (h, w) = back.image.shape();
    let covers: Vec<_> = over(stack, index).filter(|l| l.tag != "headwear").collect();
    let (mut grew, mut shrank) = (false, false);
    let mut image = back.image.clone();
    let mut removed = Grid::new(h, w, [0.0f32; 4]);
    let rows: Vec<usize> = (0..h).collect();
    let rows = par::map(&rows, |&y| {
        let mut row = back.image.row(y).to_vec();
        let mut lost = vec![[0.0f32; 4]; w];
        for (x, (pixel, lost)) in row.iter_mut().zip(&mut lost).enumerate() {
            let p = back.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            if pixel[3] > 0 {
                let own = f64::from(pixel[3]) / 255.0;
                let gone = own * (1.0 - maps.at(kept, p));
                if gone * 255.0 >= 0.5 {
                    let [r, g, b, _] = pixel.map(|v| f64::from(v) * gone);
                    *lost = [r, g, b, gone].map(|v| v as f32);
                    pixel[3] = ((own - gone) * 255.0).round() as u8;
                }
            }
            let Some(tones) = tones else { continue };
            let share = maps.at(added, p);
            if share * 255.0 < 0.5 || pixel[3] == 255 {
                continue;
            }
            let bare: f64 = covers.iter().map(|l| 1.0 - l.sample(p)).product();
            let own = f64::from(pixel[3]) / 255.0;
            let under = (1.0 - own) * share * smoothstep((0.04 - bare) / 0.03);
            if under * 255.0 < 0.5 {
                continue;
            }
            let cell = (p - maps.origin) * maps.scale - 0.5;
            let tone = sample::at_rgb(tones, cell.y, cell.x, Edge::Nearest);
            for (channel, tone) in pixel.iter_mut().zip(tone) {
                let mixed = (own * f64::from(*channel) + under * tone) / (own + under);
                *channel = mixed.round() as u8;
            }
            pixel[3] = ((own + under) * 255.0).round() as u8;
        }
        (row, lost)
    });
    for (y, (row, lost)) in rows.into_iter().enumerate() {
        shrank |= lost.iter().any(|lost| lost[3] > 0.0);
        grew |= row != back.image.row(y);
        image.row_mut(y).copy_from_slice(&row);
        removed.row_mut(y).copy_from_slice(&lost);
    }
    ((grew || shrank).then_some(image), shrank.then_some(removed))
}

/// Gives the paint taken off the back hair to the layer whose soft edge it
/// showed through, so the drawing at rest stays as it was.
fn hand_over(stack: &mut Stack, index: usize, back: &Layer, removed: &Grid<[f32; 4]>) {
    let layers: Vec<_> = over(stack, index)
        .filter(|l| l.tag != "headwear")
        .map(|l| l.rank)
        .collect();
    let given = par::map(&layers, |&rank| {
        let at = stack.layers.iter().position(|l| l.rank == rank)?;
        let layer = &stack.layers[at];
        let paint = onto(removed, back.place, layer.place, layer.image.shape());
        let mut image = layer.image.clone();
        let mut changed = false;
        for (y, x, &[r, g, b, alpha]) in paint.cells() {
            let own = f32::from(layer.image[(y, x)][3]) / 255.0;
            let under = alpha * (1.0 - own);
            if under < 1.5 / 255.0 {
                continue;
            }
            let p = layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            let own_share = f64::from(own);
            let most = |other: &Layer| {
                let share = other.sample(p);
                other.rank == rank || share < own_share || share <= own_share && other.rank < rank
            };
            // Where nothing covers it, a stray rim goes with the hair.
            let bare = own == 0.0 && !hair_in_front(layer);
            if bare || !over(stack, index).filter(|l| l.tag != "headwear").all(most) {
                continue;
            }
            let pixel = &mut image[(y, x)];
            let total = own + under;
            for (channel, new) in pixel.iter_mut().zip([r, g, b]) {
                let mixed = (f32::from(*channel) * own + new * (1.0 - own)) / total;
                *channel = mixed.round().clamp(0.0, 255.0) as u8;
            }
            pixel[3] = (total * 255.0).round() as u8;
            changed = true;
        }
        changed.then_some((at, image))
    });
    for (at, image) in given.into_iter().flatten() {
        stack.layers[at].alpha = image.alpha_unit();
        stack.layers[at].image = image;
    }
}

/// The colour of the hair around each cell, no brighter than hair in shade.
fn tones(stack: &Stack, index: usize, back: &Layer, maps: &Maps) -> Option<Grid<[f64; 3]>> {
    let (h, w) = maps.hair.shape();
    let mut sums = Grid::new(h, w, [0.0; 4]);
    let mut bright = Vec::new();
    let mut gather = |layer: &Layer, wanted: &Mask, sums: &mut Grid<[f64; 4]>| {
        for (y, x, &[r, g, b, alpha]) in layer.image.cells() {
            if alpha < 230 {
                continue;
            }
            let p = layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            let cell = (p - maps.origin) * maps.scale;
            let at = (cell.y as usize, cell.x as usize);
            if cell.min_element() < 0.0 || at.0 >= h || at.1 >= w || !wanted[at] {
                continue;
            }
            bright.push(luma([r, g, b].map(f32::from)));
            for (sum, value) in sums[at].iter_mut().zip([r, g, b, 1]) {
                *sum += f64::from(value);
            }
        }
    };
    gather(back, &maps.back, &mut sums);
    let mut locks = Grid::new(h, w, [0.0; 4]);
    let bare = maps
        .hair
        .and_not(&maps.head.or(&maps.body))
        .and_not(&maps.back);
    let bare = sample::distance(&bare).map(|&deep| deep > 1.0);
    for layer in over(stack, index).filter(|l| hair_in_front(l)) {
        gather(layer, &bare, &mut locks);
    }
    if bright.is_empty() {
        return None;
    }
    let shade = f64::from(percentile_f32(&bright, 30.0));
    sums.zip_apply(&locks, |sum, lock| {
        let light = luma([lock[0], lock[1], lock[2]].map(|v| (v / lock[3].max(1.0)) as f32));
        let dim = (shade / f64::from(light).max(1.0)).min(1.0);
        for (c, sum) in sum.iter_mut().enumerate() {
            *sum += lock[c] * if c < 3 { dim } else { 1.0 };
        }
    });
    Some(spread(&sums))
}

/// The means of the filled cells, stretched smoothly over the empty ones.
fn spread(sums: &Grid<[f64; 4]>) -> Grid<[f64; 3]> {
    let (h, w) = sums.shape();
    let known = sums.map(|sum| sum[3] > 0.0);
    let (_, nearest) = sample::nearest(&known.not());
    let mut tones = Grid::from_fn(h, w, |y, x| {
        let sum = sums[nearest[(y, x)]];
        [0, 1, 2].map(|c| sum[c] / sum[3].max(1.0))
    });
    for _ in 0..60 {
        for y in 0..h {
            for x in 0..w {
                if known[(y, x)] {
                    continue;
                }
                let around = [
                    tones[(y.saturating_sub(1), x)],
                    tones[((y + 1).min(h - 1), x)],
                    tones[(y, x.saturating_sub(1))],
                    tones[(y, (x + 1).min(w - 1))],
                ];
                let own = tones[(y, x)];
                tones[(y, x)] = [0, 1, 2].map(|c| {
                    let mean = around.iter().map(|tone| tone[c]).sum::<f64>() / 4.0;
                    own[c] + 1.6 * (mean - own[c])
                });
            }
        }
    }
    tones.map(|tone| tone.map(|v| v.clamp(0.0, 255.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::frame;

    const REAR: [u8; 4] = [90, 50, 40, 255];
    const LOCK: [u8; 4] = [110, 70, 50, 255];

    /// The portrait with only the back hair and front hair given.
    fn portrait(rear: Layer, front: Layer) -> Stack {
        let mut layers = frame::tests::portrait().layers;
        layers.retain(|layer| HairPiece::of(layer).is_none());
        layers.insert(0, rear);
        layers.push(front);
        Stack::new(dvec2(300.0, 400.0), layers)
    }

    fn fitted(stack: &Stack) -> Stack {
        let mut out = stack.clone();
        fit(&mut out, &frame::measure(stack).unwrap());
        out
    }

    fn at(stack: &Stack, tag: &str, x: f64, y: f64) -> f64 {
        stack.get(tag).unwrap().sample(dvec2(x + 0.5, y + 0.5))
    }

    fn same_at_rest(before: &Stack, after: &Stack) {
        for y in 25..220 {
            for x in 75..225 {
                let p = dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let shown = |stack: &Stack| {
                    let clear = stack.layers.iter().map(|layer| 1.0 - layer.sample(p));
                    1.0 - clear.product::<f64>()
                };
                assert!((shown(before) - shown(after)).abs() < 0.02, "{p}");
            }
        }
    }

    #[test]
    fn a_cropped_nape_extends_under_the_locks_without_filling_a_curl() {
        let paint = Rgba8::from_fn(150, 78, |_, _| REAR);
        let rear = Layer::new("back hair", [111.0, 25.0, 78.0, 150.0], paint);
        let curls = Rgba8::from_fn(150, 140, |y, x| {
            let open = y > 65 && ((40..100).contains(&x) || (19..23).contains(&x));
            if open { [0; 4] } else { LOCK }
        });
        let front = Layer::new("front hair", [80.0, 35.0, 140.0, 150.0], curls);
        let before = portrait(rear, front);
        let after = fitted(&before);
        for x in [106.0, 193.0] {
            assert_eq!(at(&before, "back hair", x, 130.0), 0.0);
            assert_eq!(at(&after, "back hair", x, 130.0), 1.0);
        }
        for x in [92.0, 101.0] {
            assert_eq!(at(&after, "back hair", x, 130.0), 0.0);
        }
        same_at_rest(&before, &after);

        let mut multiplied = before;
        multiplied.layers.last_mut().unwrap().blend = Blend::Multiply;
        let after = fitted(&multiplied);
        assert_eq!(at(&after, "back hair", 106.0, 130.0), 0.0);
    }

    /// The portrait with hair behind it that comes out past both sides of a
    /// wide chest, whole or stopped at the chest's edge.
    fn long_haired(whole: bool) -> Stack {
        let hair = Rgba8::from_fn(300, 240, |y, x| {
            let beside = !(40..200).contains(&x);
            if whole || beside || y < 150 {
                REAR
            } else {
                [0; 4]
            }
        });
        let rear = Layer::new("back hair", [30.0, 20.0, 240.0, 300.0], hair);
        let front = Layer::new(
            "front hair",
            [90.0, 35.0, 120.0, 20.0],
            Rgba8::new(20, 120, LOCK),
        );
        let mut stack = portrait(rear, front);
        for layer in &mut stack.layers {
            if layer.tag == "topwear" {
                *layer = Layer::new(
                    "torso",
                    [70.0, 170.0, 160.0, 200.0],
                    Rgba8::new(200, 160, [9, 9, 9, 255]),
                );
            }
        }
        Stack::new(stack.world, stack.layers)
    }

    #[test]
    fn long_hair_goes_on_behind_the_body_where_it_stops_and_stays_whole_where_not() {
        let cut = long_haired(false);
        assert!(rests_on_body(&cut, &frame::measure(&cut).unwrap()));
        let after = fitted(&cut);
        for x in [75.0, 224.0] {
            assert_eq!(at(&cut, "back hair", x, 230.0), 0.0);
            assert_eq!(at(&after, "back hair", x, 230.0), 1.0);
        }
        assert_eq!(at(&after, "back hair", 150.0, 280.0), 0.0);
        same_at_rest(&cut, &after);

        let whole = long_haired(true);
        let after = fitted(&whole);
        for x in [75.0, 150.0, 224.0] {
            assert_eq!(at(&after, "back hair", x, 280.0), 1.0);
        }
    }

    #[test]
    fn hair_that_only_the_body_hides_goes_with_a_bob() {
        let hair = Rgba8::from_fn(300, 150, |_, _| REAR);
        let rear = Layer::new("back hair", [75.0, 20.0, 150.0, 300.0], hair);
        let front = Layer::new(
            "front hair",
            [90.0, 35.0, 120.0, 20.0],
            Rgba8::new(20, 120, LOCK),
        );
        let mut stack = portrait(rear, front);
        for layer in &mut stack.layers {
            if layer.tag == "topwear" {
                *layer = Layer::new(
                    "torso",
                    [60.0, 170.0, 180.0, 200.0],
                    Rgba8::new(200, 180, [9, 9, 9, 255]),
                );
            }
        }
        let bob = Stack::new(stack.world, stack.layers);
        assert!(!rests_on_body(&bob, &frame::measure(&bob).unwrap()));
        let after = fitted(&bob);
        assert_eq!(at(&bob, "back hair", 150.0, 280.0), 1.0);
        assert_eq!(at(&after, "back hair", 150.0, 280.0), 0.0);
        same_at_rest(&bob, &after);
    }

    #[test]
    fn a_copy_of_the_locks_keeps_inside_them_but_a_lock_in_view_keeps_its_root() {
        let paint = Rgba8::from_fn(150, 150, |y, x| match (y, x) {
            // The same outline as the front hair, a texel wider.
            (0..120, 4..126) => REAR,
            // A lock that hangs out from behind it.
            (100..130, 120..150) => REAR,
            _ => [0; 4],
        });
        let rear = Layer::new("back hair", [85.0, 35.0, 150.0, 150.0], paint);
        let front = Layer::new(
            "front hair",
            [90.0, 35.0, 120.0, 119.0],
            Rgba8::new(119, 120, LOCK),
        );
        let before = portrait(rear, front);
        let after = fitted(&before);
        assert_eq!(at(&before, "back hair", 92.0, 90.0), 1.0);
        assert_eq!(at(&after, "back hair", 92.0, 90.0), 0.0);
        assert_eq!(at(&after, "back hair", 89.0, 90.0), 0.0);
        assert_eq!(at(&after, "back hair", 208.0, 145.0), 1.0);
        assert_eq!(at(&after, "back hair", 225.0, 150.0), 1.0);
        assert_eq!(at(&after, "back hair", 150.0, 90.0), 1.0);
    }
}
