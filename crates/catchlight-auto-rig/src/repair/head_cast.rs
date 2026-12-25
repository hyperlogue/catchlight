use glam::{DMat3, DVec3};

use crate::grid::{Grid, Mask};
use crate::ops::filter::{Edge, gaussian_1d, median_1d};
use crate::ops::math::{interp, median, range, smoothstep};
use crate::ops::morph::{dilate, square};

/// Steps of the tone profile from the jaw to the shadow's edge, and the depth
/// in those steps where its light has fully returned.
const STEPS: usize = 24;
const CLEAR: usize = 2 * STEPS;

pub(super) type Light = [f64; 3];

fn mean(light: Light) -> f64 {
    light.iter().sum::<f64>() / 3.0
}

/// The light drawn on a neck below the jaw, as a share of the lit skin's.
struct Drawn<'a> {
    light: &'a Grid<Light>,
    seen: &'a Mask,
    jaw: &'a [i64],
    left: usize,
    /// How far below the jaw the shadow ends.
    edge: usize,
}

impl Drawn<'_> {
    const fn width(&self) -> usize {
        self.light.w()
    }

    const fn deepest(&self) -> usize {
        2 * self.edge + 4
    }

    /// Rows over which light counts as steady.
    fn run(&self) -> usize {
        (self.edge / 4).max(2)
    }

    fn sigma(&self) -> f64 {
        (0.015 * self.width() as f64).max(0.75)
    }

    fn at(&self, x: usize, depth: usize) -> Option<Light> {
        let y = usize::try_from(self.jaw[self.left + x] + depth as i64).ok()?;
        (y < self.light.h() && self.seen[(y, x)]).then(|| self.light[(y, x)])
    }

    /// The light in the darkest row.
    fn darkest(&self) -> Option<f64> {
        let w = self.width();
        let rows = (1..=self.edge).filter_map(|depth| {
            let row = (0..w).filter_map(|x| self.at(x, depth)).map(mean);
            let row: Vec<f64> = row.collect();
            (row.len() >= (w / 5).max(3)).then(|| median(&row))
        });
        rows.reduce(f64::min)
    }

    /// How deep the shadow reaches in each column of the sheet, and how far its
    /// own edge says so in each of the neck.
    fn reach(&self, lit: f64) -> (Vec<f64>, Vec<f64>) {
        let (w, edge) = (self.width(), self.edge as f64);
        // The last return to light, so a highlight inside the shadow does not
        // cut its tip off. A tendon that runs on down never returns. Close
        // above the end of the neck, a few rows of light have to do.
        let crossing = |x: usize| {
            (2..self.deepest()).rev().find(|&depth| {
                let light = |depth| self.at(x, depth).map(mean);
                let below = (depth..depth + self.run()).map_while(light);
                let below: Vec<f64> = below.collect();
                light(depth - 1).is_some_and(|v| v <= lit)
                    && below.len() >= (self.run() / 3).max(2)
                    && below.iter().all(|&v| v > lit)
            })
        };
        let half = 0.5 * w as f64;
        let side = |x: usize| (x as f64 + 0.5 - half) / half;
        let points: Vec<(usize, f64)> = (0..w)
            .filter_map(|x| Some((x, crossing(x)? as f64)))
            .collect();
        let sides: Vec<_> = points.iter().map(|&(x, depth)| (side(x), depth)).collect();
        let curve = Curve::fit(&sides, edge);
        let mut traced = vec![0.0; w];
        let (mut columns, mut offsets) = (Vec::new(), Vec::new());
        for &(x, depth) in &points {
            let offset = depth - curve.at(side(x));
            if offset.abs() <= 1.0 + 0.2 * curve.at(side(x)) {
                traced[x] = 1.0;
                columns.push(x as f64);
                offsets.push(offset);
            }
        }
        let mut traced = gaussian_1d(&traced, self.sigma(), Edge::Nearest);
        let offsets: Vec<f64> = if columns.is_empty() {
            vec![0.0; w]
        } else {
            let line: Vec<f64> = (0..w)
                .map(|x| interp(x as f64, &columns, &offsets) * traced[x])
                .collect();
            let line = median_1d(&line, 5, Edge::Nearest);
            gaussian_1d(&line, self.sigma(), Edge::Nearest)
        };
        let reach = (0..self.jaw.len()).map(|column| {
            let x = column as f64 + 0.5 - self.left as f64;
            let drawn = column.checked_sub(self.left).and_then(|x| offsets.get(x));
            let depth = curve.at((x - half) / half) + drawn.copied().unwrap_or(0.0);
            depth.max(0.2 * edge).max(1.0)
        });
        let reach = reach.collect();
        if points.is_empty() {
            traced.fill(1.0);
        }
        (reach, traced)
    }

    /// How far each column carries a dark mark on below a shadow that reaches
    /// that far.
    fn marked(&self, reach: &[f64]) -> Vec<f64> {
        let (w, run) = (self.width(), self.run());
        let marks: Vec<f64> = (0..w)
            .map(|x| {
                let start = (1.25 * reach[self.left + x]) as usize + 1;
                let below: Vec<f64> = (start..start + 2 * run)
                    .filter_map(|depth| self.at(x, depth))
                    .map(mean)
                    .collect();
                if below.len() < run {
                    return 0.0;
                }
                smoothstep((0.96 - median(&below)) / 0.10)
            })
            .collect();
        // Tendons lean, so their upper ends sit a little to one side.
        let lean = (0.04 * w as f64).round() as usize;
        let marks: Vec<f64> = (0..w)
            .map(|x| {
                let near = &marks[x.saturating_sub(lean)..(x + lean + 1).min(w)];
                near.iter().copied().fold(0.0, f64::max)
            })
            .collect();
        gaussian_1d(&marks, self.sigma(), Edge::Nearest)
    }

    /// The run of tones from the jaw to where light has returned, read in the
    /// `traced` columns. It only gets lighter.
    fn tone(&self, reach: &[f64], traced: &[f64]) -> Option<Vec<Light>> {
        let mut bins = vec![Vec::new(); CLEAR];
        for x in (0..self.width()).filter(|&x| traced[x] > 0.5) {
            for depth in 0..self.deepest() {
                let bin = (depth as f64 / reach[self.left + x] * STEPS as f64) as usize;
                if let (Some(light), true) = (self.at(x, depth), bin < CLEAR) {
                    bins[bin].push(light);
                }
            }
        }
        let known: Vec<usize> = (0..CLEAR).filter(|&bin| bins[bin].len() >= 3).collect();
        if known.len() < 4 {
            return None;
        }
        let steps: Vec<f64> = known.iter().map(|&bin| bin as f64).collect();
        let lines = [0, 1, 2].map(|c| {
            let middles: Vec<f64> = known
                .iter()
                .map(|&bin| median(&bins[bin].iter().map(|light| light[c]).collect::<Vec<_>>()))
                .collect();
            let line: Vec<f64> = (0..CLEAR)
                .map(|bin| interp(bin as f64, &steps, &middles))
                .collect();
            let mut line = median_1d(&line, 3, Edge::Nearest);
            for bin in 1..CLEAR {
                line[bin] = line[bin].max(line[bin - 1]);
            }
            line
        });
        let tones = (0..CLEAR).map(|bin| {
            let open = smoothstep((bin as f64 / STEPS as f64 - 1.3) / 0.5);
            std::array::from_fn(|c| {
                let light = lines[c][bin].clamp(0.0, 1.0);
                light + (1.0 - light) * open
            })
        });
        Some(tones.collect())
    }
}

/// The shadow the head throws on the neck: the jaw's outline moved down the
/// neck, with one run of tones from the jaw to its edge. Nothing here belongs
/// to the neck, so it can follow the head whole.
pub(super) struct HeadCast {
    jaw: Vec<f64>,
    reach: Vec<f64>,
    /// How far the drawing shows that it ends there, across the neck.
    traced: Vec<f64>,
    tone: Vec<Light>,
    /// How far each column carries a dark mark on below the shadow.
    marked: Vec<f64>,
}

impl HeadCast {
    /// Fits the shadow to `light`, the drawn share of the lit skin's colour
    /// on the neck, which spans the columns from `left` on.
    pub(super) fn fit(
        light: &Grid<Light>,
        seen: &Mask,
        jaw: &[i64],
        left: usize,
        edge: usize,
    ) -> Option<Self> {
        let drawn = Drawn {
            light,
            seen,
            jaw,
            left,
            edge,
        };
        let dark = drawn.darkest().filter(|&dark| dark <= 0.97)?;
        let (reach, traced) = drawn.reach(1.0 - 0.35 * (1.0 - dark));
        let outline: Vec<f64> = jaw.iter().map(|&y| y as f64).collect();
        let sigma = (0.01 * light.w() as f64).max(0.75);
        Some(Self {
            jaw: gaussian_1d(&outline, sigma, Edge::Nearest),
            marked: drawn.marked(&reach),
            tone: drawn.tone(&reach, &traced)?,
            traced,
            reach,
        })
    }

    /// The share of light left at row `y` of a sheet column.
    pub(super) fn at(&self, y: f64, column: usize) -> Light {
        let depth = (y - self.jaw[column]) / self.reach[column] * STEPS as f64 - 0.5;
        let depth = depth.clamp(0.0, (CLEAR - 1) as f64);
        let (low, t) = (depth as usize, depth.fract());
        let (a, b) = (self.tone[low], self.tone[(low + 1).min(CLEAR - 1)]);
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
    }

    /// The ink and the cloth in `light` that lie apart from the jaw, with their
    /// soft rims. They were drawn on the neck, whose columns start at `left`.
    pub(super) fn drawn_on(&self, light: &Grid<Light>, left: usize) -> Mask {
        let excess = light.like(|(y, x)| mean(light[(y, x)]) / mean(self.at(y as f64, left + x)));
        let marks = excess.like(|(y, x)| {
            let depth = y as f64 - self.jaw[left + x];
            depth > 0.4 * self.reach[left + x] && excess[(y, x)] < 0.45
        });
        let marks = dilate(&marks, &square(3), 2);
        marks.zip(&excess, |&mark, &excess| mark && excess < 1.0)
    }

    /// Shares the drawn light between the head's shadow and the neck. The
    /// artist's own edge and ink stay with the shadow. A mark that carries on
    /// below the edge, such as a tendon, and all paint further down stay on
    /// the neck.
    pub(super) fn own(
        &self,
        drawn: Light,
        y: f64,
        (left, x): (usize, usize),
        feather: f64,
    ) -> Light {
        let cast = self.at(y, left + x);
        let (reach, depth) = (self.reach[left + x], y - self.jaw[left + x]);
        if depth <= 0.0 {
            return cast;
        }
        let slack = 1.0 + 0.12 * reach;
        // Darkness that runs on past an edge nobody saw is the neck's own side.
        let past = depth - reach + slack * (1.0 - 2.0 * self.traced[x]);
        let inside = 1.0 - smoothstep(past / slack);
        let excess = mean(drawn) / mean(cast).max(1e-6);
        let share = if excess < 1.0 {
            // Ink close under the jaw is its own outline.
            let ink = 1.0 - smoothstep((excess - 0.35) / 0.25);
            let near = 1.0 - smoothstep((depth / reach - 0.6) / 0.3);
            let shows = smoothstep((mean(cast) - 0.1) / 0.15)
                * smoothstep(depth / slack)
                * (1.0 - ink * near);
            inside * (1.0 - self.marked[x] * shows) * feather
        } else {
            feather
        };
        std::array::from_fn(|c| {
            let excess = (drawn[c] / cast[c].max(1e-6)).max(1e-3);
            (cast[c] * excess.powf(share)).clamp(0.0, 1.0)
        })
    }
}

/// How far the shadow reaches below the jaw across the neck, as a parabola
/// held at the last depths seen on either side.
struct Curve {
    terms: DVec3,
    seen: (f64, f64),
}

impl Curve {
    fn fit(points: &[(f64, f64)], level: f64) -> Self {
        let flat = Self {
            terms: DVec3::new(level, 0.0, 0.0),
            seen: (0.0, 0.0),
        };
        if points.len() < 8 {
            return flat;
        }
        let row = |x: f64| DVec3::new(1.0, x, x * x);
        let depths: Vec<f64> = points.iter().map(|p| p.1).collect();
        let mut terms = DVec3::new(median(&depths), 0.0, 0.0);
        let mut weights = vec![1.0; points.len()];
        for _ in 0..12 {
            let miss: Vec<f64> = points.iter().map(|p| p.1 - terms.dot(row(p.0))).collect();
            let spread = median(&miss.iter().map(|v| v.abs()).collect::<Vec<_>>());
            let limit = 6.0 * spread.max(0.5);
            for (weight, miss) in weights.iter_mut().zip(&miss) {
                *weight = (1.0 - (miss / limit).powi(2)).max(0.0).powi(2);
            }
            let mut normal =
                DMat3::from_diagonal(DVec3::new(1e-6, 0.02, 0.02) * depths.len() as f64);
            let mut sums = DVec3::ZERO;
            for (&(x, depth), &weight) in points.iter().zip(&weights) {
                let row = row(x);
                normal += weight * DMat3::from_cols(row * row.x, row * row.y, row * row.z);
                sums += weight * depth * row;
            }
            terms = normal.inverse() * sums;
        }
        let kept = points.iter().zip(&weights);
        let kept = kept.filter(|(_, weight)| **weight > 0.0);
        let seen = range(kept.map(|(point, _)| point.0));
        if terms.is_finite() && seen.0 < seen.1 {
            Self { terms, seen }
        } else {
            flat
        }
    }

    fn at(&self, x: f64) -> f64 {
        let x = x.clamp(self.seen.0, self.seen.1);
        self.terms.dot(DVec3::new(1.0, x, x * x))
    }
}
