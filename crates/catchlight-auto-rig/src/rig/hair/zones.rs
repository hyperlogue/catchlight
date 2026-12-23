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
/// What a guess costs where only clothes, or nothing, say where hair hangs.
const CLOTH: f64 = 100.0;
const GUESS: f64 = 140.0;
/// The least of an ear in view, in square faces, and how far below the eyes
/// its middle and its lobe lie.
const EAR: f64 = 0.004;
const CONCHA: f64 = 0.35;
const LOBE: f64 = 0.75;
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
    /// Hair cut along the skin, that where no ear is drawn, and that along a
    /// cheek or the jaw.
    along: Mask,
    cut: Mask,
    pub cheek: Mask,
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
            cheek: Mask::new(h, w, false),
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
        let solid = sheet.solid();
        let hair = sheet.alpha.map(|&a| a > 0.5);
        let [skin, neck, body] =
            [&cover.skin, &cover.neck, &cover.body].map(|grid| grid.map(|&a| a > 0.5));
        let over = skin.or(&body);
        let cell = FACE / 128.0;
        let near = 2.3 * cell;
        let edge = far_from(&over.or(&neck).and_not(&hair));
        let jaw = far_from(&skin.and_not(&hair));
        let ears = cover.ears.map(|&a| a > 0.5);
        let cheek = far_from(&skin.and_not(&ears).and_not(&hair));
        let [in_skin, in_body] = [&skin, &body].map(sample::distance);
        let (h, w) = hair.shape();
        let front = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            hair[at] && (places[at].y < -0.35 || skin[at] && in_skin[at] > 5.0 * cell)
        });
        // A strand that crosses an outline is not cut off along it.
        let crosses = |(y, x): (usize, usize), there: &Mask| {
            let way = strokes.flow[(y, x)];
            [-1.0, 1.0].iter().any(|side| {
                let steps = 1..(3.0 * near) as usize;
                let on = steps.filter(|&step| {
                    let p = DVec2::new(x as f64, y as f64) + side * step as f64 * way;
                    let at = (p.y.round().max(0.0) as usize, p.x.round().max(0.0) as usize);
                    at.0 < h && at.1 < w && there[at] && hair[at]
                });
                on.count() as f64 > near
            })
        };
        // Where no ear is drawn, the hair has to be what hides it.
        let mut seen = [0; 2];
        let side = |at: (usize, usize)| usize::from(places[at].x > 0.0);
        for at in ears.and_not(&hair).points() {
            seen[side(at)] += 1;
        }
        let bare_side = seen.map(|area| f64::from(area) < EAR * FACE * FACE);
        let hides_ear = |at, low: f64| bare_side[side(at)] && places[at].y < low;
        let beside = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let bare = hair[at] && !front[at] && !over[at] && !neck[at];
            bare && edge[at] <= near && places[at].y > -0.05 && !crosses(at, &skin)
        });
        let behind = Mask::from_fn(h, w, |y, x| beside[(y, x)] && !hides_ear((y, x), LOBE));
        let hides_ear = Mask::from_fn(h, w, |y, x| beside[(y, x)] && hides_ear((y, x), CONCHA));
        // Hair from behind the head may fall over a shoulder, but not where the
        // clothes cut off what lies beside it.
        let falls = Mask::from_fn(h, w, |y, x| behind[(y, x)] && crosses((y, x), &body));
        let stretches = label(&behind, true);
        let (areas, over_body) = (stretches.areas(), stretches.counts(&falls));
        let strays = stretches.mask_where(|i| 2 * over_body[i - 1] < areas[i - 1]);
        let behind = behind.and_not(&strays.and(&falls));
        let stretches = label(&behind, true);
        let areas = stretches.areas();
        let area = |at| match stretches.map[at] {
            0 => 0.0,
            name => areas[name as usize - 1] as f64,
        };
        let behind = Mask::from_fn(h, w, |y, x| {
            behind[(y, x)] && area((y, x)) >= 0.045 * FACE * near
        });
        let along = beside.zip(&jaw, |&on, &far| on && far <= near);
        let cut_off = Mask::from_fn(h, w, |y, x| along[(y, x)] && bare_side[side((y, x))]);
        let cheek = along.zip(&cheek, |&on, &far| on && far <= near);
        if !behind.any() {
            return Self {
                along,
                cut: cut_off,
                cheek,
                ..Self::all_over(&solid)
            };
        }
        let seeds = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            let guessed = body[at] && in_body[at] > 2.0 * cell;
            let guessed = hair[at] && !front[at] && !behind[at] && guessed;
            if behind[at] {
                u32::from(BEHIND)
            } else {
                u32::from(front[at] || hides_ear[at] || guessed)
            }
        });
        // A strand that runs straight into the outline of the clothes goes on
        // beneath them.
        let (_, cover) = sample::nearest(&over.or(&neck).not());
        let mut runs = vec![0.0; stretches.count];
        for (y, x, &name) in stretches.map.cells().filter(|(.., name)| **name > 0) {
            let to = cover[(y, x)];
            let way = DVec2::new(to.1 as f64 - x as f64, to.0 as f64 - y as f64);
            let way = way.normalize_or_zero();
            // Right at the outline its own line hides how the hair runs.
            let p = DVec2::new(x as f64, y as f64) - 0.06 * FACE * way;
            let at = (p.y.round().max(0.0) as usize, p.x.round().max(0.0) as usize);
            if at.0 < h && at.1 < w && hair[at] {
                runs[name as usize - 1] += strokes.flow[at].dot(way).abs();
            }
        }
        let blunt = |at| match stretches.map[at] {
            0 => false,
            name => runs[name as usize - 1] > BLUNT * area(at),
        };
        let long = |at| {
            if blunt(at) {
                1.0
            } else {
                smoothstep((area(at) / near / FACE - 0.15) / 0.2)
            }
        };
        let clothed = |at| behind[at] && jaw[at] > near;
        let mut votes = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if behind[at] && jaw[at] <= near {
                -1.0
            } else if front[at] && places[at].y > -0.35 {
                0.35
            } else {
                0.0
            }
        });
        let lightest = filter::minimum(&strokes.ink, (HATCH, HATCH));
        let line = strokes
            .ink
            .zip(&lightest, |&ink, &light| SLIPS * (ink - light));
        let ground = Ground {
            free: &solid,
            flow: &strokes.flow,
            sure: &strokes.sure,
            ink: &strokes.ink,
            line: Some(&line),
            skull: None,
        };
        let spread = |cloth: &dyn Fn((usize, usize)) -> f64| {
            let start = |at: usize| {
                let at = (at / w, at % w);
                if clothed(at) {
                    cloth(at)
                } else if seeds[at] == u32::from(OVER) && !front[at] && !hides_ear[at] {
                    GUESS
                } else {
                    0.0
                }
            };
            let fares = Fares {
                length: 0.15,
                across: ACROSS,
                ink: INK,
                outward: 0.0,
                down: 0.0,
            };
            let (map, _) = grow(&ground, &seeds, start, &fares);
            let mut map = map.zip(&solid, |&zone, &on| if on { zone.max(1) as u8 } else { 0 });
            for (one, other) in [(BEHIND, OVER), (OVER, BEHIND)] {
                absorb_crumbs(&mut map, one, other);
            }
            map
        };
        let mut map = spread(&|_| CLOTH);
        // Hair may pass behind a shoulder and still be one lock with what
        // lies in front. That only decides what is drawn over it.
        let cut = Mask::from_fn(h, w, |y, x| clothed((y, x)) && long((y, x)) > 0.2);
        let under = if cut.any() {
            let map2 = spread(&|at| CLOTH * (1.0 - 0.85 * long(at)));
            map2.zip(&map, |&a, &b| a == BEHIND && b != BEHIND)
        } else {
            Mask::new(h, w, false)
        };
        let lapping = Mask::from_fn(h, w, |y, x| {
            map[(y, x)] == BEHIND && skin[(y, x)] && hair[(y, x)]
        });
        let beside = grown(&map.map(|&zone| zone == OVER), 1);
        let laps = label(&lapping, true);
        let touched = laps.counts(&beside);
        overwrite(&mut map, &laps, |lap| touched[lap - 1] > 0);
        close_windows(&mut map, &solid);
        votes.zip_apply(
            &cut_off.zip(&map, |&cut, &zone| cut && zone == BEHIND),
            |vote, &behind| {
                if behind {
                    *vote = -1.0;
                }
            },
        );
        let on_skin = hair.zip(&in_skin, |&hair, &deep| hair && deep > 2.0 * cell);
        let mut low = [f64::NEG_INFINITY; 2];
        for at in on_skin.points() {
            let low = &mut low[side(at)];
            *low = places[at].y.max(*low);
        }
        Self {
            map,
            votes,
            under,
            along,
            cut: cut_off,
            cheek,
            on_skin,
            low,
            tapered: Mask::new(h, w, false),
        }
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
