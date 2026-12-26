//! Paints each lock on under what covers it, so that nothing opens up where
//! they part. Laid over each other at rest, the pieces give the drawing.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::ops::Range;

use glam::{DVec2, Vec2, dvec2};

use super::draft::{BOTTOM, CAP, Draft, End, REAR, TOP};
use super::flap::Border as Edging;
use super::paths::distance_up_to;
use super::shade::Shade;
use super::sheet::{Head, heads};
use super::stacking::Hang;
use super::{far_from, grown, line_lengths, opened};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8, Window};
use crate::layers::Place;
use crate::ops::filter::{Edge, maximum};
use crate::ops::label::label;
use crate::ops::math::{median_rgb, smoothstep, smoothstep_f32};
use crate::ops::resample::{self, Taps, resample};
use crate::ops::{morph, par, sample};
use crate::rig::layers::{Layer, Stack};

/// How far a lock goes on sideways under its neighbours, and up under the
/// hair it comes out from.
const SIDE: f64 = 0.08;
const UP: f64 = 0.22;
/// How far its root goes in under the cap, and the cap fades out over it.
const ROOT: f64 = 0.10;
const FADE: f64 = 0.06;
/// How far it goes on behind a face or clothes, and how far inside the
/// figure's outline that has to stay.
const HIDE: f64 = 0.20;
/// A cut that long hides whatever spreads out behind it.
const WIDE: f64 = 0.15;
const SHORE: f64 = 0.07;
/// The length of its tip.
const TAPER: f64 = 0.15;
/// The least area of what is no scrap, in square faces.
const SCRAP: f64 = 0.004;
/// How far from the middle of the face hair may be painted on the skin above
/// an ear, in halves of its width.
const TEMPLE: f64 = 0.72;
/// How far hair slides over the skin of a temple.
const SLIP: f64 = 0.10;
/// Where across a strip of skin no wider hair painted on it begins and is
/// whole.
const SHADED: [f64; 2] = [0.4, 0.9];
/// How fast what goes on beside it widens, beneath other hair and behind skin
/// or clothes.
const WIDENS: [f64; 2] = [0.35, 0.7];
/// How wide that is right from the start.
const LEAST: f64 = 0.012;
/// How far its strokes go on with it.
const STROKES: f64 = 0.10;
/// Out of sight, how wide a gap in its outline is filled up, and how round
/// that is.
const WEB: f64 = 0.05;
const ROUND: f64 = 0.01;
/// How wide what sticks out of it there is at most, by half.
const NUB: f64 = 0.01;
/// How far the pieces of one lock lie over each other.
const LAPPING: f64 = 0.06;
/// The width of the inked edge it ends in.
const LINE: f64 = 0.009;
/// Fainter than any texel can show.
const NOTHING: f32 = 0.004;
/// How many cells hair that is painted on the skin goes on under other hair.
const UNDER: usize = 2;
/// Cells that still share the paint of the lock beside them, and over which
/// its edge fades out.
const SEAM: f64 = 2.6;
const EDGE: f64 = 3.5;

/// A picture on the canvas.
pub struct Patch {
    pub place: Place,
    pub image: Rgba8,
}

pub struct Piece {
    /// The lock it belongs to, or none for the cap.
    pub lock: Option<u32>,
    pub level: u8,
    pub patch: Patch,
}

/// The cells of a picture: how much it keeps of the drawing's own paint, the
/// paint it has besides, and how far its colour is `fill`.
struct Paint {
    window: Window,
    keep: Gray,
    add: Gray,
    fill: Rgb,
    mix: Gray,
}

impl Paint {
    /// `alpha` of the drawing's colours, all of it from the drawing where
    /// `own` says so.
    fn plain(draft: &Draft, window: Window, alpha: &Gray, own: &Mask) -> Self {
        let (h, w) = alpha.shape();
        let drawn = draft.drawn.crop(window);
        let keep = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if own[at] && drawn[at] > 0.0 {
                (alpha[at] / drawn[at]).min(1.0)
            } else {
                0.0
            }
        });
        let add = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            alpha[at] - keep[at] * drawn[at]
        });
        Self {
            window,
            keep,
            add,
            fill: Grid::new(h, w, [0.0; 3]),
            mix: Gray::new(h, w, 0.0),
        }
    }
}

fn blur(grid: &Gray, sigma: f64) -> Gray {
    resample::gaussian(grid, sigma)
}

fn blend(a: [f32; 3], b: [f32; 3], share: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] * (1.0 - share) + b[c] * share)
}

/// The window of a mask with room around it.
fn around(mask: &Mask, by: f64) -> Option<Window> {
    Some(mask.bounds()?.grown(by as usize, mask.shape()))
}

pub struct Painter<'a> {
    draft: &'a Draft,
    layer: &'a Layer,
    /// The height of each cell's lock among the others.
    rank: Grid<usize>,
    /// What is solid enough to lie beneath without a soft edge adding up.
    firm: Gray,
    /// How far inside the layer's own outline each cell lies.
    inner: Grid<f64>,
    /// Skin, neck and clothes.
    cover: Gray,
    /// One tone for what hides beneath them, from all the hair around it, so
    /// that neighbours match where they part.
    shade: Option<Rgb>,
}

impl<'a> Painter<'a> {
    pub fn new(draft: &'a Draft, layer: &'a Layer, shade: Option<&Shade>) -> Self {
        let top = draft.rank.len();
        let hides = draft.front && draft.level.data().iter().any(|&level| level > TOP);
        Self {
            draft,
            layer,
            rank: draft.locks.map(|&name| {
                usize::try_from(name)
                    .map_or(top, |name| if name > 0 { draft.rank[name] } else { top })
            }),
            firm: draft.alpha.map(|&a| smoothstep_f32((a - 0.80) / 0.17)),
            inner: sample::inset(&draft.alpha.map(|&a| a > 0.5)),
            cover: draft.skin.zip(&draft.body, |a, b| a.max(*b)),
            shade: shade.filter(|_| hides).map(|shade| shade.on(draft)),
        }
    }

    /// The cap and the pieces of each lock, from back to front.
    pub fn pieces(&self, hangs: &BTreeMap<u32, Hang>, order: &[u32]) -> Vec<Piece> {
        let locks: Vec<_> = order
            .iter()
            .filter_map(|name| Some((*name, hangs.get(name)?)))
            .collect();
        let found = par::map(&locks, |&(name, hang)| {
            let Some(lock) = Lock::of(self, name, hang) else {
                return Vec::new();
            };
            let pieces = [BOTTOM, REAR, TOP].into_iter().filter_map(|level| {
                let patch = self.render(&lock.paint(level)?)?;
                Some(Piece {
                    lock: Some(name),
                    level,
                    patch,
                })
            });
            pieces.collect()
        });
        let mut pieces: Vec<_> = found.into_iter().flatten().collect();
        pieces.sort_by_key(|piece| Reverse(piece.level));
        pieces.extend(self.cap());
        pieces
    }

    /// The hair on the skull, which fades out over the locks that show the
    /// same paint there.
    fn cap(&self) -> Option<Piece> {
        let draft = self.draft;
        let own = draft
            .locks
            .zip(&draft.alpha, |&name, &a| name == CAP && a > 0.0);
        let fade = FADE * draft.face;
        let window = around(&own, fade + 3.0)?;
        let own = own.crop(window);
        let (gap, level) = (far_from(&own), draft.level.crop(window));
        let (alpha, firm) = (draft.alpha.crop(window), self.firm.crop(window));
        let alpha = own.like(|at| match (own[at], level[at]) {
            (true, _) => alpha[at],
            (false, TOP) => firm[at] * smoothstep(1.0 - gap[at] / fade) as f32,
            _ => 0.0,
        });
        Some(Piece {
            lock: None,
            level: TOP,
            patch: self.render(&Paint::plain(draft, window, &alpha, &own))?,
        })
    }

    /// The hair to paint on what it lies on. It goes on under the lock that it is
    /// parted from, so that nothing shows between the two.
    pub fn laps(&self) -> Option<Patch> {
        let laps = morph::dilate(&self.draft.laps, &morph::cross(), UNDER);
        let window = around(&laps, 1.0)?;
        let own = laps.crop(window);
        let drawn = self.draft.drawn.crop(window);
        let alpha = own.zip(&drawn, |&own, &a| if own { a } else { 0.0 });
        self.render(&Paint::plain(self.draft, window, &alpha, &own))
    }

    /// Hair for the head above each ear, whatever is painted there under the
    /// locks. Specks of skin that show between those stay, or go to the second
    /// picture if they come `apart`.
    pub fn temples(&self, stack: &Stack, head: &Head, apart: bool) -> [Option<Patch>; 2] {
        let draft = self.draft;
        let (h, w) = draft.locks.shape();
        let places = Grid::par_from_fn(h, w, |y, x| head.at(draft.middle((y, x))));
        let ears = stack.layers.iter().filter(|l| l.tag.starts_with("ears"));
        let ears = super::sheet::opacity(ears, draft.origin, draft.step, (h, w));
        let skull = super::sheet::opacity(heads(stack), draft.origin, draft.step, (h, w));
        let face = stack.get("face");
        let face = super::sheet::opacity(face, draft.origin, draft.step, (h, w));
        let mut on = Mask::new(h, w, false);
        let mut above = Mask::new(h, w, false);
        for side in [-1.0, 1.0] {
            let ear = ears.zip(&places, |&a, p| if p.x * side > 0.0 { a } else { 0.0 });
            let shown: Vec<_> = ear.map(|&a| a > 0.5).points();
            let out = shown.iter().filter(|&&at| skull[at] < 0.5).count();
            // Above one behind the cheek, the head shows.
            if (shown.len() as f64) < 0.004 * draft.face * draft.face || 2 * out < shown.len() {
                continue;
            }
            let top = shown.iter().map(|&at| places[at].y);
            let top = top.fold(f64::INFINITY, f64::min);
            let upper = shown.iter().filter(|&&at| places[at].y < top + 0.20);
            let inner = upper.map(|&at| places[at].x * side);
            let inner = inner.fold(f64::INFINITY, f64::min);
            for (y, x, on) in on.cells_mut() {
                let (at, p) = ((y, x), places[(y, x)]);
                above[at] |= p.x * side > 0.0 && p.y < top;
                let hair = draft.locks[at] != 0 && draft.level[at] == TOP && draft.alpha[at] > 0.97;
                let near = p.y < top + 0.10 && p.y > top - 0.90;
                let near = near && p.x * side > (inner - 0.20).max(TEMPLE);
                // An ear hides what lies behind it, and not the face.
                *on |= near && (hair || ear[at] > 0.97 && face[at] < 0.02);
            }
        }
        // None of it may come out on a bare cheek as the hair turns away. On a
        // strip too narrow for that above the ear, which itself comes out as the
        // head turns the other way, it fades toward the cheek like a shadow.
        let cheek = draft.skin.zip(&ears, |&skin, &ear| skin > 0.5 && ear < 0.5);
        let bare = cheek.zip(&draft.drawn, |&cheek, &hair| cheek && hair < 0.5);
        // A speck that shows between two locks is no cheek. It stays, with hair
        // right up to it.
        let speck = (0.01 * draft.face) as usize;
        let bare = opened(&bare, speck);
        let (bare, beyond) = par::join(|| far_from(&bare), || far_from(&cheek.map(|on| !on)));
        let slip = SLIP * draft.face;
        let shade = Grid::par_from_fn(h, w, |y, x| {
            let (bare, all) = (bare[(y, x)], bare[(y, x)] + beyond[(y, x)]);
            let wide = if above[(y, x)] {
                (2.0 * (all / slip - 1.0)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let across = SHADED.map(|at| at * all.min(slip));
            let [from, to] = across.map(|at| at + (slip - at) * wide);
            smoothstep((bare - from) / (to - from).max(1e-6))
        });
        let on = on.and_not(&shade.map(|&shade| shade <= 0.0));
        let on = opened(&on, speck);
        let Some(window) = around(&on, 0.05 * draft.face + 3.0) else {
            return [None, None];
        };
        let on = on.crop(window);
        let whole = morph::close(&on, &morph::ellipse(4 * speck + 1), 1);
        let specks = morph::dilate(&whole.and_not(&on), &morph::square(3), 1);
        let deep = sample::inset(&whole);
        let (locks, drawn) = (draft.locks.crop(window), draft.drawn.crop(window));
        let line = draft.line.crop(window);
        let plain = on.like(|at| locks[at] != 0 && drawn[at] > 0.9 && line[at] < 0.16);
        let plain = morph::erode(&plain, &morph::square(3), 1).to_gray();
        let tone = sample::spread(&draft.rgb.crop(window), &plain);
        let soft = 0.02 * draft.face;
        let shade = shade.crop(window);
        let hides = |at| (smoothstep(deep[at] / soft) * shade[at]) as f32;
        let paint = |add: Gray| {
            self.render(&Paint {
                window,
                keep: Gray::new(on.h(), on.w(), 0.0),
                add,
                fill: tone.map(|rgb| rgb.map(|v| 0.86 * v)),
                mix: Gray::new(on.h(), on.w(), 1.0),
            })
        };
        if apart {
            let hair = paint(specks.like(hides));
            return [hair, paint(specks.and(&whole).to_gray())];
        }
        let hair = specks.like(|at| if specks[at] { 0.0 } else { hides(at) });
        [paint(hair), None]
    }

    /// Paints at the drawing's own detail, as far as anything shows.
    fn render(&self, paint: &Paint) -> Option<Patch> {
        let (draft, image) = (self.draft, &self.layer.image);
        let window = paint.window;
        let drawn = draft.drawn.crop(window);
        let shown = drawn.like(|at| paint.keep[at] * drawn[at] + paint.add[at] > NOTHING);
        if shown.count() < 4 {
            return None;
        }
        let by = draft.by;
        let part = around(&shown, (3.0 / by).floor().max(1.0))?;
        // The texels of these cells.
        let texels = |cells: [usize; 2], all: usize| {
            let [from, to] = cells.map(|cell| cell as f64 * by);
            (from as usize, (to.ceil() as usize).min(all))
        };
        let (y0, y1) = texels([part.y0, part.y1].map(|y| window.y0 + y), image.h());
        let (x0, x1) = texels([part.x0, part.x1].map(|x| window.x0 + x), image.w());
        let taps = |texels: Range<usize>, from: usize, cells: usize| {
            let places = texels.map(|i| (i as f64 + 0.5) / by - 0.5 - from as f64);
            Taps::at(cells, Edge::Nearest, &[1.0], places)
        };
        let rows = taps(y0..y1, window.y0, window.h());
        let columns = taps(x0..x1, window.x0, window.w());
        let shares = drawn.like(|at| [paint.keep[at], paint.add[at], paint.mix[at]]);
        let (shares, fill) = par::join(
            || resample(&shares, &rows, &columns),
            || resample(&paint.fill, &rows, &columns),
        );
        let texels = Window { y0, y1, x0, x1 };
        let image = shares.par_like(|at| {
            let [r, g, b, a] = image[texels.at(at)].map(f32::from);
            let [keep, add, mix] = shares[at];
            let alpha = keep * a / 255.0 + add;
            if alpha <= NOTHING {
                return [0; 4];
            }
            let [r, g, b] = blend([r, g, b], fill[at].map(|v| 255.0 * v), mix);
            [r, g, b, 255.0 * alpha].map(|v| (v + 0.5).clamp(0.0, 255.0) as u8)
        });
        Some(Patch {
            place: self.layer.place_of(texels),
            image,
        })
    }
}

/// One lock and what lies around it.
struct Cells<'a> {
    painter: &'a Painter<'a>,
    window: Window,
    rank: usize,
    own: Mask,
    /// Its loose bits, beside which nothing goes on out of sight.
    scraps: Mask,
    /// The other locks and the cap.
    other: Mask,
    cap: Mask,
    ranks: Grid<usize>,
    level: Grid<u8>,
    alpha: Gray,
    firm: Gray,
    skin: Gray,
    cover: Gray,
    roof: Mask,
    /// How far each cell is from the lock, where, and the level of the lock
    /// there.
    gap: Grid<f64>,
    near: Grid<(usize, usize)>,
    nearest: Grid<u8>,
    /// The way its hair runs, either way along it.
    flow: Grid<DVec2>,
}

/// How far up a lock goes on under the hair it comes out from.
const fn rise(hang: &Hang) -> f64 {
    if hang.hidden > 0.05 || hang.still {
        UP
    } else {
        ROOT
    }
}

fn highest(of: &Grid<f64>) -> f64 {
    of.data().iter().copied().fold(0.0, f64::max)
}

impl<'a> Cells<'a> {
    fn of(painter: &'a Painter<'a>, name: u32, hang: &Hang) -> Option<Self> {
        let draft = painter.draft;
        let face = draft.face;
        let id = name as i32;
        let own = draft
            .locks
            .zip(&draft.alpha, |&held, &a| held == id && a > 0.0);
        if own.count() < 4 {
            return None;
        }
        let window = around(&own, (HIDE * face).max(rise(hang) * face) + 4.0)?;
        let own = own.crop(window);
        let locks = draft.locks.crop(window);
        let bits = label(&own, true);
        let areas = bits.areas();
        let most = areas.iter().copied().max().unwrap_or(0);
        let whole = |area: usize| area == most || area as f64 >= SCRAP * face * face;
        let (gap, near) = sample::nearest(&own.not());
        let level = draft.level.crop(window);
        Some(Self {
            painter,
            window,
            rank: draft.rank[name as usize],
            scraps: bits.mask_where(|bit| !whole(areas[bit - 1])),
            other: locks.map(|&held| held != id && held != 0),
            cap: locks.map(|&held| held <= 0),
            ranks: painter.rank.crop(window),
            nearest: near.map(|&at| level[at]),
            level,
            alpha: draft.alpha.crop(window),
            firm: painter.firm.crop(window),
            skin: draft.skin.crop(window),
            cover: painter.cover.crop(window),
            roof: draft.roof.crop(window),
            gap,
            near,
            flow: grain(&own, &draft.flow.crop(window), face),
            own,
        })
    }

    /// How much skin or clothes lie over what is at `level`.
    fn veil(&self, level: u8, at: (usize, usize)) -> f32 {
        match level {
            TOP => 0.0,
            REAR => self.skin[at],
            _ => self.cover[at],
        }
    }

    /// Whether another lock there lies over what this one has at `level`.
    fn over(&self, level: u8, at: (usize, usize)) -> bool {
        let height = (Reverse(self.level[at]), self.ranks[at]);
        self.other[at] && height > (Reverse(level), self.rank)
    }

    /// What share of its reach each cell has towards the tip. What goes on
    /// beside that grows as slim as the lock.
    fn slims(&self) -> Grid<f64> {
        let far = self.painter.draft.far.crop(self.window);
        let end = End::of(&self.own, &far);
        // Its soft edge, which has none, is as far as what lies next to it.
        maximum(&far, (5, 5)).map(|&far| {
            if end.blunt {
                1.0
            } else {
                smoothstep((end.tip - far) / TAPER)
            }
        })
    }

    /// Where it goes on beneath other hair, and how far.
    fn border(&self, hang: &Hang) -> Edging {
        let draft = self.painter.draft;
        let (face, (h, w)) = (draft.face, self.own.shape());
        let corner = dvec2(self.window.x0 as f64, self.window.y0 as f64);
        let guide = hang.guide.iter();
        let guide: Vec<_> = guide
            .map(|&p| (p - draft.origin) / draft.step - corner)
            .collect();
        let above = above_start(&guide, hang, face);
        let thick = highest(&sample::inset(&self.own));
        let (up, side) = (rise(hang) * face, (SIDE * face).min(2.0 * thick));
        let free = self.own.not();
        let inside = towards(&free, face);
        let crossing = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if self.own[at] {
                inside(at).dot(self.flow[at]).abs()
            } else {
                0.0
            }
        });
        let body = draft.body.crop(self.window);
        let slims = self.slims();
        let overhead = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            self.roof[at] && (!self.other[at] || self.firm[at] <= 0.5)
        });
        let overhead = grown(&overhead, 1);
        let most = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            // Hair that rests shows wherever a lock before it swings away.
            if hang.still {
                return if body[at] < 0.5 { up } else { side };
            }
            let through = smoothstep((crossing[at] - 0.3) / 0.4);
            // Hair that was supplied behind another layer often just stops.
            let far_up = if overhead[at] {
                (UP * face).max(side)
            } else if above(dvec2(x as f64, y as f64)) {
                up.max(side)
            } else {
                side
            };
            // Another layer of hair was drawn apart from this one, whose own
            // outline shows how wide the lock is there.
            let aside = if overhead[at] { 0.0 } else { side };
            (aside + (far_up - aside) * through) * slims[at]
        });
        Edging {
            cells: self.own.and(&grown(&free, 1)).and_not(&self.scraps),
            most,
            crossing,
            widens: WIDENS[0],
            least: LEAST * face,
        }
    }

    /// How far each cell is from the lock without leaving what covers it, so
    /// that nothing carries on across an opening. Right up to `most`.
    fn reach(&self, bare: &Mask, most: f64) -> Grid<f64> {
        let front = self.painter.draft.front;
        let passing = bare.like(|at| {
            let lies_over = self.level[at] < self.nearest[at] || self.ranks[at] > self.rank;
            self.own[at]
                || self.other[at] && lies_over && self.firm[at] > 0.5
                || self.roof[at]
                || self.cap[at] && self.alpha[at] > 0.5
                || front && bare[at]
        });
        let start = |at: usize| self.own.data()[at].then_some(0.0);
        let (reach, _) = distance_up_to(most / 0.96 + 1.0, &passing, |_| 1.0, start);
        reach.zip(&self.gap, |&through, &gap| gap.max(0.96 * through))
    }

    /// Where `bare` skin and clothes come close to the hair, and where it goes
    /// on beneath them.
    fn beyond(&self, bare: &Mask) -> [Mask; 2] {
        let draft = self.painter.draft;
        let (face, (h, w)) = (draft.face, bare.shape());
        if !draft.front || !bare.any() {
            return [(); 2].map(|()| Mask::new(h, w, false));
        }
        let locks = draft.locks.crop(self.window);
        let hair = locks.zip(&self.alpha, |&held, &a| held > 0 && a > 0.5);
        let hair = far_from(&hair);
        let edge = sample::nearest_cell(bare);
        let shore = draft.shore[usize::from(BOTTOM)].crop(self.window);

        // Clear of the figure's outline, or farther from it than the hair is.
        let inside = |at: (usize, usize)| {
            let hair = shore[self.near[at]] + 0.5 * self.gap[at] - 1.0;
            shore[at] > SHORE * face || shore[at] > hair
        };
        let close = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let goes_on = hair[edge[at]] <= 0.05 * face && !self.scraps[self.near[at]];
            bare[at] && goes_on && inside(at)
        });

        let on = |fits: &dyn Fn((usize, usize)) -> bool, cover: &Mask| {
            let ends = self.own.and_not(&self.scraps);
            let ends = Mask::from_fn(h, w, |y, x| ends[(y, x)] && fits((y, x)));
            // Not so far that it could come out beside the clothes.
            let out = |at, gone: f64| shore[at] < (0.6 * gone).min(SHORE * face);
            let cover = cover.and_not(&self.own);
            run_on(&ends, &cover, &self.flow, (HIDE * face, face), out)
        };
        let under = draft.under.crop(self.window);
        // A strand drawn to its tip over the neck does not go on from there.
        let slims = self.slims();
        let goes_on = |at| under[at] && slims[at] == 1.0;
        let lowest = on(&|at| self.level[at] == BOTTOM || goes_on(at), bare);
        let skin = self.skin.map(|&a| a > 0.5);
        let rear = on(&|at| self.level[at] == REAR && !under[at], &skin);
        [close, lowest.or(&rear)]
    }

    /// Its paint carried on that far over the window, and the ink of its
    /// lines.
    fn paint(&self, bare: &Mask, farthest: f64) -> (Fill, [f32; 3]) {
        let draft = self.painter.draft;
        let face = draft.face;
        let solid = self.own.zip(&self.alpha, |&own, &a| own && a > 0.9);
        // Without its soft edge and the ink along a cut.
        let rim = solid.like(|at| !self.own[at] && (self.other[at] || self.cap[at] || bare[at]));
        let (rim, step) = (far_from(&rim), (0.008 * face).max(1.5));
        let count = self.own.count() as f64;
        let clean = [2.5, 1.0, 0.4].into_iter().find_map(|steps| {
            let clean = solid.zip(&rim, |&on, &rim| on && rim > steps * step + 1.2);
            (clean.count() as f64 > (0.12 * count).max(12.0)).then_some(clean)
        });
        let clean = clean.unwrap_or_else(|| solid.clone());
        let clean = if clean.any() { clean } else { self.own.clone() };
        let rgb = draft.rgb.crop(self.window);
        let line = draft.line.crop(self.window);
        let inked = solid.zip(&line, |&on, &line| on && line > 0.35);
        let ink = if inked.count() > 20 {
            median_rgb(&rgb.select(&inked))
        } else {
            median_rgb(&rgb.select(&clean)).map(|v| 0.45 * v)
        };
        let fill = Fill::of(&rgb, clean, &self.flow, &self.gap, [face, farthest]);
        (fill, ink)
    }

    /// Its softened share of the cells.
    fn share(&self, name: u32) -> Option<Gray> {
        let (held, share) = self.painter.draft.shares.get(&(name as i32))?;
        Some(self.own.like(|(y, x)| {
            let (y, x) = (self.window.y0 + y, self.window.x0 + x);
            if (held.y0..held.y1).contains(&y) && (held.x0..held.x1).contains(&x) {
                share[(y - held.y0, x - held.x0)]
            } else {
                0.0
            }
        }))
    }
}

/// A lock and how it goes on out of sight.
struct Lock<'a> {
    cells: Cells<'a>,
    /// Its softened share of the cells, for a cut without steps.
    share: Option<Gray>,
    /// Where it also hides beneath the neck and the clothes.
    beneath: Mask,
    apart: Mask,
    reach: Grid<f64>,
    /// How far it goes on sideways beneath skin and clothes.
    hide: Grid<f64>,
    border: Edging,
    beside: Mask,
    onward: Mask,
    fill: Fill,
    ink: [f32; 3],
}

impl<'a> Lock<'a> {
    fn of(painter: &'a Painter<'a>, name: u32, hang: &Hang) -> Option<Self> {
        let cells = Cells::of(painter, name, hang)?;
        let (draft, window) = (painter.draft, cells.window);
        let bare = cells.cover.map(|&a| a > 0.5);
        let border = cells.border(hang);
        let edges = (&cells.gap, &cells.near);
        let hide = spill((&cells.own, &bare), edges, &cells.flow, draft.face);
        let [beside, onward] = cells.beyond(&bare);
        let farthest = if onward.any() {
            HIDE * draft.face
        } else {
            highest(&hide).max(highest(&border.most))
        };
        let (fill, ink) = cells.paint(&bare, farthest + WEB * draft.face);
        let under = draft.under.crop(window);
        Some(Self {
            share: cells.share(name),
            beneath: cells.near.map(|&at| under[at]),
            apart: draft.apart.crop(window),
            reach: cells.reach(&bare, highest(&hide)),
            hide,
            border,
            beside,
            onward,
            fill,
            ink,
            cells,
        })
    }

    /// Where the lock goes on out of sight behind skin or clothes.
    fn hidden(&self, level: u8) -> Mask {
        let cells = &self.cells;
        let fine = cells.painter.draft.fine;
        cells.own.like(|at| {
            let gap = cells.gap[at];
            if cells.own[at] || cells.nearest[at] == TOP && !self.onward[at] {
                return false;
            }
            if level < BOTTOM {
                return cells.nearest[at] == level && cells.skin[at] > 0.04 && gap <= SEAM * fine;
            }
            let below = cells.nearest[at] == BOTTOM || self.beneath[at];
            let veil = if below {
                cells.cover[at]
            } else {
                cells.skin[at]
            };
            self.onward[at]
                || self.beside[at]
                    && self.hide[at] >= 0.0
                    && (self.reach[at] <= self.hide[at] || gap <= 3.0 * fine)
                    && veil > 0.04
                    && (veil > 0.5 || gap <= 3.0 * fine)
        })
    }

    /// How deep what it has in `held` goes on beneath `hair`, and where
    /// beneath skin or clothes. A lock that lies `over` these ends there in the
    /// tips that it is drawn with.
    fn flaps(&self, level: u8, held: &Mask, hair: &Mask, over: bool) -> (Grid<f64>, Mask) {
        let cells = &self.cells;
        let (face, fine) = (cells.painter.draft.face, cells.painter.draft.fine);
        let cover = cells.own.like(|at| hair[at] || cells.veil(level, at) > 0.5);
        let cover = morph::close(&cover, &morph::square(3), 1);
        let mut border = Edging {
            cells: self.border.cells.and(held),
            most: self.border.most.clone(),
            crossing: self.border.crossing.clone(),
            widens: WIDENS[0],
            least: LEAST * face,
        };
        let flap = border.flap(&cover, &cells.gap, &cells.near);
        let flap = hair.zip(&flap, |&on, &deep| if on { deep } else { 0.0 });
        if level == TOP {
            return (flap, cells.own.like(|_| false));
        }
        border.most = flap.map(|_| HIDE * face);
        if over {
            border.most = cells.slims().map(|&slims| HIDE * face * slims);
            border.least = 0.0;
        }
        border.widens = WIDENS[1];
        let slim = border.flap(&cover, &cells.gap, &cells.near);
        let hidden = self.hidden(level);
        let hidden = cells.own.like(|at| {
            let close = self.onward[at] || !over && cells.gap[at] <= SEAM * fine;
            hidden[at] && (slim[at] > 0.0 || close)
        });
        (flap, hidden)
    }

    /// Where it dips under what its piece at `level` lies over, so that its
    /// strands do not come apart there.
    fn joint(&self, level: u8, own: &Mask) -> Mask {
        let cells = &self.cells;
        let face = cells.painter.draft.face;
        let deeper = cells
            .own
            .like(|at| cells.own[at] && cells.level[at] > level && !self.apart[at]);
        let far = (LAPPING * face, face);
        let joint = run_on(own, &deeper, &cells.flow, far, |_, _| false);
        // Not strand by strand.
        let joint = blur(&joint.or(own).to_gray(), ROUND * face);
        deeper.zip(&joint, |&deeper, &share| deeper && share > 0.5)
    }

    /// The lock's picture at one level.
    fn paint(&self, level: u8) -> Option<Paint> {
        let pass = Pass::of(self, level)?;
        let cells = &self.cells;
        let texels = cells.own.like(|at| {
            if cells.own[at] {
                pass.held(at)
            } else if pass.on[at] {
                pass.out_of_sight(at)
            } else {
                pass.beneath(at)
            }
        });
        let mut paint = Paint {
            window: cells.window,
            keep: texels.map(|texel| texel.keep),
            add: texels.map(|texel| texel.add),
            fill: texels.map(|texel| texel.fill),
            mix: texels.map(|texel| texel.mix),
        };
        pass.close_holes(&mut paint);
        Some(paint)
    }

    /// `on` with a smooth outline where there is `room` for it, in one piece
    /// with the lock, and how much of it and the `flap` can be seen. `clear`
    /// cells count in full.
    fn outlined(
        &self,
        on: &Mask,
        flap: &Grid<f64>,
        room: impl Fn((usize, usize)) -> bool,
        clear: impl Fn((usize, usize)) -> bool,
    ) -> (Mask, Gray) {
        let cells = &self.cells;
        let (face, fine) = (cells.painter.draft.face, cells.painter.draft.fine);
        let (h, w) = on.shape();
        let all = cells.own.or(on);
        let web = (0.5 * WEB * face).round() as usize;
        let web = morph::close(&all, &morph::ellipse(web), 1);
        let web = Mask::from_fn(h, w, |y, x| all[(y, x)] || web[(y, x)] && room((y, x)));
        let body = blur(&web.to_gray(), ROUND * face);
        let on = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let inside = body[at] > 0.5 && (on[at] || room(at));
            // A corner of the seam would stick out.
            let seam = cells.gap[at] <= 1.5 || body[at] > 0.35 && cells.gap[at] <= SEAM * fine;
            !cells.own[at] && (inside || on[at] && seam)
        });
        // Nothing sticks out where the lock's outline meets that of its cover.
        let all = cells.own.or(&on);
        let nub = morph::ellipse(((NUB * face).round() as usize).max(2));
        let even = morph::open(&all, &nub, 1).or(&self.onward);
        let on = on.and(&even);
        let seen = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            match (cells.own[at], on[at]) {
                (true, _) => 1.0,
                (_, true) if clear(at) => 1.0,
                (_, true) => cells.firm[at],
                _ => flap[at].clamp(0.0, 1.0) as f32,
            }
        });
        let all = label(&on.or(&cells.own), true);
        let joined = all.counts(&cells.own);
        let on = on.zip(&all.map, |&on, &name| on && joined[name as usize - 1] > 0);
        // A bare touch is no border.
        let parts = label(&on.zip(&cells.gap, |&on, &gap| on && gap > 1.5), true);
        let touching = parts.counts(&cells.gap.map(|&gap| gap > 1.5 && gap <= 2.9));
        let onward = parts.counts(&self.onward);
        let on = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let wide = |name: u32| {
                let part = name as usize - 1;
                touching[part] as f64 >= 0.1 * face || onward[part] > 0
            };
            on[at] && (cells.gap[at] <= 1.5 || wide(parts.map[at]))
        });
        (on, seen)
    }
}

/// One cell of a [`Paint`].
#[derive(Clone, Copy)]
struct Texel {
    keep: f32,
    add: f32,
    fill: [f32; 3],
    mix: f32,
}

impl Texel {
    /// With that share of `ink` laid over it.
    fn inked(mut self, ink: [f32; 3], share: f32) -> Self {
        let all = 1.0 - (1.0 - self.mix) * (1.0 - share);
        if share > 0.0 {
            self.fill = blend(self.fill, ink, share / all);
        }
        self.mix = all;
        self
    }
}

/// What a lock shows at one level.
struct Pass<'a> {
    lock: &'a Lock<'a>,
    level: u8,
    /// Whether this is under neck and clothes and the lock has hair over them.
    rest: bool,
    own: Mask,
    /// How far each cell is from it, and from what of it hides all below.
    to_own: Grid<f64>,
    to_solid: Grid<f64>,
    joint: Mask,
    /// Other hair over the lock, and how deep it goes on beneath that.
    hair: Mask,
    flap: Grid<f64>,
    /// Where it goes on beneath skin or clothes, and how far that is.
    hidden: Mask,
    to_hidden: Grid<f64>,
    /// All of it that is out of sight, how much of a cell near its outline can
    /// be seen, and the same over the width of a line.
    on: Mask,
    edge: Gray,
    wide: Gray,
    /// Where it lies on a lock below it, how far inside those two, and its
    /// share there.
    lower: Mask,
    within: Grid<f64>,
    share: Option<&'a Gray>,
    /// Its paint carried on over all of this.
    fill: Rgb,
    drawn: Gray,
    /// How far inside the layer's own outline each cell lies.
    inner: Grid<f64>,
    shade: Option<Rgb>,
}

impl<'a> Pass<'a> {
    fn of(lock: &'a Lock<'a>, level: u8) -> Option<Self> {
        let cells = &lock.cells;
        let (painter, window) = (cells.painter, cells.window);
        let face = painter.draft.face;
        let own = cells
            .own
            .like(|at| cells.own[at] && cells.level[at] == level);
        let solid = cells.own.like(|at| own[at] && cells.alpha[at] > 0.9);
        // What a lock over neck and clothes hides beneath the face or, where
        // these cut it off, beneath them too.
        let rear = cells
            .own
            .like(|at| cells.own[at] && cells.level[at] == REAR);
        let rest = level == BOTTOM && rear.any();
        if !own.any() && !rest {
            return None;
        }
        let held = if rest { &own.or(&rear) } else { &own };
        let here = |at| cells.nearest[at] == level;
        let hair = cells.own.like(|at| {
            let covered = cells.over(level, at) && cells.firm[at] > 0.5 || cells.roof[at];
            here(at) && !cells.own[at] && covered
        });
        let (flap, hidden) = lock.flaps(level, held, &hair, rest);
        let on = hidden.and_not(&cells.own);
        if !own.any() && !on.any() {
            return None;
        }
        // What hides at rest, but for the gaps between tips.
        let veiled = |at| !rest && cells.veil(level, at) > 0.5;
        let room = |at: (usize, usize)| hidden[at] || veiled(at) || flap[at] > 0.0;
        let clear = |at: (usize, usize)| hidden[at] || cells.roof[at];
        let (on, seen) = lock.outlined(&on, &flap, room, clear);
        let soft = (0.007 * face).max(1.2);
        let lower = cells
            .own
            .like(|at| here(at) && cells.other[at] && !cells.cap[at] && !cells.over(level, at));
        let shows = cells
            .own
            .like(|at| cells.own[at] || on[at] || flap[at] > 0.0 || lower[at]);
        Some(Self {
            fill: lock.fill.along(&grown(&shows, 1), &cells.gap, face),
            lock,
            level,
            rest,
            to_own: far_from(&own),
            to_solid: far_from(&solid),
            share: lock.share.as_ref().filter(|_| own.any()),
            joint: lock.joint(level, &own),
            own,
            hair,
            flap,
            to_hidden: far_from(&hidden),
            hidden,
            on,
            edge: blur(&seen, soft),
            wide: blur(&seen, soft.max((LINE * face).max(1.2))),
            within: sample::inset(&lower.or(&cells.own)),
            lower,
            drawn: painter.draft.drawn.crop(window),
            inner: painter.inner.crop(window),
            shade: painter.shade.as_ref().map(|shade| shade.crop(window)),
        })
    }

    /// How much of a cell of its own it covers.
    fn opacity(&self, at: (usize, usize)) -> f32 {
        let cells = &self.lock.cells;
        let fine = cells.painter.draft.fine;
        let (alpha, veil) = (cells.alpha[at], cells.veil(self.level, at));
        // No light line between hair and the skin it goes under.
        if self.to_hidden[at] <= 2.5 * fine && self.to_solid[at] <= 3.5 * fine {
            1.0
        } else if veil > 0.04 {
            (alpha + veil).min(1.0)
        } else {
            alpha
        }
    }

    /// How much of a cell of the lock it covers, or nothing where it is not
    /// shown at this level.
    fn shown(&self, at: (usize, usize)) -> Option<f32> {
        let cells = &self.lock.cells;
        let (face, fine) = (cells.painter.draft.face, cells.painter.draft.fine);
        let (alpha, level) = (cells.alpha[at], cells.level[at]);
        let (to_own, to_hidden) = (self.to_own[at], self.to_hidden[at]);
        if self.own[at] {
            return Some(self.opacity(at));
        }
        if self.joint[at] {
            let ends = 1.0 - to_own / (LAPPING * face);
            return Some(alpha * ends.clamp(0.0, 1.0) as f32);
        }
        if level > self.level {
            let ends = (2.4 * fine - to_own) / (1.4 * fine);
            return (to_own <= 3.0 * fine).then(|| alpha * ends.clamp(0.0, 1.0) as f32);
        }
        let behind = self.rest && level == REAR && alpha > 0.95;
        let close = to_own <= 0.04 * face
            || behind && to_hidden <= 0.03 * face
            || self.rest && to_hidden <= 2.5 * fine;
        // Nor one where it goes on beneath the clothes.
        let whole = to_hidden <= 2.5 * fine;
        close.then_some(if whole { 1.0 } else { alpha })
    }

    /// How far the drawing's colour is not to be trusted, because it is faint.
    fn unsure(&self, at: (usize, usize)) -> f32 {
        1.0 - smoothstep_f32((self.lock.cells.alpha[at] - 0.35) / 0.4)
    }

    fn blank(&self, at: (usize, usize)) -> Texel {
        Texel {
            keep: 0.0,
            add: 0.0,
            fill: self.fill[at],
            mix: 0.0,
        }
    }

    /// A cell of the lock itself.
    fn held(&self, at: (usize, usize)) -> Texel {
        let cells = &self.lock.cells;
        let fine = cells.painter.draft.fine;
        let mut texel = self.blank(at);
        let Some(shown) = self.shown(at) else {
            return texel;
        };
        let drawn = self.drawn[at];
        if drawn > 0.0 {
            texel.keep = (shown / drawn).min(1.0);
        }
        texel.add = shown - texel.keep * drawn;
        if shown > cells.alpha[at] + 0.01 {
            // Of an even opacity, whatever that of the drawing is.
            (texel.keep, texel.add) = (0.0, shown);
            texel.mix = self.unsure(at);
        }
        if self.level > TOP {
            // The outline it was cut along is no part of it.
            let cut = 1.0 - smoothstep((self.to_hidden[at] - 1.2 * fine) / (2.0 * fine));
            texel.mix = texel.mix.max(cut as f32);
        }
        texel
    }

    /// A cell beside the lock, with its colour carried on.
    fn beside(&self, at: (usize, usize)) -> Texel {
        let cells = &self.lock.cells;
        let draft = cells.painter.draft;
        let away = (cells.gap[at] - 2.2 * draft.fine) / (0.012 * draft.face).max(1.5);
        Texel {
            mix: (away.clamp(0.0, 1.0) as f32).max(self.unsure(at)),
            ..self.blank(at)
        }
    }

    /// A cell that lies beneath other hair or on a lock below.
    fn beneath(&self, at: (usize, usize)) -> Texel {
        let cells = &self.lock.cells;
        let (face, fine) = (cells.painter.draft.face, cells.painter.draft.fine);
        let (firm, deep) = (cells.firm[at], self.flap[at]);
        let mut texel = self.beside(at);
        if let Some(share) = self.share.filter(|_| self.lower[at]) {
            // Its cut edge fades out over the hair below, which shows the same
            // paint there.
            let ends = smoothstep(self.within[at] / (0.03 * face)) as f32;
            texel.add = (2.0 * share[at]).min(1.0) * firm * ends;
        }
        if deep <= 0.0 {
            return texel;
        }
        let held = if cells.roof[at] { 1.0 } else { firm };
        texel.add = texel.add.max(deep.min(1.0) as f32 * held);
        // It ends in an inked edge like any other lock.
        let aside = 1.0 - self.lock.border.crossing[cells.near[at]].powi(2);
        let line = 1.0 - smoothstep((deep - 0.5) / (2.2 * LINE * face));
        let line = aside * line * smoothstep((cells.gap[at] - EDGE * fine) / (0.02 * face));
        texel.inked(self.lock.ink, 0.85 * line as f32)
    }

    /// A cell that goes on out of sight.
    fn out_of_sight(&self, at: (usize, usize)) -> Texel {
        let cells = &self.lock.cells;
        let (face, fine) = (cells.painter.draft.face, cells.painter.draft.fine);
        let (gap, hidden, edge) = (cells.gap[at], self.hidden[at], self.edge[at]);
        let far = gap > EDGE * fine;
        let mut texel = self.beside(at);
        texel.add = if far {
            smoothstep_f32((edge - 0.62) / 0.3)
        } else {
            let whole = gap > SEAM * fine || self.inner[at] > 2.5 * fine || hidden;
            let rim = if hidden && gap <= 1.5 * fine {
                1.0
            } else {
                smoothstep_f32((edge - 0.05) / 0.35)
            };
            rim * if whole { 1.0 } else { cells.firm[at] }
        };
        if hidden {
            texel.mix = 1.0;
            if let Some(shade) = &self.shade {
                let deep = smoothstep((gap / face - 0.02) / 0.05) as f32;
                texel.fill = blend(texel.fill, shade[at], deep);
            }
        }
        if !far {
            return texel;
        }
        let line = 1.0 - smoothstep_f32((self.wide[at] - 0.70) / 0.28);
        let line = 0.85 * line * smoothstep((gap - EDGE * fine) / (0.02 * face)) as f32;
        texel.inked(self.lock.ink, line)
    }

    /// Fills the holes where the outline of what covers it ran.
    fn close_holes(&self, paint: &mut Paint) {
        let cells = &self.lock.cells;
        let ((h, w), drawn) = (self.own.shape(), &self.drawn);
        let open = cells
            .own
            .like(|at| paint.keep[at] * drawn[at] + paint.add[at] < 0.95);
        let holes = label(&open, false);
        let areas = holes.areas();
        let most = PI * (0.5 * WEB * cells.painter.draft.face).powi(2);
        for (i, part) in holes.windows().into_iter().enumerate() {
            let inside = part.y0 > 0 && part.x0 > 0 && part.y1 < h && part.x1 < w;
            if !inside || areas[i] as f64 > most {
                continue;
            }
            let hole = holes.map.crop(part).map(|&name| name as usize == i + 1);
            for (y, x) in hole.points() {
                let at = (part.y0 + y, part.x0 + x);
                let above = cells.own[at] && cells.level[at] < self.level && cells.alpha[at] > 0.9;
                if above || self.hair[at] || cells.veil(self.level, at) > 0.04 {
                    paint.add[at] = 1.0 - paint.keep[at] * drawn[at];
                    paint.mix[at] = 1.0;
                }
            }
        }
    }
}

/// How far hair goes on sideways beneath what cuts it off, by the length of
/// the cut and as far as it runs along it. Below 0 beside a strand that goes
/// right through.
fn spill(
    (own, cover): (&Mask, &Mask),
    (gap, near): (&Grid<f64>, &Grid<(usize, usize)>),
    flow: &Grid<DVec2>,
    face: f64,
) -> Grid<f64> {
    let edge = own.and(&grown(cover, 1));
    let cuts = label(&edge, true);
    let lengths = cuts.areas();
    let into = towards(cover, face);
    let crossing = |at: (usize, usize)| into(at).dot(flow[at]).abs();
    // The same for the hair near each other, or a single strand would leave a
    // gap that widens with the distance.
    let sum = own.par_like(|at| if edge[at] { crossing(at) as f32 } else { 0.0 });
    let count = edge.map(|&on| f32::from(u8::from(on)));
    let [sum, count] = [sum, count].map(|of| blur(&of, 0.03 * face));
    // How far, and the way in for a strand that goes right through.
    let border = own.and(&grown(&own.not(), 1));
    let spills = own.par_like(|at| {
        if !border[at] {
            return (0.0, None);
        }
        let length = match cuts.map[at] {
            0 => 0.0,
            name => lengths[name as usize - 1] as f64,
        };
        let far = (1.1 * length).clamp(0.03 * face, HIDE * face);
        if length >= WIDE * face {
            return (far, None);
        }
        let through = if count[at] > 1e-3 {
            f64::from(sum[at] / count[at])
        } else {
            crossing(at)
        };
        let along = 1.0 - smoothstep((through - 0.35) / 0.4);
        (along * far, (through > 0.5).then(|| into(at)))
    });
    own.par_like(|(y, x)| {
        let (gap, from) = (gap[(y, x)], near[(y, x)]);
        if gap == 0.0 || gap > HIDE * face {
            return 0.0;
        }
        let (far, way) = spills[from];
        let away = dvec2(x as f64 - from.1 as f64, y as f64 - from.0 as f64);
        if way.is_some_and(|way| way.perp_dot(away).abs() > 1.5) {
            -1.0
        } else {
            far
        }
    })
}

/// The way from any cell into `there`, square to its outline.
fn towards(there: &Mask, face: f64) -> impl Fn((usize, usize)) -> DVec2 {
    let (h, w) = there.shape();
    let soft = there.map(|&on| f32::from(u8::from(on)));
    let soft = blur(&soft, (0.012 * face).max(1.5));
    let nearest = sample::nearest_cell(&there.not());
    move |(y, x)| {
        let step = |a, b| f64::from(soft[b] - soft[a]);
        let slope = dvec2(
            step((y, x.saturating_sub(1)), (y, (x + 1).min(w - 1))),
            step((y.saturating_sub(1), x), ((y + 1).min(h - 1), x)),
        );
        if slope.length() > 1e-3 {
            return slope.normalize();
        }
        let (to_y, to_x) = nearest[(y, x)];
        dvec2(to_x as f64 - x as f64, to_y as f64 - y as f64).normalize_or_zero()
    }
}

/// Where the strands of `own` that run into `there` go straight on, for `far`
/// cells or until `ends` says so of a cell that far on.
fn run_on(
    own: &Mask,
    there: &Mask,
    flow: &Grid<DVec2>,
    (far, face): (f64, f64),
    ends: impl Fn((usize, usize), f64) -> bool,
) -> Mask {
    let (h, w) = own.shape();
    let cell = |p: DVec2| {
        let p = p.round();
        let within = p.x >= 0.0 && p.y >= 0.0 && p.x < w as f64 && p.y < h as f64;
        within.then_some((p.y as usize, p.x as usize))
    };
    let place = |(y, x): (usize, usize)| dvec2(x as f64, y as f64);
    let edge = own
        .and(&morph::dilate(there, &morph::square(3), 1))
        .points();
    let mut on = Mask::new(h, w, false);
    if edge.is_empty() {
        return on;
    }
    let out = towards(there, face);
    let way = |&at: &(usize, usize)| (place(at), flow[at] * flow[at].dot(out(at)));
    let ways: Vec<_> = edge.iter().map(way).collect();
    for at in edge {
        let near = |&(p, way): &(DVec2, DVec2)| {
            let gap = p.distance_squared(place(at)) / (0.04 * face).powi(2);
            (gap < 4.0).then(|| (-0.5 * gap).exp() * way)
        };
        let way = ways.iter().filter_map(near).sum::<DVec2>();
        let way = way.normalize_or_zero();
        // Less far where it hardly crosses, without a jump from strand to
        // strand.
        let far = far * smoothstep((way.dot(out(at)) - 0.05) / 0.4);
        for step in 1..(2.0 * far) as usize {
            let gone = 0.5 * step as f64;
            match cell(place(at) + gone * way) {
                Some(at) if !ends(at, gone) => on[at] = true,
                _ => break,
            }
        }
    }
    morph::close(&on, &morph::square(5), 1).and(there)
}

/// Whether a cell lies up from where the line of a lock comes into view.
fn above_start(guide: &[DVec2], hang: &Hang, face: f64) -> impl Fn(DVec2) -> bool {
    let along = line_lengths(guide);
    let last = guide.len() - 1;
    let start = (hang.hidden * face).min(0.98 * along[last]);
    let start = along.partition_point(|&at| at < start).min(last - 1);
    let from = guide[start];
    let way = (guide[(start + 4).min(last)] - from).normalize_or_zero();
    move |p| (p - from).dot(way) < 0.02 * face
}

/// The way the hair of a lock runs, smoothed, and without the edge of `own`,
/// whose outline hides it.
fn grain(own: &Mask, flow: &Grid<DVec2>, face: f64) -> Grid<DVec2> {
    let inner = sample::inset(own);
    let weight = inner.map(|&deep| if deep > 0.03 * face { 1.0 } else { 0.02 });
    let weight = weight.zip(own, |&w, &own| if own { w } else { 0.0 });
    // Twice the angle, as a stroke runs either way.
    let part = |of: fn(DVec2) -> f64| {
        let part = flow.zip(&weight, |&way, &w| (w * of(way)) as f32);
        blur(&part, 0.03 * face)
    };
    let (x, y) = par::join(
        || part(|way| way.x * way.x - way.y * way.y),
        || part(|way| 2.0 * way.x * way.y),
    );
    x.zip(&y, |&x, &y| {
        DVec2::from_angle(0.5 * f64::from(y).atan2(f64::from(x)))
    })
}

/// The paint of a lock carried on over its window.
struct Fill {
    /// The cells whose paint is taken as it is.
    clean: Mask,
    /// Theirs mirrored at the edge, then only its tone.
    paint: Rgb,
    /// The way that the hair nearest to each cell runs.
    way: Grid<DVec2>,
}

impl Fill {
    /// The strokes go on along the `grain` as far as [`STROKES`], and at most
    /// `farthest`.
    fn of(
        rgb: &Rgb,
        clean: Mask,
        grain: &Grid<DVec2>,
        gap: &Grid<f64>,
        [face, farthest]: [f64; 2],
    ) -> Self {
        let (h, w) = clean.shape();
        let nearest = sample::nearest_cell(&clean.not());
        let away = Grid::par_from_fn(h, w, |y, x| {
            let near = nearest[(y, x)];
            dvec2(x as f64 - near.1 as f64, y as f64 - near.0 as f64)
        });
        let out = away.map(|away| away.normalize_or_zero().as_vec2().to_array());
        let out = resample::gaussian(&out, 0.02 * face);
        let way = nearest.map(|&at| grain[at]);
        let mirrored = Grid::par_from_fn(h, w, |y, x| {
            let at = (y, x);
            if gap[at] > farthest {
                return None;
            }
            let (out, way) = (Vec2::from(out[at]).as_dvec2().normalize_or_zero(), way[at]);
            let through = way.dot(out);
            // Back along the stroke, as far as it crosses the edge.
            let along = through / (through * through + 0.16) * (way - through * out);
            let back = dvec2(x as f64, y as f64) - 2.0 * (away[at] + away[at].length() * along);
            let back = back.round();
            let within = back.x >= 0.0 && back.y >= 0.0 && back.x < w as f64 && back.y < h as f64;
            within.then_some((back.y as usize, back.x as usize))
        });
        let known = |at: &Option<(usize, usize)>| at.is_some_and(|at| clean[at]);
        let known = blur(&mirrored.map(|at| f32::from(u8::from(known(at)))), 1.5);
        let weight = blur(&clean.to_gray(), 1.0);
        let weight = weight.zip(&clean, |&w, &clean| if clean { w } else { 0.0 });
        let tone = sample::spread(rgb, &weight);
        let paint = clean.par_like(|at| {
            let near = mirrored[at].map_or(tone[at], |from| {
                let deep = smoothstep((gap[at] / face - STROKES) / 0.05) as f32;
                blend(tone[at], rgb[from], known[at] * (1.0 - deep))
            });
            let dim = 1.0 - 0.12 * (gap[at] / (0.05 * face)).clamp(0.0, 1.0) as f32;
            near.map(|v| v * dim)
        });
        Self { clean, paint, way }
    }

    /// The same drawn out along the hair in `these` cells, or bits of its ink
    /// would lie about.
    fn along(&self, these: &Mask, gap: &Grid<f64>, face: f64) -> Rgb {
        const STEPS: i32 = 7;
        self.clean.par_like(|at| {
            if self.clean[at] || !these[at] {
                return self.paint[at];
            }
            let step = (0.05 * face).min(3.0 + gap[at]) / f64::from(STEPS) * self.way[at];
            let mut sum = [0.0; 3];
            for steps in -STEPS..=STEPS {
                let p = dvec2(at.1 as f64, at.0 as f64) + f64::from(steps) * step;
                let read = sample::at_rgb(&self.paint, p.y, p.x, Edge::Nearest);
                for (sum, v) in sum.iter_mut().zip(read) {
                    *sum += v as f32 / (2 * STEPS + 1) as f32;
                }
            }
            sum
        })
    }
}
