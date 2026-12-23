//! Which hair of a front layer lies over the head, and which hangs behind it.

use glam::DVec2;

use super::paths::{Fares, Ground, grow};
use super::sheet::{Cover, FACE, Sheet, Strokes};
use super::{ACROSS, INK, far_from, grown, opened};
use crate::grid::{Grid, Mask};
use crate::ops::label::{Labels, label};
use crate::ops::math::smoothstep;
use crate::ops::{morph, sample};

/// Over the head.
pub const OVER: u8 = 1;
/// Behind it.
pub const BEHIND: u8 = 2;
/// What a guess costs where only clothes, or nothing, say where hair hangs.
const CLOTH: f64 = 100.0;
const GUESS: f64 = 140.0;
/// The sine at which hair runs into an outline and not along it.
const BLUNT: f64 = 0.5;

pub struct Zones {
    /// 0 off the hair.
    pub map: Grid<u8>,
    /// What the skin next to the hair says for [`OVER`], against [`BEHIND`].
    pub votes: Grid<f64>,
    /// Hair of a lock over the head that clothes still cover.
    pub under: Mask,
}

impl Zones {
    pub fn all_over(solid: &Mask) -> Self {
        let (h, w) = solid.shape();
        Self {
            map: solid.map(|&on| u8::from(on)),
            votes: Grid::new(h, w, 0.0),
            under: Mask::new(h, w, false),
        }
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
        let [in_skin, in_body] = [&skin, &body].map(sample::distance);
        let (h, w) = hair.shape();
        let front = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            hair[at] && (places[at].y < -0.35 || skin[at] && in_skin[at] > 5.0 * cell)
        });
        // A strand that crosses an outline is not cut off along it.
        let crosses = |(y, x): (usize, usize)| {
            let way = strokes.flow[(y, x)];
            [-1.0, 1.0].iter().any(|side| {
                let steps = 1..(3.0 * near) as usize;
                let on = steps.filter(|&step| {
                    let p = DVec2::new(x as f64, y as f64) + side * step as f64 * way;
                    let at = (p.y.round().max(0.0) as usize, p.x.round().max(0.0) as usize);
                    at.0 < h && at.1 < w && skin[at] && hair[at]
                });
                on.count() as f64 > near
            })
        };
        let behind = Mask::from_fn(h, w, |y, x| {
            let at = (y, x);
            let bare = hair[at] && !front[at] && !over[at] && !neck[at];
            bare && edge[at] <= near && places[at].y > -0.05 && !crosses(at)
        });
        let stretches = label(&behind, true);
        let areas = stretches.areas();
        let area = |at| match stretches.map[at] {
            0 => 0.0,
            name => areas[name as usize - 1] as f64,
        };
        let behind = Mask::from_fn(h, w, |y, x| {
            behind[(y, x)] && area((y, x)) >= 0.045 * FACE * near
        });
        if !behind.any() {
            return Self::all_over(&solid);
        }
        let seeds = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            let guessed = body[at] && in_body[at] > 2.0 * cell;
            let guessed = hair[at] && !front[at] && !behind[at] && guessed;
            if behind[at] {
                u32::from(BEHIND)
            } else {
                u32::from(front[at] || guessed)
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
        let votes = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            if behind[at] && jaw[at] <= near {
                -1.0
            } else if front[at] && places[at].y > -0.35 {
                0.35
            } else {
                0.0
            }
        });
        let ground = Ground {
            free: &solid,
            flow: &strokes.flow,
            sure: &strokes.sure,
            ink: &strokes.ink,
            skull: None,
        };
        let spread = |cloth: &dyn Fn((usize, usize)) -> f64| {
            let start = |at: usize| {
                let at = (at / w, at % w);
                if clothed(at) {
                    cloth(at)
                } else if seeds[at] == u32::from(OVER) && !front[at] {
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
        Self { map, votes, under }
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
