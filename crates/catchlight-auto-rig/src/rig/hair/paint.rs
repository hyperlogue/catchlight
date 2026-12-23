//! Paints each lock on under what covers it, so that nothing opens up where
//! they part. Laid over each other at rest, the pieces give the drawing.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use glam::{DVec2, dvec2};

use super::draft::{BOTTOM, CAP, Draft, End, REAR, TOP};
use super::flap::Border as Edging;
use super::paths::distance_up_to;
use super::shade::Shade;
use super::sheet::Head;
use super::stacking::Hang;
use super::{far_from, grown, line_lengths, opened};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8, Window};
use crate::layers::Place;
use crate::ops::cv::{self, Border};
use crate::ops::filter::Edge;
use crate::ops::label::label;
use crate::ops::math::{median_rgb, smoothstep, smoothstep_f32};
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

/// Colours spread smoothly from where they have weight over all the rest.
pub fn spread(rgb: &Rgb, weight: &Gray) -> Rgb {
    let mut levels = vec![rgb.zip(weight, |&[r, g, b], &w| [r * w, g * w, b * w, w])];
    while let Some(fine) = levels.last().filter(|q| q.h().min(q.w()) > 2) {
        let (h, w) = fine.shape();
        let coarse = Grid::par_from_fn(h.div_ceil(2), w.div_ceil(2), |y, x| {
            let mut sum = [0.0; 4];
            for y in 2 * y..(2 * y + 2).min(h) {
                for x in 2 * x..(2 * x + 2).min(w) {
                    for (sum, v) in sum.iter_mut().zip(fine[(y, x)]) {
                        *sum += 0.25 * v;
                    }
                }
            }
            sum
        });
        levels.push(coarse);
    }
    let last = levels.last().map_or(&[][..], Grid::data);
    let all = last
        .iter()
        .fold([0.0; 4], |sum, q| std::array::from_fn(|k| sum[k] + q[k]));
    let mean = [0, 1, 2].map(|c| all[c] / all[3].max(1e-9));
    let shape = levels.last().map_or((0, 0), Grid::shape);
    let mut out: Rgb = Grid::new(shape.0, shape.1, mean);
    for fine in levels.iter().rev().skip(1) {
        let wide = cv::resize_linear(&out, (2 * out.h(), 2 * out.w()));
        out = Grid::par_from_fn(fine.h(), fine.w(), |y, x| {
            let ([r, g, b, w], up) = (fine[(y, x)], wide[(y, x)]);
            let share = (4.0 * w).clamp(0.0, 1.0);
            let own = [r, g, b].map(|v| v / w.max(1e-6));
            std::array::from_fn(|c| own[c] * share + up[c] * (1.0 - share))
        });
    }
    out
}

fn blur(grid: &Gray, sigma: f64) -> Gray {
    cv::gaussian_blur(grid, sigma, Border::Reflect101)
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
        pieces.sort_by_key(|piece| std::cmp::Reverse(piece.level));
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
        let alpha = Grid::from_fn(own.h(), own.w(), |y, x| {
            let at = (y, x);
            match (own[at], level[at]) {
                (true, _) => alpha[at],
                (false, TOP) => firm[at] * smoothstep(1.0 - gap[at] / fade) as f32,
                _ => 0.0,
            }
        });
        Some(Piece {
            lock: None,
            level: TOP,
            patch: self.render(&Paint::plain(draft, window, &alpha, &own))?,
        })
    }

    /// The hair to paint on what it lies on.
    pub fn laps(&self) -> Option<Patch> {
        let laps = &self.draft.laps;
        let window = around(laps, 1.0)?;
        let own = laps.crop(window);
        let drawn = self.draft.drawn.crop(window);
        let alpha = own.zip(&drawn, |&own, &a| if own { a } else { 0.0 });
        self.render(&Paint::plain(self.draft, window, &alpha, &own))
    }

    /// Hair for the head above each ear, whatever is painted there under the
    /// locks.
    pub fn temples(&self, stack: &Stack, head: &Head) -> Option<Patch> {
        let draft = self.draft;
        let (h, w) = draft.locks.shape();
        let places = Grid::par_from_fn(h, w, |y, x| head.at(draft.middle((y, x))));
        let mut on = Mask::new(h, w, false);
        for side in [-1.0, 1.0] {
            let ears = stack.layers.iter().filter(|l| l.tag.starts_with("ears"));
            let ear = super::sheet::opacity(ears, draft.origin, draft.step, (h, w));
            let ear = ear.zip(&places, |&a, p| if p.x * side > 0.0 { a } else { 0.0 });
            let shown: Vec<_> = ear.map(|&a| a > 0.5).points();
            if (shown.len() as f64) < 0.004 * draft.face * draft.face {
                continue;
            }
            let top = shown.iter().map(|&at| places[at].y);
            let top = top.fold(f64::INFINITY, f64::min);
            let upper = shown.iter().filter(|&&at| places[at].y < top + 0.20);
            let inner = upper.map(|&at| places[at].x * side);
            let inner = inner.fold(f64::INFINITY, f64::min);
            for (y, x, on) in on.cells_mut() {
                let (at, p) = ((y, x), places[(y, x)]);
                let hair = draft.locks[at] != 0 && draft.level[at] == TOP && draft.alpha[at] > 0.97;
                let near = p.y < top + 0.10 && p.y > top - 0.90;
                let near = near && p.x * side > (inner - 0.20).max(TEMPLE);
                *on |= near && (hair || ear[at] > 0.97);
            }
        }
        // None of it may come out on bare skin as the hair turns away.
        let bare = draft
            .skin
            .zip(&draft.drawn, |&skin, &hair| skin > 0.5 && hair < 0.5);
        let on = on.and_not(&grown(&bare, (SLIP * draft.face) as usize));
        let on = opened(&on, (0.03 * draft.face) as usize);
        let window = around(&on, 0.05 * draft.face + 3.0)?;
        let on = on.crop(window);
        let (locks, drawn) = (draft.locks.crop(window), draft.drawn.crop(window));
        let line = draft.line.crop(window);
        let plain = Mask::from_fn(on.h(), on.w(), |y, x| {
            let at = (y, x);
            locks[at] != 0 && drawn[at] > 0.9 && line[at] < 0.16
        });
        let plain = morph::erode(&plain, &morph::square(3), 1).to_gray();
        let tone = spread(&draft.rgb.crop(window), &plain);
        let soft = 0.02 * draft.face;
        self.render(&Paint {
            window,
            keep: Gray::new(on.h(), on.w(), 0.0),
            add: sample::inset(&on).map(|&deep| smoothstep(deep / soft) as f32),
            fill: tone.map(|rgb| rgb.map(|v| 0.86 * v)),
            mix: Gray::new(on.h(), on.w(), 1.0),
        })
    }

    /// Paints at the drawing's own detail, as far as anything shows.
    fn render(&self, paint: &Paint) -> Option<Patch> {
        let (draft, image) = (self.draft, &self.layer.image);
        let window = paint.window;
        let drawn = draft.drawn.crop(window);
        let shown = Mask::from_fn(drawn.h(), drawn.w(), |y, x| {
            let at = (y, x);
            paint.keep[at] * drawn[at] + paint.add[at] > NOTHING
        });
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
        let (h, w) = (y1 - y0, x1 - x0);
        let cell = |i: usize, from: usize| (i as f64 + 0.5) / by - 0.5 - from as f64;
        let out = Grid::par_from_fn(h, w, |y, x| {
            let [r, g, b, a] = image[(y0 + y, x0 + x)].map(f32::from);
            let (row, column) = (cell(y0 + y, window.y0), cell(x0 + x, window.x0));
            let read = |grid: &Gray| sample::at(grid, row, column, Edge::Nearest) as f32;
            let alpha = read(&paint.keep) * a / 255.0 + read(&paint.add);
            if alpha <= NOTHING {
                return [0; 4];
            }
            let mix = read(&paint.mix);
            let mut rgb = [r, g, b];
            if mix > 0.0 {
                let fill = sample::at_rgb(&paint.fill, row, column, Edge::Nearest);
                rgb = blend(rgb, fill.map(|v| 255.0 * v as f32), mix);
            }
            let [r, g, b] = rgb;
            [r, g, b, 255.0 * alpha].map(|v| (v + 0.5).clamp(0.0, 255.0) as u8)
        });
        let corner = self.layer.to_canvas(dvec2(x0 as f64, y0 as f64));
        let size = dvec2(w as f64, h as f64) / self.layer.texels_per_unit();
        Some(Patch {
            place: [corner.x, corner.y, size.x, size.y],
            image: out,
        })
    }
}

/// One lock and what lies around it.
struct Lock<'a> {
    painter: &'a Painter<'a>,
    window: Window,
    /// Its softened share of the cells, for a cut without steps.
    share: Option<Gray>,
    rank: usize,
    own: Mask,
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
    /// Where it also hides beneath the neck and the clothes.
    beneath: Mask,
    apart: Mask,
    /// The same distance without leaving what covers the lock, so that
    /// nothing carries on across an opening.
    reach: Grid<f64>,
    /// How far it goes on sideways beneath skin and clothes.
    hide: Grid<f64>,
    border: Edging,
    /// Where bare skin and clothes come close to the hair.
    beside: Mask,
    /// Where it goes on beneath them.
    onward: Mask,
    /// The way its hair runs, either way along it.
    flow: Grid<DVec2>,
    /// Its paint carried on over the window.
    fill: Rgb,
    ink: [f32; 3],
}

impl<'a> Lock<'a> {
    fn of(painter: &'a Painter<'a>, name: u32, hang: &Hang) -> Option<Self> {
        let draft = painter.draft;
        let face = draft.face;
        let id = name as i32;
        let up = if hang.hidden > 0.05 || hang.still {
            UP * face
        } else {
            ROOT * face
        };
        let mine = draft
            .locks
            .zip(&draft.alpha, |&held, &a| held == id && a > 0.0);
        if mine.count() < 4 {
            return None;
        }
        let window = around(&mine, (HIDE * face).max(up) + 4.0)?;
        let own = mine.crop(window);
        let (h, w) = own.shape();
        let locks = draft.locks.crop(window);
        let ranks = painter.rank.crop(window);
        let rank = draft.rank[name as usize];
        let other = locks.map(|&held| held != id && held != 0);
        let cap = locks.map(|&held| held <= 0);
        let (alpha, firm) = (draft.alpha.crop(window), painter.firm.crop(window));
        let (skin, cover) = (draft.skin.crop(window), painter.cover.crop(window));
        let (level, roof) = (draft.level.crop(window), draft.roof.crop(window));
        let (gap, near) = sample::nearest(&own.not());
        let nearest = near.map(|&at| level[at]);
        // Nothing goes on out of sight beside a loose scrap.
        let bits = label(&own, true);
        let areas = bits.areas();
        let most = areas.iter().copied().max().unwrap_or(0);
        let whole = |area: usize| area == most || area as f64 >= SCRAP * face * face;
        let scraps = bits.mask_where(|bit| !whole(areas[bit - 1]));
        let under = draft.under.crop(window);
        let beneath = near.map(|&at| under[at]);

        let to_cell = |p: DVec2| {
            let corner = dvec2(window.x0 as f64, window.y0 as f64);
            (p - draft.origin) / draft.step - corner
        };
        let guide: Vec<_> = hang.guide.iter().map(|&p| to_cell(p)).collect();
        let inset = sample::inset(&own);
        let thick = inset.data().iter().copied().fold(0.0, f64::max);
        let width = 2.0 * thick;
        let side = (SIDE * face).min(width);

        let flow = grain(&own, &draft.flow.crop(window), face);
        let free = own.not();
        let inside = towards(&free, face);
        let crossing = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if own[at] {
                inside(at).dot(flow[at]).abs()
            } else {
                0.0
            }
        });
        let body = draft.body.crop(window);
        // Beside the tip it grows as slim as the lock.
        let far = draft.far.crop(window);
        let end = End::of(&own, &far);
        let above = above_start(&guide, hang, face);
        let overhead = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let apart = |at: (usize, usize)| !other[at] || firm[at] <= 0.5;
            roof[at] && apart(at)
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
            let tip = if end.blunt {
                1.0
            } else {
                smoothstep((end.tip - far[at]) / TAPER)
            };
            (aside + (far_up - aside) * through) * tip
        });
        let border = Edging {
            cells: own.and(&grown(&free, 1)).and_not(&scraps),
            most,
            crossing,
            widens: WIDENS[0],
            least: LEAST * face,
        };
        let shore = draft.shore[usize::from(BOTTOM)].crop(window);
        let bare = cover.map(|&a| a > 0.5);
        let hide = spill((&own, &bare), (&gap, &near), &flow, face);
        let highest = |of: &Grid<f64>| of.data().iter().copied().fold(0.0, f64::max);
        let most = highest(&hide);
        let passing = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let lies_over = level[at] < nearest[at] || ranks[at] > rank;
            own[at]
                || other[at] && lies_over && firm[at] > 0.5
                || roof[at]
                || cap[at] && alpha[at] > 0.5
                || painter.draft.front && bare[at]
        });
        let start = |at: usize| own.data()[at].then_some(0.0);
        let (reach, _) = distance_up_to(most / 0.96 + 1.0, &passing, |_| 1.0, start);
        let reach = reach.zip(&gap, |&through, &gap| gap.max(0.96 * through));

        let mut onward = Mask::new(h, w, false);
        let beside = if painter.draft.front && bare.any() {
            let hair = locks.zip(&alpha, |&held, &a| held > 0 && a > 0.5);
            let hair = far_from(&hair);
            let (_, edge) = sample::nearest(&bare);

            // Clear of the figure's outline, or farther from it than the
            // hair is.
            let inside = |at: (usize, usize)| {
                shore[at] > SHORE * face || shore[at] > shore[near[at]] + 0.5 * gap[at] - 1.0
            };
            let close = Mask::from_fn(h, w, |y, x| {
                let at = (y, x);
                let goes_on = hair[edge[at]] <= 0.05 * face && !scraps[near[at]];
                bare[at] && goes_on && inside(at)
            });

            let on = |fits: &dyn Fn((usize, usize)) -> bool, cover: &Mask| {
                let ends = own.and_not(&scraps);
                let ends = Mask::from_fn(h, w, |y, x| ends[(y, x)] && fits((y, x)));
                // Not so far that it could come out beside the clothes.
                let out = |at, gone: f64| shore[at] < (0.6 * gone).min(SHORE * face);
                run_on(&ends, &cover.and_not(&own), &flow, (HIDE * face, face), out)
            };
            let lowest = |at| level[at] == BOTTOM || under[at];
            onward = on(&lowest, &bare);
            let skin = skin.map(|&a| a > 0.5);
            onward = onward.or(&on(&|at| level[at] == REAR && !under[at], &skin));
            close
        } else {
            Mask::new(h, w, false)
        };

        // The lock's paint without its soft edge and the ink along a cut.
        let solid = own.zip(&alpha, |&own, &a| own && a > 0.9);
        let rim = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            !own[at] && (other[at] || cap[at] || bare[at])
        });
        let (rim, step) = (far_from(&rim), (0.008 * face).max(1.5));
        let count = own.count() as f64;
        let clean = [2.5, 1.0, 0.4].into_iter().find_map(|steps| {
            let clean = solid.zip(&rim, |&on, &rim| on && rim > steps * step + 1.2);
            (clean.count() as f64 > (0.12 * count).max(12.0)).then_some(clean)
        });
        let clean = clean.unwrap_or_else(|| solid.clone());
        let clean = if clean.any() { clean } else { own.clone() };
        let rgb = draft.rgb.crop(window);
        let farthest = if onward.any() {
            HIDE * face
        } else {
            most.max(highest(&border.most))
        };
        let farthest = farthest + WEB * face;
        let fill = carried_on(&rgb, &clean, &flow, &gap, [face, STROKES, farthest]);
        let line = draft.line.crop(window);
        let inked = solid.zip(&line, |&on, &line| on && line > 0.35);
        let ink = if inked.count() > 20 {
            median_rgb(&rgb.select(&inked))
        } else {
            median_rgb(&rgb.select(&clean)).map(|v| 0.45 * v)
        };
        let share = draft.shares.get(&id).map(|(held, share)| {
            Grid::from_fn(h, w, |y, x| {
                let (y, x) = (window.y0 + y, window.x0 + x);
                let within = (held.y0..held.y1).contains(&y) && (held.x0..held.x1).contains(&x);
                if within {
                    share[(y - held.y0, x - held.x0)]
                } else {
                    0.0
                }
            })
        });
        Some(Self {
            painter,
            window,
            share,
            rank,
            own,
            other,
            cap,
            ranks,
            level,
            alpha,
            firm,
            skin,
            cover,
            roof,
            gap,
            near,
            nearest,
            beneath,
            apart: draft.apart.crop(window),
            reach,
            hide,
            border,
            beside,
            onward,
            flow,
            fill,
            ink,
        })
    }

    /// Where the lock goes on out of sight behind skin or clothes.
    fn hidden(&self, level: u8) -> Mask {
        let (h, w) = self.own.shape();
        let fine = self.painter.draft.fine;
        Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let gap = self.gap[at];
            if self.own[at] || self.nearest[at] == TOP && !self.onward[at] {
                return false;
            }
            if level < BOTTOM {
                return self.nearest[at] == level && self.skin[at] > 0.04 && gap <= SEAM * fine;
            }
            let below = self.nearest[at] == BOTTOM || self.beneath[at];
            let veil = if below { self.cover[at] } else { self.skin[at] };
            self.onward[at]
                || self.beside[at]
                    && self.hide[at] >= 0.0
                    && (self.reach[at] <= self.hide[at] || gap <= 3.0 * fine)
                    && veil > 0.04
                    && (veil > 0.5 || gap <= 3.0 * fine)
        })
    }

    /// The lock's picture at one level.
    fn paint(&self, level: u8) -> Option<Paint> {
        let (face, fine) = (self.painter.draft.face, self.painter.draft.fine);
        let (h, w) = self.own.shape();
        let mask = |fits: &(dyn Fn((usize, usize)) -> bool + Sync)| {
            Mask::from_fn(h, w, |y, x| fits((y, x)))
        };
        let own = mask(&|at| self.own[at] && self.level[at] == level);
        // What a lock over neck and clothes hides beneath the face or, where
        // these cut it off, beneath them too.
        let rest = level == BOTTOM && mask(&|at| self.own[at] && self.level[at] == REAR).any();
        if !own.any() && !rest {
            return None;
        }
        let here = |at| self.nearest[at] == level;
        let over = |at| {
            let height = (std::cmp::Reverse(self.level[at]), self.ranks[at]);
            self.other[at] && height > (std::cmp::Reverse(level), self.rank)
        };
        let veil = |at: (usize, usize)| match level {
            TOP => 0.0,
            REAR => self.skin[at],
            _ => self.cover[at],
        };
        let hair = mask(&|at| {
            here(at) && !self.own[at] && (over(at) && self.firm[at] > 0.5 || self.roof[at])
        });
        let cover = mask(&|at| hair[at] || veil(at) > 0.5);
        let cover = morph::close(&cover, &morph::square(3), 1);
        let held = mask(&|at| own[at] || rest && self.own[at] && self.level[at] == REAR);
        let mut border = Edging {
            cells: self.border.cells.and(&held),
            most: self.border.most.clone(),
            crossing: self.border.crossing.clone(),
            widens: WIDENS[0],
            least: LEAST * face,
        };
        let flap = border.flap(&cover, &self.gap, &self.near);
        let flap = hair.zip(&flap, |&on, &deep| if on { deep } else { 0.0 });
        let hidden = if level > TOP {
            border.most = Grid::new(h, w, HIDE * face);
            border.widens = WIDENS[1];
            let slim = border.flap(&cover, &self.gap, &self.near);
            let hidden = self.hidden(level);
            mask(&|at| {
                hidden[at] && (slim[at] > 0.0 || self.onward[at] || self.gap[at] <= SEAM * fine)
            })
        } else {
            Mask::new(h, w, false)
        };
        let to_hidden = far_from(&hidden);

        let to_own = far_from(&own);
        // Where it dips under what this piece lies over, the strands of the
        // lock must not come apart.
        let deeper = mask(&|at| self.own[at] && self.level[at] > level && !self.apart[at]);
        let joint = run_on(&own, &deeper, &self.flow, (LAPPING * face, face), |_, _| {
            false
        });
        // Not strand by strand.
        let joint = blur(&joint.or(&own).to_gray(), ROUND * face);
        let joint = deeper.zip(&joint, |&deeper, &share| deeper && share > 0.5);
        let mut alpha = own.zip(&self.alpha, |&own, &a| if own { a } else { 0.0 });
        if level > TOP {
            let solid = own.zip(&self.alpha, |&own, &a| own && a > 0.9);
            let to_solid = far_from(&solid);
            let veil = if level == REAR {
                &self.skin
            } else {
                &self.cover
            };
            for (y, x) in own.points() {
                let at = (y, x);
                // No light line between hair and the skin it goes under.
                if to_hidden[at] <= 2.5 * fine && to_solid[at] <= 3.5 * fine {
                    alpha[at] = 1.0;
                } else if veil[at] > 0.04 {
                    alpha[at] = (alpha[at] + veil[at]).min(1.0);
                }
            }
        }
        let mate = |at: (usize, usize)| {
            let behind = rest && self.level[at] == REAR && self.alpha[at] > 0.95;
            self.own[at]
                && self.level[at] < level
                && (to_own[at] <= 0.04 * face
                    || behind && to_hidden[at] <= 0.03 * face
                    || rest && to_hidden[at] <= 2.5 * fine)
        };
        let on = hidden.and_not(&self.own);
        if !own.any() && !on.any() {
            return None;
        }
        // What hides at rest.
        let room = |at: (usize, usize)| veil(at) > 0.5 || flap[at] > 0.0;
        let (on, seen) = self.outlined(&on, &flap, room, |at| hidden[at] || self.roof[at]);
        let soft = (0.007 * face).max(1.2);
        let edge = blur(&seen, soft);
        let wide = blur(&seen, soft.max((LINE * face).max(1.2)));

        let drawn = self.painter.draft.drawn.crop(self.window);
        let inner = self.painter.inner.crop(self.window);
        let mut paint = Paint {
            window: self.window,
            keep: Gray::new(h, w, 0.0),
            add: Gray::new(h, w, 0.0),
            fill: self.fill.clone(),
            mix: Gray::new(h, w, 0.0),
        };
        let shade = self.painter.shade.as_ref().map(|s| s.crop(self.window));
        let lower = mask(&|at| here(at) && self.other[at] && !self.cap[at] && !over(at));
        let within = sample::inset(&lower.or(&self.own));
        for y in 0..h {
            for x in 0..w {
                let at = (y, x);
                let gap = self.gap[at];
                let (drawn, firm) = (drawn[at], self.firm[at]);
                // The drawing's faint colours are not to be trusted.
                let sure = smoothstep_f32((self.alpha[at] - 0.35) / 0.4);
                if self.own[at] {
                    let held = if own[at] {
                        alpha[at]
                    } else if joint[at] || self.level[at] > level && to_own[at] <= 3.0 * fine {
                        let ends = if joint[at] {
                            1.0 - to_own[at] / (LAPPING * face)
                        } else {
                            (2.4 * fine - to_own[at]) / (1.4 * fine)
                        };
                        self.alpha[at] * ends.clamp(0.0, 1.0) as f32
                    } else if mate(at) {
                        // Nor one where it goes on beneath the clothes.
                        if to_hidden[at] <= 2.5 * fine {
                            1.0
                        } else {
                            self.alpha[at]
                        }
                    } else {
                        continue;
                    };
                    let keep = if drawn > 0.0 {
                        (held / drawn).min(1.0)
                    } else {
                        0.0
                    };
                    (paint.keep[at], paint.add[at]) = (keep, held - keep * drawn);
                    if held > self.alpha[at] + 0.01 {
                        paint.mix[at] = 1.0 - sure;
                    }
                    if level > TOP {
                        // The outline it was cut along is no part of it.
                        let cut = 1.0 - smoothstep((to_hidden[at] - 1.2 * fine) / (2.0 * fine));
                        paint.mix[at] = paint.mix[at].max(cut as f32);
                    }
                    continue;
                }
                let away = ((gap - 2.2 * fine) / (0.012 * face).max(1.5)).clamp(0.0, 1.0) as f32;
                let plain = away.max(1.0 - sure);
                if !on[at] {
                    // Too far off for any of it.
                    if away >= 1.0 && flap[at] <= 0.0 && !lower[at] {
                        paint.mix[at] = 1.0;
                        continue;
                    }
                    let share = self.share.as_ref().filter(|_| own.any() && lower[at]);
                    // Its cut edge fades out over the hair below, which shows
                    // the same paint there.
                    let laid = share.map_or(0.0, |share| {
                        let ends = smoothstep(within[at] / (0.03 * face)) as f32;
                        (2.0 * share[at]).min(1.0) * firm * ends
                    });
                    let deep = flap[at];
                    if deep <= 0.0 {
                        (paint.add[at], paint.mix[at]) = (laid, plain);
                        continue;
                    }
                    let held = if self.roof[at] { 1.0 } else { firm };
                    paint.add[at] = laid.max(deep.min(1.0) as f32 * held);
                    // It ends in an inked edge like any other lock.
                    let aside = 1.0 - self.border.crossing[self.near[at]].powi(2);
                    let line = 1.0 - smoothstep((deep - 0.5) / (2.2 * LINE * face));
                    let line = aside * line * smoothstep((gap - EDGE * fine) / (0.02 * face));
                    let line = 0.85 * line as f32;
                    let all = 1.0 - (1.0 - plain) * (1.0 - line);
                    if line > 0.0 {
                        paint.fill[at] = blend(paint.fill[at], self.ink, line / all);
                    }
                    paint.mix[at] = all;
                    continue;
                }
                let far = gap > EDGE * fine;
                let rim = smoothstep_f32((edge[at] - 0.05) / 0.35);
                paint.add[at] = if far {
                    smoothstep_f32((edge[at] - 0.62) / 0.3)
                } else {
                    let whole = gap > SEAM * fine || inner[at] > 2.5 * fine || hidden[at];
                    let rim = if hidden[at] && gap <= 1.5 * fine {
                        1.0
                    } else {
                        rim
                    };
                    rim * if whole { 1.0 } else { firm }
                };
                let mut mix = plain;
                if hidden[at] {
                    mix = 1.0;
                    if let Some(shade) = &shade {
                        let deep = smoothstep((gap / face - 0.02) / 0.05) as f32;
                        paint.fill[at] = blend(paint.fill[at], shade[at], deep);
                    }
                }
                if far {
                    let line = 1.0 - smoothstep_f32((wide[at] - 0.70) / 0.28);
                    let line = 0.85 * line * smoothstep((gap - EDGE * fine) / (0.02 * face)) as f32;
                    let all = 1.0 - (1.0 - mix) * (1.0 - line);
                    if all > 0.0 {
                        paint.fill[at] = blend(paint.fill[at], self.ink, line / all);
                    }
                    mix = all;
                }
                paint.mix[at] = mix;
            }
        }
        // No holes where the outline of what covers it ran.
        let open = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            paint.keep[at] * drawn[at] + paint.add[at] < 0.95
        });
        let holes = label(&open, false);
        let areas = holes.areas();
        let most = PI * (0.5 * WEB * face).powi(2);
        for (i, part) in holes.windows().into_iter().enumerate() {
            let inside = part.y0 > 0 && part.x0 > 0 && part.y1 < h && part.x1 < w;
            if !inside || areas[i] as f64 > most {
                continue;
            }
            let hole = holes.map.crop(part).map(|&name| name as usize == i + 1);
            for (y, x) in hole.points() {
                let at = (part.y0 + y, part.x0 + x);
                let above = self.own[at] && self.level[at] < level && self.alpha[at] > 0.9;
                if above || hair[at] || veil(at) > 0.04 {
                    paint.add[at] = 1.0 - paint.keep[at] * drawn[at];
                    paint.mix[at] = 1.0;
                }
            }
        }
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
        let (face, fine) = (self.painter.draft.face, self.painter.draft.fine);
        let (h, w) = on.shape();
        let all = self.own.or(on);
        let web = (0.5 * WEB * face).round() as usize;
        let web = morph::close(&all, &morph::ellipse(web), 1);
        let web = Mask::from_fn(h, w, |y, x| all[(y, x)] || web[(y, x)] && room((y, x)));
        let body = blur(&web.to_gray(), ROUND * face);
        let on = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let inside = body[at] > 0.5 && (on[at] || room(at));
            // A corner of the seam would stick out.
            let seam = self.gap[at] <= 1.5 || body[at] > 0.35 && self.gap[at] <= SEAM * fine;
            !self.own[at] && (inside || on[at] && seam)
        });
        // Nothing sticks out where the lock's outline meets that of its cover.
        let all = self.own.or(&on);
        let nub = morph::ellipse(((NUB * face).round() as usize).max(2));
        let even = morph::open(&all, &nub, 1).or(&self.onward);
        let on = on.and(&even);
        let seen = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            match (self.own[at], on[at]) {
                (true, _) => 1.0,
                (_, true) if clear(at) => 1.0,
                (_, true) => self.firm[at],
                _ => flap[at].clamp(0.0, 1.0) as f32,
            }
        });
        let all = label(&on.or(&self.own), true);
        let joined = all.counts(&self.own);
        let on = on.zip(&all.map, |&on, &name| on && joined[name as usize - 1] > 0);
        // A bare touch is no border.
        let parts = label(&on.zip(&self.gap, |&on, &gap| on && gap > 1.5), true);
        let touching = parts.counts(&self.gap.map(|&gap| gap > 1.5 && gap <= 2.9));
        let onward = parts.counts(&self.onward);
        let on = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let wide = |name: u32| {
                let part = name as usize - 1;
                touching[part] as f64 >= 0.1 * face || onward[part] > 0
            };
            on[at] && (self.gap[at] <= 1.5 || wide(parts.map[at]))
        });
        (on, seen)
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
    let sum = Grid::par_from_fn(own.h(), own.w(), |y, x| {
        let at = (y, x);
        if edge[at] { crossing(at) as f32 } else { 0.0 }
    });
    let count = edge.map(|&on| f32::from(u8::from(on)));
    let [sum, count] = [sum, count].map(|of| blur(&of, 0.03 * face));
    // How far, and the way in for a strand that goes right through.
    let border = own.and(&grown(&own.not(), 1));
    let spills = Grid::par_from_fn(own.h(), own.w(), |y, x| {
        let at = (y, x);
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
    Grid::par_from_fn(own.h(), own.w(), |y, x| {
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
    let (_, nearest) = sample::nearest(&there.not());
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

/// The paint of the `clean` cells of a lock over all of its window: mirrored
/// at its edge, along the hair, as far as `strokes`, then only its tone. That
/// is all beyond `farthest` too.
fn carried_on(
    rgb: &Rgb,
    clean: &Mask,
    grain: &Grid<DVec2>,
    gap: &Grid<f64>,
    [face, strokes, farthest]: [f64; 3],
) -> Rgb {
    let (h, w) = clean.shape();
    let (_, nearest) = sample::nearest(&clean.not());
    let away = Grid::par_from_fn(h, w, |y, x| {
        let near = nearest[(y, x)];
        dvec2(x as f64 - near.1 as f64, y as f64 - near.0 as f64)
    });
    let axis = |of: fn(DVec2) -> f64| {
        blur(
            &away.map(|&away| of(away.normalize_or_zero()) as f32),
            0.02 * face,
        )
    };
    let [out_x, out_y] = [axis(|out| out.x), axis(|out| out.y)];
    let mirrored = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        if gap[at] > farthest {
            return None;
        }
        let out = dvec2(f64::from(out_x[at]), f64::from(out_y[at])).normalize_or_zero();
        let way = grain[nearest[at]];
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
    let weight = weight.zip(clean, |&w, &clean| if clean { w } else { 0.0 });
    let tone = spread(rgb, &weight);
    let deep = gap.map(|&gap| smoothstep((gap / face - strokes) / 0.05) as f32);
    let fill = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        let near = mirrored[at].map_or(tone[at], |from| {
            blend(tone[at], rgb[from], known[at] * (1.0 - deep[at]))
        });
        let dim = 1.0 - 0.12 * (gap[at] / (0.05 * face)).clamp(0.0, 1.0) as f32;
        near.map(|v| v * dim)
    });
    // Drawn out along the hair, or bits of its ink would lie about.
    Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        if clean[at] || gap[at] > farthest {
            return fill[at];
        }
        let way = grain[nearest[at]];
        let reach = (0.05 * face).min(3.0 + gap[at]);
        let steps = 7;
        let mut sum = [0.0; 3];
        for step in -steps..=steps {
            let p = f64::from(step) / f64::from(steps) * reach * way;
            let read = sample::at_rgb(&fill, y as f64 + p.y, x as f64 + p.x, Edge::Nearest);
            for (sum, v) in sum.iter_mut().zip(read) {
                *sum += v as f32 / (2 * steps + 1) as f32;
            }
        }
        sum
    })
}
