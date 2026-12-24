//! Which hair of a front layer lies over the head, and which hangs behind it.

use glam::DVec2;

use super::paths::{Fares, Ground, grow};
use super::sheet::{Cover, FACE, Sheet, Strokes};
use super::{ACROSS, INK, borders, far_from, grown, opened};
use crate::grid::{Grid, Mask, Window};
use crate::ops::label::{Labels, label};
use crate::ops::math::smoothstep;
use crate::ops::{filter, morph, sample};

/// Over the head.
pub const OVER: u8 = 1;
/// Behind it.
pub const BEHIND: u8 = 2;
/// Hair ends beside what lies this near.
const CELL: f64 = FACE / 128.0;
const NEAR: f64 = 2.3 * CELL;
/// What a guess costs where only clothes, or nothing, say where hair hangs.
const CLOTH: f64 = 100.0;
const GUESS: f64 = 140.0;
/// The least of an ear in view, in square faces, and how far below the eyes
/// its middle and its lobe lie.
const EAR: f64 = 0.004;
const CONCHA: f64 = 0.35;
const LOBE: f64 = 0.75;
/// How much of the height of an ear that comes out from behind the cheek lies
/// under the hair above it.
const TOP: f64 = 0.27;
/// Over how much of its height the edge of hair over a cheek runs out, at
/// most and at least, and beside hair that ends on it, and how far it comes
/// off the cheek, in face widths.
const RUN: f64 = 0.45;
const LEAST: f64 = 0.1;
const SHORT: f64 = 0.25;
const DEEP: f64 = 0.09;
/// The ink of a line, and how much of the edge such lines have to draw for it
/// to follow them.
const LINE: f64 = 0.3;
const LINED: f64 = 0.85;
/// What a pixel along a line costs, against .15 beside it, and the working
/// pixels in which something lighter has to lie for it to be one.
const SLIPS: f64 = 0.5;
const HATCH: usize = 7;
/// Working pixels across a line.
const THICK: usize = 3;
/// The sine at which hair runs into an outline and not along it.
const BLUNT: f64 = 0.5;

pub struct Zones {
    /// 0 off the hair.
    pub map: Grid<u8>,
    /// What the skin next to the hair says for [`OVER`], against [`BEHIND`].
    pub votes: Grid<f64>,
    /// Hair of a lock over the head that clothes still cover.
    pub under: Mask,
    /// Hair cut along the skin, and that where no ear is drawn.
    along: Mask,
    cut: Mask,
    /// Hair that lies on skin, and how far down it does on each side.
    on_skin: Mask,
    low: [f64; 2],
    /// Where the edge of hair over a cheek runs out.
    pub tapered: Mask,
}

impl Zones {
    pub fn all_over(solid: &Mask) -> Self {
        let (h, w) = solid.shape();
        Self {
            map: solid.map(|&on| u8::from(on)),
            votes: Grid::new(h, w, 0.0),
            under: Mask::new(h, w, false),
            along: Mask::new(h, w, false),
            cut: Mask::new(h, w, false),
            on_skin: Mask::new(h, w, false),
            low: [f64::NEG_INFINITY; 2],
            tapered: Mask::new(h, w, false),
        }
    }

    /// Lets the edge of hair over a cheek run out where it goes behind the
    /// jaw, or it would stop there at a corner. `places` are seen from the
    /// middle of the face.
    pub fn taper(&mut self, places: &Grid<DVec2>, ink: &Grid<f64>) {
        for (side, low) in [-1.0, 1.0].into_iter().zip(self.low) {
            let along = self.along.zip(places, |&on, p| on && p.x * side > 0.0);
            let of = |wanted: u8| along.zip(&self.map, |&on, &zone| on && zone == wanted);
            let height = |on: &Mask| places.select(on).into_iter().map(|p| p.y);
            let below = height(&of(BEHIND)).fold(f64::INFINITY, f64::min);
            let end = height(&of(OVER)).fold(f64::NEG_INFINITY, f64::max);
            // Not where hair still lies on the cheek.
            let runs_out = low < end - LEAST;
            let (from, to) = if runs_out {
                (low.max(end - RUN), end)
            } else {
                (low, low + SHORT)
            };
            if from.is_infinite() || below.is_infinite() || to < below - RUN {
                continue;
            }
            let along = along.zip(places, |&on, p| on && p.y > from);
            let far = far_from(&along);
            let mut goes = Mask::new(far.h(), far.w(), false);
            for (at, goes) in goes.data_mut().iter_mut().enumerate() {
                let down = ((places.data()[at].y - from) / (to - from)).min(1.0);
                let deep = if runs_out { down * down } else { down };
                let on = self.map.data()[at] == OVER && places.data()[at].x * side > 0.0;
                *goes = on && down > 0.0 && far.data()[at] < DEEP * FACE * deep;
            }
            let goes = self.drawn(&goes, &along, ink).unwrap_or(goes);
            self.map.fill_where(&goes, BEHIND);
            self.tapered = self.tapered.or(&goes);
        }
    }

    /// The hair that `goes` behind the jaw up to the lines near its edge, where
    /// these close it off.
    fn drawn(&self, goes: &Mask, along: &Mask, ink: &Grid<f64>) -> Option<Mask> {
        let reach = DEEP * FACE;
        let window = goes.bounds()?.grown(2 * reach as usize, goes.shape());
        let names = goes.zip(
            &self.map,
            |&goes, &zone| {
                if goes { 2 } else { u32::from(zone == OVER) }
            },
        );
        let (names, ink) = (names.crop(window), ink.crop(window));
        // Hair on bare skin lies over it for sure.
        let held = along.and(goes).or(&self.on_skin).crop(window);
        let all = Some(Window {
            y0: 0,
            y1: window.h(),
            x0: 0,
            x1: window.w(),
        });
        let taken = borders::onto_lines(&names, &[all; 2], &ink, reach, |at| held[at]);
        let mut drawn = taken.map(|&from| names.data()[from] == 2);
        let inked = ink.map(|&ink| ink > LINE);
        let near = filter::maximum(&ink, (3, 3)).map(|&ink| ink > LINE);
        let edge = |drawn: &Mask| {
            let over = names.zip(drawn, |&name, &drawn| name > 0 && !drawn);
            drawn.and(&morph::dilate(&over, &morph::cross(), 1))
        };
        let ends = edge(&drawn);
        let lined = ends.and(&near).count() as f64 >= LINED * ends.count() as f64;
        // The line itself is the outline of what lies over.
        for _ in 0..THICK {
            drawn = drawn.and_not(&edge(&drawn).and(&inked));
        }
        lined.then(|| {
            let mut all = Mask::new(goes.h(), goes.w(), false);
            for (y, x) in drawn.points() {
                all[(window.y0 + y, window.x0 + x)] = true;
            }
            all
        })
    }

    /// Hair over the head that was cut along the skin where no ear is drawn.
    pub fn over_cut(&self) -> Mask {
        self.cut.zip(&self.map, |&cut, &zone| cut && zone == OVER)
    }

    /// Skin painted on under hair shows that the hair lies over it, and hair
    /// cut off along the outline of a jaw or an ear lies behind. Clothes tell
    /// less, as hair from behind the head may well fall over a shoulder,
    /// unless the cut along them is long.
    pub fn read(sheet: &Sheet, strokes: &Strokes, places: &Grid<DVec2>, cover: &Cover) -> Self {
        let around = Around::read(sheet, strokes, places, cover);
        let beside = around.beside();
        let along = beside.zip(&around.to_skin, |&on, &far| on && far <= NEAR);
        let unread = Self {
            cut: around.mask(|at| along[at] && around.hides_ear(at, f64::INFINITY)),
            along,
            ..Self::all_over(&around.solid)
        };
        let stretches = around.cut_off(&beside);
        if !stretches.on.any() {
            return unread;
        }
        let long = around.weights(&stretches);
        let signs = around.signs(&stretches.on, &beside);
        let clothed = |at| signs[at] == Sign::Clothed;
        let mut map = around.spread(&signs, |_| CLOTH);
        // Hair may pass behind a shoulder and still be one lock with what
        // lies in front. That only decides what is drawn over it.
        let under = if around.mask(|at| clothed(at) && long[at] > 0.2).any() {
            let far = around.spread(&signs, |at| CLOTH * (1.0 - 0.85 * long[at]));
            far.zip(&map, |&far, &zone| far == BEHIND && zone != BEHIND)
        } else {
            unread.under
        };
        around.lay_laps(&mut map);
        // The outline of the head must not come out above an ear.
        let over = around.mask(|at| map[at] == BEHIND && around.above_ear(at));
        map.fill_where(&over, OVER);
        close_windows(&mut map, &around.solid);
        let votes = Grid::from_fn(map.h(), map.w(), |y, x| {
            let at = (y, x);
            if signs[at] == Sign::Behind || unread.cut[at] && map[at] == BEHIND {
                -1.0
            } else if around.front[at] && places[at].y > -0.35 {
                0.35
            } else {
                0.0
            }
        });
        let on_skin = around.mask(|at| around.hair[at] && around.in_skin[at] > 2.0 * CELL);
        let mut low = [f64::NEG_INFINITY; 2];
        for at in on_skin.points() {
            let low = &mut low[around.side(at)];
            *low = places[at].y.max(*low);
        }
        Self {
            map,
            votes,
            under,
            on_skin,
            low,
            ..unread
        }
    }
}

/// What a cell of hair says about its zone by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sign {
    None,
    /// Over the head, for sure or only as clothes lie under it.
    Over,
    Guess,
    /// Cut off along skin or along clothes.
    Behind,
    Clothed,
}

/// Hair cut off along an outline, in unbroken stretches.
struct Stretches {
    on: Mask,
    found: Labels,
    areas: Vec<f64>,
}

/// The hair of a front layer and what lies under and beside it.
struct Around<'a> {
    strokes: &'a Strokes,
    places: &'a Grid<DVec2>,
    solid: Mask,
    hair: Mask,
    skin: Mask,
    ears: Mask,
    body: Mask,
    /// Skin, neck and clothes.
    cover: Mask,
    /// How deep in skin each cell lies, and how far from skin in view.
    in_skin: Grid<f64>,
    to_skin: Grid<f64>,
    /// Hair that lies over the head for sure.
    front: Mask,
    /// How far down the hair on each side has to hide the ear: all of it where
    /// none is drawn.
    hides: [f64; 2],
    /// What going along a line costs.
    line: Grid<f64>,
}

impl<'a> Around<'a> {
    fn read(sheet: &Sheet, strokes: &'a Strokes, places: &'a Grid<DVec2>, cover: &Cover) -> Self {
        let hair = sheet.alpha.map(|&a| a > 0.5);
        let [skin, ears, neck, body] =
            [&cover.skin, &cover.ears, &cover.neck, &cover.body].map(|grid| grid.map(|&a| a > 0.5));
        let in_skin = sample::distance(&skin);
        let lightest = filter::minimum(&strokes.ink, (HATCH, HATCH));
        let mut around = Self {
            strokes,
            places,
            solid: sheet.solid(),
            cover: skin.or(&body).or(&neck),
            to_skin: far_from(&skin.and_not(&hair)),
            front: Mask::from_fn(hair.h(), hair.w(), |y, x| {
                let at = (y, x);
                hair[at] && (places[at].y < -0.35 || skin[at] && in_skin[at] > 5.0 * CELL)
            }),
            hides: [f64::INFINITY; 2],
            line: strokes
                .ink
                .zip(&lightest, |&ink, &light| SLIPS * (ink - light)),
            in_skin,
            hair,
            skin,
            ears,
            body,
        };
        let mut seen = [0; 2];
        let mut hidden = [(0, f64::INFINITY, f64::NEG_INFINITY); 2];
        for at in around.ears.points() {
            let (side, y) = (around.side(at), around.places[at].y);
            if cover.head[at] > 0.5 {
                let (area, top, lobe) = hidden[side];
                hidden[side] = (area + 1, top.min(y), lobe.max(y));
            } else if !around.hair[at] {
                seen[side] += 1;
            }
        }
        let least = |area: i32| f64::from(area) >= EAR * FACE * FACE;
        around.hides = [0, 1].map(|side| match hidden[side] {
            _ if least(seen[side]) => f64::NEG_INFINITY,
            (area, top, lobe) if least(area) => top + TOP * (lobe - top),
            _ => f64::INFINITY,
        });
        around
    }

    fn mask(&self, fits: impl Fn((usize, usize)) -> bool) -> Mask {
        Mask::from_fn(self.hair.h(), self.hair.w(), |y, x| fits((y, x)))
    }

    fn side(&self, at: (usize, usize)) -> usize {
        usize::from(self.places[at].x > 0.0)
    }

    /// The cell of hair at a place, if there is one.
    fn hair_at(&self, p: DVec2) -> Option<(usize, usize)> {
        let at = (p.y.round().max(0.0) as usize, p.x.round().max(0.0) as usize);
        (at.0 < self.hair.h() && at.1 < self.hair.w() && self.hair[at]).then_some(at)
    }

    /// Whether a strand goes on over what is `there`. It is not cut off along
    /// an outline that it crosses.
    fn crosses(&self, (y, x): (usize, usize), there: &Mask) -> bool {
        let way = self.strokes.flow[(y, x)];
        [-1.0, 1.0].iter().any(|side| {
            let steps = 1..(3.0 * NEAR) as usize;
            let on = steps.filter(|&step| {
                let p = DVec2::new(x as f64, y as f64) + side * step as f64 * way;
                self.hair_at(p).is_some_and(|at| there[at])
            });
            on.count() as f64 > NEAR
        })
    }

    /// Hair that ends right beside skin, neck or clothes.
    fn beside(&self) -> Mask {
        let edge = far_from(&self.cover.and_not(&self.hair));
        self.mask(|at| {
            let bare = self.hair[at] && !self.front[at] && !self.cover[at];
            bare && edge[at] <= NEAR && self.places[at].y > -0.05 && !self.crosses(at, &self.skin)
        })
    }

    /// Whether hair there hides the ear, whose lowest part lies at `low`.
    fn hides_ear(&self, at: (usize, usize), low: f64) -> bool {
        self.places[at].y < self.hides[self.side(at)].min(low)
    }

    /// Whether hair lies above an ear that comes out from behind the cheek.
    fn above_ear(&self, at: (usize, usize)) -> bool {
        let low = self.hides[self.side(at)];
        low.is_finite() && self.places[at].y < low
    }

    /// Which of the hair `beside` what it could lie on is cut off by it.
    fn cut_off(&self, beside: &Mask) -> Stretches {
        let behind = self.mask(|at| beside[at] && !self.hides_ear(at, LOBE));
        // Hair from behind the head may fall over a shoulder, but not where the
        // clothes cut off what lies beside it.
        let falls = self.mask(|at| behind[at] && self.crosses(at, &self.body));
        let found = label(&behind, true);
        let (areas, over_body) = (found.areas(), found.counts(&falls));
        let strays = found.mask_where(|i| 2 * over_body[i - 1] < areas[i - 1]);
        let found = label(&behind.and_not(&strays.and(&falls)), true);
        let areas: Vec<_> = found.areas().into_iter().map(|area| area as f64).collect();
        Stretches {
            on: found.mask_where(|i| areas[i - 1] >= 0.045 * FACE * NEAR),
            found,
            areas,
        }
    }

    /// How much each stretch counts where clothes cut it off. It does in full
    /// if its strands run straight into their outline, as they go on beneath.
    fn weights(&self, stretches: &Stretches) -> Grid<f64> {
        let Stretches { found, areas, .. } = stretches;
        let (_, cover) = sample::nearest(&self.cover.not());
        let mut runs = vec![0.0; found.count];
        for (y, x, &name) in found.map.cells().filter(|(.., name)| **name > 0) {
            let to = cover[(y, x)];
            let way = DVec2::new(to.1 as f64 - x as f64, to.0 as f64 - y as f64);
            let way = way.normalize_or_zero();
            // Right at the outline its own line hides how the hair runs.
            let p = DVec2::new(x as f64, y as f64) - 0.06 * FACE * way;
            if let Some(at) = self.hair_at(p) {
                runs[name as usize - 1] += self.strokes.flow[at].dot(way).abs();
            }
        }
        let weights = runs.iter().zip(areas).map(|(&runs, &area)| {
            if runs > BLUNT * area {
                1.0
            } else {
                smoothstep((area / NEAR / FACE - 0.15) / 0.2)
            }
        });
        let weights: Vec<_> = weights.collect();
        let weight = |&name: &u32| (name > 0).then(|| weights[name as usize - 1]);
        found.map.map(|name| weight(name).unwrap_or(0.0))
    }

    fn signs(&self, behind: &Mask, beside: &Mask) -> Grid<Sign> {
        let in_body = sample::distance(&self.body);
        Grid::from_fn(behind.h(), behind.w(), |y, x| {
            let at = (y, x);
            if behind[at] {
                if self.to_skin[at] <= NEAR {
                    Sign::Behind
                } else {
                    Sign::Clothed
                }
            } else if self.front[at] || beside[at] && self.hides_ear(at, CONCHA) {
                Sign::Over
            } else if self.hair[at] && self.body[at] && in_body[at] > 2.0 * CELL {
                Sign::Guess
            } else {
                Sign::None
            }
        })
    }

    /// Lets the `signs` spread along the hair. `cloth` is what those of clothes
    /// cost.
    fn spread(&self, signs: &Grid<Sign>, cloth: impl Fn((usize, usize)) -> f64) -> Grid<u8> {
        let ground = Ground {
            free: &self.solid,
            flow: &self.strokes.flow,
            sure: &self.strokes.sure,
            ink: &self.strokes.ink,
            line: Some(&self.line),
            skull: None,
        };
        let seeds = signs.map(|sign| match sign {
            Sign::None => 0,
            Sign::Over | Sign::Guess => u32::from(OVER),
            Sign::Behind | Sign::Clothed => u32::from(BEHIND),
        });
        let start = |at: usize| match signs.data()[at] {
            Sign::Clothed => cloth((at / signs.w(), at % signs.w())),
            Sign::Guess => GUESS,
            _ => 0.0,
        };
        let fares = Fares {
            length: 0.15,
            across: ACROSS,
            ink: INK,
            outward: 0.0,
            down: 0.0,
        };
        let (map, _) = grow(&ground, &seeds, start, &fares);
        let mut map = map.zip(
            &self.solid,
            |&zone, &on| if on { zone.max(1) as u8 } else { 0 },
        );
        for (one, other) in [(BEHIND, OVER), (OVER, BEHIND)] {
            absorb_crumbs(&mut map, one, other);
        }
        map
    }

    /// Hair on skin beside hair over the head is part of that.
    fn lay_laps(&self, map: &mut Grid<u8>) {
        let lapping = self.mask(|at| map[at] == BEHIND && self.skin[at] && self.hair[at]);
        let beside = grown(&map.map(|&zone| zone == OVER), 1);
        let laps = label(&lapping, true);
        let touched = laps.counts(&beside);
        overwrite(map, &laps, |lap| touched[lap - 1] > 0);
    }
}

fn overwrite(map: &mut Grid<u8>, found: &Labels, chosen: impl Fn(usize) -> bool) {
    map.zip_apply(&found.map, |zone, &name| {
        if name > 0 && chosen(name as usize) {
            *zone = OVER;
        }
    });
}

/// Specks of one zone in the other are part of it.
fn absorb_crumbs(map: &mut Grid<u8>, one: u8, other: u8) {
    let found = label(&map.map(|&zone| zone == one), true);
    let areas = found.areas();
    let beside = grown(&map.map(|&zone| zone == other), 1);
    let touched = found.counts(&beside);
    map.zip_apply(&found.map, |zone, &name| {
        let small = |i: usize| (areas[i] as f64) < 0.008 * FACE * FACE && touched[i] > 0;
        if name > 0 && small(name as usize - 1) {
            *zone = other;
        }
    });
}

/// A window in the front hair, all but surrounded by it, belongs to it.
fn close_windows(map: &mut Grid<u8>, solid: &Mask) {
    let reach = (0.025 * FACE).round() as usize;
    let behind = map.map(|&zone| zone == BEHIND);
    let cores = label(&opened(&behind, reach), true);
    let areas = cores.areas();
    let main = cores.mask_where(|core| areas[core - 1] as f64 >= 0.012 * FACE * FACE);
    if !main.any() {
        return;
    }
    let mut kept = main;
    for _ in 0..2 * reach {
        kept = morph::dilate(&kept, &morph::square(3), 1).and(&behind);
    }
    let windows = label(&behind.and_not(&kept), true);
    let mut ring = vec![(0, 0); windows.count];
    let (h, w) = map.shape();
    for (i, window) in windows.windows().into_iter().enumerate() {
        let own = |y: usize, x: usize| windows.map[(y, x)] as usize == i + 1;
        let around = window.grown(1, (h, w));
        for y in around.y0..around.y1 {
            for x in around.x0..around.x1 {
                let near = |v: usize, n: usize| v.saturating_sub(1)..(v + 2).min(n);
                let mut beside = near(y, h).flat_map(|j| near(x, w).map(move |i| (j, i)));
                if !own(y, x) && beside.any(|(j, i)| own(j, i)) {
                    ring[i].0 += usize::from(solid[(y, x)] && map[(y, x)] == OVER);
                    ring[i].1 += 1;
                }
            }
        }
    }
    overwrite(map, &windows, |name| {
        let (over, all) = ring[name - 1];
        over as f64 > 0.6 * f64::from(all)
    });
}

#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;

    /// How many cells wide hair over a cheek goes behind it at `rows` below
    /// the eyes. The hair is cut along the cheek and lies behind the jaw from
    /// the 150th row on.
    fn tapered(rows: [usize; 3]) -> [usize; 3] {
        let (h, w, edge) = (200, 200, 100);
        let hair = Mask::from_fn(h, w, |_, x| x >= edge);
        let mut zones = Zones::all_over(&hair);
        let jaw = Mask::from_fn(h, w, |y, x| x >= edge && y >= 150);
        zones.map.fill_where(&jaw, BEHIND);
        zones.along = Mask::from_fn(h, w, |_, x| x == edge);
        zones.low = [f64::NEG_INFINITY, 0.1];
        let places = Grid::from_fn(h, w, |y, x| dvec2(x as f64 - 50.0, y as f64) / FACE);
        zones.taper(&places, &Grid::new(h, w, 0.0));
        rows.map(|y| (edge..w).filter(|&x| zones.map[(y, x)] == BEHIND).count())
    }

    #[test]
    fn hair_over_a_cheek_runs_out_towards_the_jaw() {
        let [high, middle, low] = tapered([30, 100, 145]);
        assert_eq!(high, 0);
        assert!((3..9).contains(&middle), "{middle}");
        assert!((17..23).contains(&low), "{low}");
    }
}
