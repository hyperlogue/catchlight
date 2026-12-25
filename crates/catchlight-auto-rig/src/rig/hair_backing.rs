//! Fits the back hair to what hides it. Behind a jaw, an ear or a lock it is
//! often painted only up to that outline, and the pieces would part over the
//! background as they turn at different depths. Along the figure's own
//! outline it is often a copy of the locks before it, and would show beside
//! them as a second edge. Behind the body it can be hair that the drawing
//! does not have.

use std::collections::VecDeque;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::hair;
use super::layers::{HairPiece, Layer, Rect, SOLID, Stack, onto};
use crate::grid::{Grid, Mask, Rgba8, Window};
use crate::layers::{MAX_SIDE, Place};
use crate::ops::color::luma;
use crate::ops::filter::Edge;
use crate::ops::label::label;
use crate::ops::math::{linspace, percentile_f32, smoothstep};
use crate::ops::morph::{self, dilate, ellipse, square};
use crate::ops::{par, sample};
use crate::tags::HAIR_SHADOW;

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
/// Slits between strands up to twice this wide do not count as the outline,
/// nor do strands that fly out by themselves, up to twice the second.
const SLIT: f64 = 0.12;
const WISP: f64 = 0.05;
/// How far skin that hair hides keeps inside the outline.
const TUCK: f64 = 0.1;
/// How far hair in view goes on, at any height, under the piece it was cut
/// along.
const CUT: f64 = 0.2;
/// The least area of hidden hair that stays by itself.
const ISLAND: f64 = 0.15;
/// How much of its own hidden root a lock in view keeps.
const ROOT: f64 = 0.15;
/// How far hair in view goes on behind the body. Any more would show past
/// its own tips once the head tilts away.
const LAP: f64 = 0.08;
/// The same for the locks of long hair, which come out again below.
const LAP_LONG: f64 = 0.4;
/// How far above the body the hair behind it moves freely again, in face
/// heights, and how much sooner to the side, where it ends free.
const GIVE: f64 = 0.5;
const ASIDE: f64 = 2.0;
/// Half the width of the cracks a cut can leave between hair and body.
const CRACK: f64 = 0.008;

pub fn fit(stack: &mut Stack, a: &Anchors) {
    let Some(index) = stack.position("back hair") else {
        return;
    };
    let back = &stack.layers[index];
    let Some(frame) = Frame::of(back, stack.world, a).filter(|_| back.plain()) else {
        return;
    };
    let maps = Maps::read(stack, index, frame.place, a);
    let long = rests_on_body(stack, a);
    let hem = if long { f64::INFINITY } else { maps.hem(a) };
    let (under_head, under_body) = par::join(|| maps.under_head(a, hem), || maps.under_body(long));
    let added = under_head.zip(&under_body, |a, b| a.max(*b));
    let kept = maps.kept(a, hem, &added);
    let Some(window) = frame.touched(&maps, &added, &kept) else {
        return;
    };
    let tones = tones(stack, index, &maps);
    let (painted, removed) = frame.painted(
        stack,
        index,
        &maps,
        &window,
        [&added, &kept],
        tones.as_ref(),
    );
    if let Some(removed) = removed {
        hand_over(stack, index, frame.place_of(&window.texels), &removed);
    }
    if let Some(painted) = painted {
        let back = &mut stack.layers[index];
        let mut image = frame.padded(&back.image);
        image.paste(window.texels.y0, window.texels.x0, &painted);
        back.repaint(image);
        back.place = frame.place;
    }
}

/// Each cell's most among itself and its neighbours, for the soft pixels
/// along a cut.
fn widest(added: &Grid<f64>) -> Grid<f64> {
    let (h, w) = added.shape();
    let near = |v: usize, n: usize| v.saturating_sub(1)..(v + 2).min(n);
    Grid::from_fn(h, w, |y, x| {
        let around = near(y, h).flat_map(|y| near(x, w).map(move |x| (y, x)));
        around.map(|at| added[at]).fold(0.0, f64::max)
    })
}

/// What new paint beside a layer hides under.
struct Sight<'a> {
    own: &'a Layer,
    head: Vec<&'a Layer>,
    body: Vec<&'a Layer>,
    /// How far from both sides a crack between them can lie, in pixels.
    crack: f64,
}

impl Sight<'_> {
    /// How much new paint hides at `p`, up to `share`, or up to `near` in a
    /// crack between the layer and the body.
    fn hides(&self, p: DVec2, [share, near]: [f64; 2]) -> f64 {
        // Where hair and cover share an edge, little else shows already.
        let own = self.own.sample(p);
        let bare = bare(&self.head, p) * bare(&self.body, p);
        let hidden = smoothstep((0.04 + 0.8 * own - bare * (1.0 - own)) / 0.03)
            * smoothstep((1.0 - bare) / 0.07);
        if hidden == 1.0 {
            share
        } else {
            (share * hidden).max(near * self.cracked(p))
        }
    }

    fn cracked(&self, p: DVec2) -> f64 {
        let around = |cover: &dyn Fn(DVec2) -> f64| {
            let steps = [-1.0, -0.5, 0.0, 0.5, 1.0];
            let at = steps.into_iter().flat_map(|y| steps.map(|x| dvec2(x, y)));
            let covers = at.map(|step| cover(p + step * self.crack));
            smoothstep((covers.fold(0.0, f64::max) - 0.5) / 0.25)
        };
        let hair = around(&|p| self.own.sample(p));
        if hair == 0.0 {
            return 0.0;
        }
        hair.min(around(&|p| 1.0 - bare(&self.body, p)))
    }
}

/// How much of `p` the layers leave open.
fn bare(layers: &[&Layer], p: DVec2) -> f64 {
    layers.iter().map(|layer| 1.0 - layer.sample(p)).product()
}

/// Whether hair in view reaches so far below the shoulders that it rests on
/// the body, instead of hanging clear of it.
pub fn rests_on_body(stack: &Stack, a: &Anchors) -> bool {
    let hair = |layer: &&Layer| HairPiece::of(layer).is_some() && layer.tag != HAIR_SHADOW;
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

/// How firmly the body holds the hair behind it. What it hides stays there,
/// and above that the hair gives way.
pub struct Tuck {
    origin: DVec2,
    cell: DVec2,
    held: Grid<f64>,
}

impl Tuck {
    #[must_use]
    pub fn of(hair: &[&Layer], stack: &Stack, a: &Anchors) -> Option<Self> {
        let body = hair::body(stack);
        let place = Rect::union_all(hair.iter().map(|layer| layer.bbox(SOLID)))?;
        let give = GIVE * a.face.h();
        let step = a.face.h() / CELLS;
        let cell = dvec2(step / ASIDE, step);
        let origin = dvec2(place.x0, place.y0) - give;
        let size = (dvec2(place.w(), place.h()) + 2.0 * give) / cell;
        // Hair is often painted only just past the edge of a collar.
        let around = [DVec2::ZERO, DVec2::X, -DVec2::X, DVec2::Y, -DVec2::Y];
        let hidden = Mask::from_fn(size.y.ceil() as usize, size.x.ceil() as usize, |y, x| {
            let p = origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * cell;
            let over = body.iter().filter(|layer| layer.sample(p) > 0.5);
            over.map(|layer| layer.rank).max().is_some_and(|rank| {
                let near =
                    |layer: &Layer| around.iter().any(|by| layer.sample(p + by * cell) > 0.5);
                hair.iter().any(|layer| layer.rank < rank && near(layer))
            })
        });
        if !hidden.any() {
            return None;
        }
        let far = sample::distance(&hidden.not());
        let held = far.map(|far| 1.0 - smoothstep(far * step / give));
        Some(Self { origin, cell, held })
    }

    /// From 0 where hair goes along with the head to 1 where it stays.
    #[must_use]
    pub fn share(&self, p: DVec2) -> f64 {
        let at = (p - self.origin) / self.cell - 0.5;
        sample::at(&self.held, at.y, at.x, Edge::Nearest)
    }
}

fn hair_in_front(layer: &Layer) -> bool {
    HairPiece::of(layer).is_some_and(HairPiece::front)
}

/// The skin that turns with the head, and the neck under it.
fn of_head(layer: &Layer) -> bool {
    matches!(layer.tag.as_str(), "face" | "ears" | "neck") || layer.tag.starts_with("ears-")
}

/// The solid layers over the back hair, but for headwear.
fn covers(stack: &Stack, index: usize) -> impl Iterator<Item = &Layer> {
    over(stack, index).filter(|layer| layer.tag != "headwear")
}

/// The solid layers painted over the back hair.
fn over(stack: &Stack, index: usize) -> impl Iterator<Item = &Layer> {
    let rank = stack.layers[index].rank;
    stack
        .layers
        .iter()
        .filter(move |layer| layer.rank > rank && layer.plain())
}

/// The back hair's frame, grown to span the head and the neck.
struct Frame {
    place: Place,
    /// Texels along each axis.
    size: (usize, usize),
    /// Texels added above, below, left and right.
    pads: [usize; 4],
}

/// The part of a frame to repaint.
struct Touched {
    texels: Window,
    /// The cells of the maps that say so, and their neighbours.
    cells: Mask,
}

impl Frame {
    fn of(back: &Layer, world: DVec2, a: &Anchors) -> Option<Self> {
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
        let size = (back.image.h() + top + bottom, back.image.w() + left + right);
        (size.0.max(size.1) <= MAX_SIDE).then(|| Self {
            place: [
                x - left as f64 / scale.x,
                y - top as f64 / scale.y,
                size.1 as f64 / scale.x,
                size.0 as f64 / scale.y,
            ],
            size,
            pads: [top, bottom, left, right],
        })
    }

    fn padded(&self, image: &Rgba8) -> Rgba8 {
        let [top, bottom, left, right] = self.pads;
        image.pad(top, bottom, left, right, [0; 4])
    }

    fn texel(&self) -> DVec2 {
        let [_, _, w, h] = self.place;
        dvec2(w / self.size.1 as f64, h / self.size.0 as f64)
    }

    fn place_of(&self, window: &Window) -> Place {
        let step = self.texel();
        [
            self.place[0] + window.x0 as f64 * step.x,
            self.place[1] + window.y0 as f64 * step.y,
            window.w() as f64 * step.x,
            window.h() as f64 * step.y,
        ]
    }

    /// Where the maps ask for more paint or for less.
    fn touched(&self, maps: &Maps, added: &Grid<f64>, kept: &Grid<f64>) -> Option<Touched> {
        let changes = added.zip(kept, |&added, &kept| added > 0.0 || kept < 1.0);
        let cells = dilate(&changes, &square(3), 1);
        let found = cells.bounds()?;
        let step = self.texel() * maps.scale;
        let end = |cell: usize, step: f64, n: usize| ((cell as f64 / step).ceil() as usize).min(n);
        let texels = Window {
            y0: (found.y0 as f64 / step.y) as usize,
            y1: end(found.y1, step.y, self.size.0),
            x0: (found.x0 as f64 / step.x) as usize,
            x1: end(found.x1, step.x, self.size.1),
        };
        Some(Touched { texels, cells })
    }

    /// The back hair in `window` with more paint where `added` says and less
    /// where `kept` does not, and the paint taken off, in premultiplied
    /// colour. Either is missing where nothing changed.
    fn painted(
        &self,
        stack: &Stack,
        index: usize,
        maps: &Maps,
        Touched { texels, cells }: &Touched,
        [added, kept]: [&Grid<f64>; 2],
        tones: Option<&Grid<[f64; 3]>>,
    ) -> (Option<Rgba8>, Option<Grid<[f32; 4]>>) {
        let image = &stack.layers[index].image;
        let (head, body) = covers(stack, index).partition(|l| hair_in_front(l) || of_head(l));
        let sight = Sight {
            own: &stack.layers[index],
            head,
            body,
            crack: CRACK * CELLS / maps.scale,
        };
        let (step, [top, _, left, _]) = (self.texel(), self.pads);
        // The soft pixels of the cut belong with the paint beside them.
        let seam = widest(added);
        let own = |y: usize, x: usize| {
            let (y, x) = (y.wrapping_sub(top), x.wrapping_sub(left));
            let within = y < image.h() && x < image.w();
            if within { image[(y, x)] } else { [0; 4] }
        };
        // Hair ends in a clear edge.
        let clear = |share: f64| smoothstep((share - 0.5) / 0.4 + 0.5);
        let repaint = |y: usize, x: usize| {
            let (y, x) = (texels.y0 + y, texels.x0 + x);
            let (mut pixel, mut lost) = (own(y, x), [0.0f32; 4]);
            let p = maps.origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;
            let cell = (p - maps.origin) * maps.scale;
            if !cells[(cell.y as usize, cell.x as usize)] {
                return (pixel, lost);
            }
            if pixel[3] > 0 {
                let own = f64::from(pixel[3]) / 255.0;
                let keep = clear(maps.at(kept, p));
                let gone = own * (1.0 - keep);
                if gone * 255.0 >= 0.5 {
                    let [r, g, b, _] = pixel.map(|v| f64::from(v) * gone);
                    lost = [r, g, b, gone].map(|v| v as f32);
                    pixel[3] = ((own - gone) * 255.0).round() as u8;
                }
            }
            let Some(tones) = tones else {
                return (pixel, lost);
            };
            let near = clear(maps.at(&seam, p));
            if near * 255.0 < 0.5 || pixel[3] == 255 {
                return (pixel, lost);
            }
            let own = f64::from(pixel[3]) / 255.0;
            let share = if own > 0.0 {
                near
            } else {
                clear(maps.at(added, p))
            };
            let under = (1.0 - own) * sight.hides(p, [share, near]);
            if under * 255.0 < 0.5 {
                return (pixel, lost);
            }
            let tone = sample::at_rgb(tones, cell.y - 0.5, cell.x - 0.5, Edge::Nearest);
            for (channel, tone) in pixel.iter_mut().zip(tone) {
                let mixed = (own * f64::from(*channel) + under * tone) / (own + under);
                *channel = mixed.round() as u8;
            }
            pixel[3] = ((own + under) * 255.0).round() as u8;
            (pixel, lost)
        };
        let cells = Grid::par_from_fn(texels.h(), texels.w(), repaint);
        let changed = |(y, x, cell): (usize, usize, &([u8; 4], [f32; 4]))| {
            cell.0 != own(texels.y0 + y, texels.x0 + x)
        };
        let painted = cells
            .cells()
            .any(changed)
            .then(|| cells.par_map(|cell| cell.0));
        let shrank = cells.data().iter().any(|(_, lost)| lost[3] > 0.0);
        (painted, shrank.then(|| cells.par_map(|cell| cell.1)))
    }
}

/// What hides the back hair where, on a coarse grid over its frame.
struct Maps {
    origin: DVec2,
    scale: f64,
    back: Mask,
    hair: Mask,
    head: Mask,
    body: Mask,
    /// Where only the body hides the back hair, and the cracks a cut can
    /// leave along it.
    behind: Mask,
    /// How deep inside the figure's outline each cell lies, in cells.
    depth: Grid<f64>,
    /// The same with the strands that fly out by themselves.
    cover: Grid<f64>,
}

impl Maps {
    fn read(stack: &Stack, index: usize, [x, y, w, h]: Place, a: &Anchors) -> Self {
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
        let back = solid(&stack.layers[index]);
        let beside = |mask: &Mask| dilate(mask, &square(3), 1);
        let crack = beside(&hair.or(&back)).and(&beside(&body)).and_not(&back);
        let behind = body.or(&crack).and_not(&hair.or(&head));
        let figure = hair.or(&head).or(&body).or(&back);
        let [depth, cover] = [WISP * CELLS, 0.0].map(|wisp| depth(&figure, wisp));
        Self {
            origin,
            scale,
            back,
            hair,
            head,
            body,
            behind,
            depth,
            cover,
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

    /// Whether a cell lies nearer to the hair, `far` cells off, than to the
    /// background.
    fn known(&self, at: (usize, usize), far: f64) -> f64 {
        smoothstep((self.depth[at] - far) / (0.025 * CELLS) + 0.5)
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

    /// Where to paint more back hair behind the body, if the hair in view
    /// stops at its edge.
    fn under_body(&self, long: bool) -> Grid<f64> {
        let behind = &self.behind;
        let (h, w) = behind.shape();
        let shown = self.in_view(2.0);
        let seam = dilate(&shown, &square(3), 1).and(behind);
        let goes_on = seam.and(&self.back).points().len();
        if 2 * goes_on >= seam.points().len() {
            return Grid::new(h, w, 0.0);
        }
        let tips = shown.points().last().map_or(0.0, |&(y, _)| y as f64);
        let hair = sample::distance(&self.hair.or(&shown).not());
        let [from_tips, from_locks] = [shown, self.in_view(4.0)].map(|from| through(behind, &from));
        Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if !behind[at] {
                return 0.0;
            }
            let near = |far: f64, lap: f64, soft: f64| smoothstep((lap - far / CELLS) / soft);
            // It narrows to a tip of its own.
            let taper = smoothstep((tips - y as f64) / (0.6 * CELLS));
            let lock = if long {
                near(from_locks[at], LAP_LONG * taper, 0.025)
            } else {
                0.0
            };
            near(from_tips[at], LAP, 0.04).max(lock) * self.known(at, hair[at])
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
        let cut = through(&hidden, &self.in_view(1.0));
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
            // A thin lock hides hair as far as its middle, and that of hair in
            // view beside it even where it flies out by itself.
            let beside = cut[at] < CUT * CELLS;
            let deep = if beside { &self.cover } else { &self.depth }[at] / CELLS;
            let half =
                smoothstep((deep - along[at] / CELLS) / 0.05) * smoothstep((deep - THIN) / 0.05);
            let above = smoothstep((hem - height) / (0.05 * a.rx));
            let ends = smoothstep(ends).max(smoothstep((CUT - cut[at] / CELLS) / 0.05));
            smoothstep((1.0 - away) / 0.15) * self.inside(at).max(half) * ends * above
        })
    }

    /// How much of the back hair to keep. Hidden along the figure's outline
    /// it only repeats what hides it.
    fn kept(&self, a: &Anchors, hem: f64, added: &Grid<f64>) -> Grid<f64> {
        let long = hem.is_infinite();
        let locks = self.in_view(2.0);
        let (h, w) = locks.shape();
        let from = if locks.any() {
            sample::distance(&locks.not())
        } else {
            Grid::new(h, w, f64::INFINITY)
        };
        let behind = &self.behind;
        let cover = self.hair.or(&self.head);
        let full = morph::open(&cover, &ellipse((2.0 * WISP * CELLS) as usize), 1);
        let full = dilate(&full, &square(3), 1).and_not(&locks);
        let mut kept = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            // Long hair swings out from behind the body.
            if behind[at] && long {
                return 1.0;
            }
            let root = 1.0 - smoothstep(from[at] / (ROOT * CELLS) - 1.0);
            // It bends in from the outline of a full head of hair. Cut off
            // straight across, the corner would come out as the two turn.
            let bend = smoothstep((self.depth[at] - 0.7 * from[at]) / 1.5 + 1.0);
            let root = if full[at] { root * bend } else { root };
            let above = smoothstep((hem - self.aligned(a, at).y) / (0.05 * a.rx));
            let copy = if behind[at] {
                0.0
            } else {
                self.inside(at) * above
            };
            root.max(copy)
        });
        // A small island would show by itself, as whatever hides it moves.
        let left = kept.zip(added, |&kept, &added| kept.max(added) > 0.02);
        let left = left.zip(&self.back, |&left, &back| left && back);
        // In cells this coarse a thin strand falls apart into dots.
        let islands = label(&dilate(&left, &square(3), 1), true);
        let areas = islands.counts(&left);
        let shown = islands.counts(&locks);
        let small = islands.mask_where(|island| {
            (areas[island - 1] as f64) < ISLAND * CELLS * CELLS && shown[island - 1] == 0
        });
        kept.fill_where(&small, 0.0);
        kept
    }
}

/// How deep inside the outline of a figure each cell lies, with strands up to
/// twice `wisp` cells wide left out of it.
fn depth(figure: &Mask, wisp: f64) -> Grid<f64> {
    let open = if wisp >= 1.0 {
        morph::open(figure, &ellipse(wisp as usize), 1).not()
    } else {
        figure.not()
    };
    if !open.any() {
        return open.map(|_| f64::INFINITY);
    }
    let slit = SLIT * CELLS;
    let near = sample::distance(&open).map(|&far| far <= slit);
    sample::distance(&near).map(|&deep| (deep - slit).max(0.0))
}

/// How much to keep of each texel of the skin at `index`. Hair and skin slide
/// past each other as they turn, and a skull close to the outline of the hair
/// before it would come out there. What shows through soft hair goes to it.
pub fn tuck(stack: &mut Stack, index: usize, a: &Anchors) -> Grid<f32> {
    let face = &stack.layers[index];
    let [x, y, w, h] = face.place;
    let (origin, scale) = (dvec2(x, y), CELLS / a.rx);
    // Room to see how far the outline is.
    let pad = ((TUCK + 2.0 * SLIT) * CELLS).ceil() as usize;
    let shape = [h, w].map(|side| (side * scale).ceil().max(1.0) as usize + 2 * pad);
    let layers: Vec<_> = stack.layers.iter().filter(|layer| layer.plain()).collect();
    let masks = par::map(&layers, |layer| {
        Mask::from_fn(shape[0], shape[1], |y, x| {
            let cell = dvec2(x as f64 + 0.5, y as f64 + 0.5) - pad as f64;
            layer.sample(origin + cell / scale) > 0.5
        })
    });
    let blank = Mask::new(shape[0], shape[1], false);
    let figure = masks.iter().fold(blank, |all, mask| all.or(mask));
    let depth = depth(&figure, WISP * CELLS);
    let hair: Vec<_> = over(stack, index).filter(|l| hair_in_front(l)).collect();
    let hiding = |p| hair.iter().map(|l| l.sample(p)).fold(0.0, f64::max);
    // Skin in view keeps its outline, also where hair laps over it.
    let hidden = Mask::from_fn(shape[0], shape[1], |y, x| {
        let cell = dvec2(x as f64 + 0.5, y as f64 + 0.5) - pad as f64;
        let p = origin + cell / scale;
        face.sample(p) <= 0.5 || hiding(p) > 0.5
    });
    let shown = sample::distance(&hidden);
    let keep = Grid::par_from_fn(face.image.h(), face.image.w(), |y, x| {
        if face.image[(y, x)][3] == 0 {
            return 1.0;
        }
        let p = face.centre(y, x);
        let cell = (p - origin) * scale + pad as f64 - 0.5;
        let [deep, aside] =
            [&depth, &shown].map(|far| sample::at(far, cell.y, cell.x, Edge::Nearest) / CELLS);
        let keep = smoothstep((deep - TUCK) / 0.03 + 0.5).max(1.0 - smoothstep(aside / LAP));
        if keep == 1.0 {
            return 1.0;
        }
        (1.0 - (1.0 - keep) * smoothstep((hiding(p) - 0.5) / 0.3)) as f32
    });
    let removed = keep.zip(&face.image, |&keep, pixel| {
        let gone = (1.0 - keep) * f32::from(pixel[3]) / 255.0;
        let [r, g, b, _] = pixel.map(f32::from);
        [r * gone, g * gone, b * gone, gone]
    });
    let place = face.place;
    hand_over(stack, index, place, &removed);
    keep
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

/// Gives the paint taken off the back hair to the layer whose soft edge it
/// showed through, so the drawing at rest stays as it was.
fn hand_over(stack: &mut Stack, index: usize, place: Place, removed: &Grid<[f32; 4]>) {
    let covers = || covers(stack, index);
    let given = par::map(&covers().collect::<Vec<_>>(), |layer| {
        let Some((window, within)) = layer.window(place) else {
            return (layer.rank, Vec::new());
        };
        let paint = onto(removed, place, within, (window.h(), window.w()));
        let mut pixels = Vec::new();
        for (y, x, &[r, g, b, alpha]) in paint.cells() {
            let at = (window.y0 + y, window.x0 + x);
            let own = f32::from(layer.image[at][3]) / 255.0;
            let under = alpha * (1.0 - own);
            if under < 1.5 / 255.0 {
                continue;
            }
            let p = layer.to_canvas(dvec2(at.1 as f64 + 0.5, at.0 as f64 + 0.5));
            let own_share = f64::from(own);
            let most = |other: &Layer| {
                let share = other.sample(p);
                other.rank == layer.rank
                    || share < own_share
                    || share <= own_share && other.rank < layer.rank
            };
            // Where nothing covers it, a stray rim goes with the hair.
            let bare = own == 0.0 && !hair_in_front(layer);
            if bare || !covers().all(most) {
                continue;
            }
            let mut pixel = layer.image[at];
            let total = own + under;
            for (channel, new) in pixel.iter_mut().zip([r, g, b]) {
                let mixed = (f32::from(*channel) * own + new * (1.0 - own)) / total;
                *channel = mixed.round().clamp(0.0, 255.0) as u8;
            }
            pixel[3] = (total * 255.0).round() as u8;
            pixels.push((at, pixel));
        }
        (layer.rank, pixels)
    });
    for (rank, pixels) in given {
        for layer in stack.layers.iter_mut().filter(|l| l.rank == rank) {
            for &(at, pixel) in &pixels {
                layer.image[at] = pixel;
                layer.alpha[at] = f32::from(pixel[3]) / 255.0;
            }
        }
    }
}

/// The colour of the hair around each cell, no brighter than hair in shade.
fn tones(stack: &Stack, index: usize, maps: &Maps) -> Option<Grid<[f64; 3]>> {
    let (h, w) = maps.hair.shape();
    let mut sums = Grid::new(h, w, [0.0; 4]);
    let mut bright = Vec::new();
    let mut gather = |layer: &Layer, wanted: &Mask, sums: &mut Grid<[f64; 4]>| {
        // Four texels across a cell tell its colour.
        let step = layer.texels_per_unit().min_element() / maps.scale / 4.0;
        let step = step.max(1.0) as usize;
        let (rows, columns) = layer.image.shape();
        let texels = (0..rows)
            .step_by(step)
            .flat_map(|y| (0..columns).step_by(step).map(move |x| (y, x)));
        for (y, x) in texels {
            let [r, g, b, alpha] = layer.image[(y, x)];
            if alpha < 230 {
                continue;
            }
            let p = layer.centre(y, x);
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
    gather(&stack.layers[index], &maps.back, &mut sums);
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
    use crate::layers::Blend;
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
    fn hidden_hair_joins_the_cut_without_a_line_and_ends_in_a_tip() {
        let mut cut = long_haired(false);
        // Hair and body share the soft pixels between them.
        for (tag, column) in [("back hair", 40), ("torso", 0)] {
            let layer = cut.layers.iter_mut().find(|l| l.name == tag).unwrap();
            for y in 0..layer.image.h() {
                layer.image[(y, column)] = [90, 50, 40, 128];
            }
            layer.alpha = layer.image.alpha_unit();
        }
        let after = fitted(&cut);
        for y in [200.0, 230.0, 260.0] {
            assert!(at(&cut, "back hair", 70.0, y) < 0.6);
            assert!(at(&after, "back hair", 70.0, y) > 0.95, "{y}");
        }
        let width = |y: f64| {
            let hidden = (71..140).filter(|&x| at(&after, "back hair", f64::from(x), y) > 0.5);
            hidden.count()
        };
        let widths = [240.0, 300.0, 310.0].map(width);
        assert!(widths[0] > widths[1] && widths[1] > widths[2], "{widths:?}");
        same_at_rest(&cut, &after);
    }

    #[test]
    fn a_crack_between_hair_and_body_closes_and_a_gap_does_not() {
        let hair = Layer::new(
            "back hair",
            [0.0, 0.0, 20.0, 20.0],
            Rgba8::new(20, 20, REAR),
        );
        for (left, closes) in [(22.0, 1.0), (30.0, 0.0)] {
            let body = Layer::new("torso", [left, 0.0, 20.0, 20.0], Rgba8::new(20, 20, REAR));
            let sight = Sight {
                own: &hair,
                head: Vec::new(),
                body: vec![&body],
                crack: 1.5,
            };
            let p = dvec2(21.0, 10.0);
            assert_eq!(sight.hides(p, [1.0; 2]), closes);
            // Beside the body alone.
            assert_eq!(sight.hides(dvec2(left + 21.0, 10.0), [1.0; 2]), 0.0);
        }
    }

    #[test]
    fn a_thin_strand_along_a_sleeve_stays_whole() {
        // Four texels a pixel, and thinner than a pixel.
        let strand = |y: f64| 114.5 + 0.3 * (y - 108.0);
        let hair = Rgba8::from_fn(800, 600, |y, x| {
            let (x, y) = (x as f64 / 4.0, y as f64 / 4.0);
            let within = y < 100.0 && x > 20.0 && x < 125.0;
            if within || (x - strand(y)).abs() < 0.45 {
                REAR
            } else {
                [0; 4]
            }
        });
        let rear = Layer::new("back hair", [75.0, 20.0, 150.0, 200.0], hair);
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
                    [70.0, 125.0, 118.0, 200.0],
                    Rgba8::new(200, 118, [9, 9, 9, 255]),
                );
            }
        }
        let before = Stack::new(stack.world, stack.layers);
        let after = fitted(&before);
        for y in 110..190 {
            let y = f64::from(y);
            let [old, new] = [&before, &after].map(|stack| {
                stack
                    .get("back hair")
                    .unwrap()
                    .sample(dvec2(75.0 + strand(y), 20.0 + y))
            });
            assert!((old - new).abs() < 0.02, "{y}: {old} {new}");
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
    fn a_skull_right_under_the_outline_of_the_hair_draws_back_from_it() {
        // The hair ends two pixels beyond the head, down to the eyes.
        let hair = Rgba8::from_fn(58, 104, |y, x| {
            let p = dvec2((x as f64 - 51.5) / 52.0, (y as f64 - 61.5) / 62.0);
            if p.length() < 1.0 { LOCK } else { [0; 4] }
        });
        let front = Layer::new("front hair", [98.0, 38.0, 104.0, 58.0], hair);
        let mut layers = frame::tests::portrait().layers;
        layers.retain(|layer| HairPiece::of(layer).is_none() && !layer.tag.starts_with("ear"));
        layers.push(front);
        let before = Stack::new(dvec2(300.0, 400.0), layers);
        let face = |stack: &Stack| stack.layers.iter().position(|l| l.tag == "face");
        let index = face(&before).unwrap();
        let mut after = before.clone();
        let keep = tuck(&mut after, index, &frame::measure(&before).unwrap());
        let skin = &mut after.layers[index];
        for (pixel, keep) in skin.image.data_mut().iter_mut().zip(keep.data()) {
            pixel[3] = (f32::from(pixel[3]) * keep) as u8;
        }
        skin.alpha = skin.image.alpha_unit();
        assert!(at(&before, "face", 150.0, 41.0) > 0.9);
        assert!(at(&after, "face", 150.0, 41.0) < 0.1);
        assert!(at(&after, "face", 150.0, 60.0) > 0.9);
        assert!(at(&after, "face", 150.0, 157.0) > 0.9);
        same_at_rest(&before, &after);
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
