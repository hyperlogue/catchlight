//! What a picture of an open mouth shows between its lips.
//!
//! No colour tells it on its own: a tongue can be as light as the lips and
//! teeth as warm as the skin. But a dark line goes round the opening, and the
//! light paint that it shuts in is a tongue where it is red and teeth where it
//! is not.

use glam::DVec2;

use crate::grid::{Gray, Grid, Mask, Rgba8};
use crate::mouthsheet::envelope;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d, median_1d};
use crate::ops::label::{label, largest};
use crate::ops::math::{Polynomial, interp, linspace, lstsq, median, percentiles_f32};
use crate::ops::morph;
use crate::paint::column_span;
use crate::rig::expression_guides::Contour;

/// How much lighter than its bars paint has to be to count as shut in, of 255.
const SHUT_IN: i32 = 12;
/// The most that red leads green by in teeth, and the least in a tongue.
const TEETH: i32 = 30;
const TONGUE: i32 = 52;
/// A picture whose darkest paint is no darker than its palest by this shows no
/// line.
const PLAIN: f64 = 24.0;
/// The levels of darkness tried as the edge of the opening, as shares of the
/// darkest: the first, the step and their count.
const LEVELS: (f64, f64, i32) = (0.14, 0.03, 26);
/// The least quality of an outline to go by, how much worse than the best a
/// larger one may be, and how wide and how large next to that one it has to be.
/// Some lose the ends of the mouth or stop at the tongue.
const GOOD: f64 = 0.5;
const TIE: f64 = 0.04;
const WHOLE: [f64; 2] = [0.985, 0.75];

#[derive(Debug, Clone)]
pub struct Row {
    pub paint: Mask,
    /// How much of the gap between the lips it takes in the middle.
    pub share: f64,
    /// Its free edge, but for the ends, which round off into the corners.
    pub edge: Polynomial,
}

impl Row {
    pub fn new(paint: Mask, share: f64, lower: bool) -> Self {
        let ends: Vec<(f64, f64)> = column_span(&paint)
            .into_iter()
            .enumerate()
            .filter_map(|(x, span)| {
                let (first, last) = span?;
                let edge = if lower {
                    first as f64 - 0.5
                } else {
                    last as f64 + 0.5
                };
                Some((x as f64, edge))
            })
            .collect();
        let (xs, ys): (Vec<f64>, Vec<f64>) = ends[ends.len() / 8..ends.len() - ends.len() / 8]
            .iter()
            .copied()
            .unzip();
        Self {
            paint,
            share,
            edge: Polynomial::fit(&xs, &ys, if xs.len() < 5 { 0 } else { 2 }),
        }
    }

    /// How much lower the middle of its edge is than a quarter of the mouth to
    /// either side.
    pub fn bow(&self, [left, right]: [DVec2; 2]) -> f64 {
        let at = |across: f64| self.edge.at(left.x + across * (right.x - left.x));
        at(0.5) - f64::midpoint(at(0.25), at(0.75))
    }
}

#[derive(Debug, Clone)]
pub struct Opening {
    /// Its columns, and where the outer edge of its line lies in each, above
    /// and below.
    pub xs: Vec<f64>,
    pub edges: [Vec<f64>; 2],
    /// The upper row of teeth and the lower one.
    pub teeth: [Option<Row>; 2],
}

impl Opening {
    /// `None` where nothing dark goes round an opening.
    pub fn read(image: &Rgba8) -> Option<Self> {
        let drawing = Drawing::new(image)?;
        let core = drawing.core()?;
        let spans: Vec<(usize, (usize, usize))> = column_span(&core)
            .into_iter()
            .enumerate()
            .filter_map(|(x, span)| Some((x, span?)))
            .collect();
        let width = core.w() as f64;
        let smooth = |edge: Vec<f64>| {
            let steady = 1 + 2 * (0.03 * width).round().max(1.0) as usize;
            let steady = median_1d(&edge, steady, Edge::Nearest);
            gaussian_1d(&steady, 0.015 * width, Edge::Nearest)
        };
        let edges = [-1, 1].map(|out| {
            let edge = |&(x, (top, bottom)): &(usize, (usize, usize))| {
                drawing.edge(&core, x, if out < 0 { top } else { bottom }, out)
            };
            let edge: Vec<f64> = spans.iter().map(edge).collect();
            // A gloss at the lower lip can hide the line there.
            let whole = out > 0;
            smooth(if whole {
                notchless(&edge, 0.12 * width)
            } else {
                edge
            })
        });
        let mut opening = Self {
            xs: spans.iter().map(|&(x, _)| x as f64).collect(),
            edges,
            teeth: [None, None],
        };
        let mut rows = [None, None];
        for piece in drawing.rows(&core) {
            for (row, found) in rows.iter_mut().zip(opening.part(&drawing.dark, piece)) {
                let Some((paint, share)) = found else {
                    continue;
                };
                *row = Some(match row.take() {
                    None => (paint, share),
                    Some((more, most)) => (paint.or(&more), share.max(most)),
                });
            }
        }
        let [upper, lower] = rows;
        let row = |found: Option<(Mask, f64)>, lower| {
            found.map(|(paint, share)| Row::new(paint, share, lower))
        };
        opening.teeth = [row(upper, false), row(lower, true)];
        Some(opening)
    }

    /// Where a row of texels lies in the gap, 0 at the upper edge and 1 at the
    /// lower one.
    fn share(&self, x: f64, y: f64) -> f64 {
        let [top, bottom] = self.edges.each_ref().map(|edge| interp(x, &self.xs, edge));
        (y - top + 0.5) / (bottom - top + 1.0)
    }

    /// The paint of a piece of teeth as the upper row, the lower one or both,
    /// with the share of the gap that each takes.
    fn part(&self, dark: &Grid<u8>, piece: Mask) -> [Option<(Mask, f64)>; 2] {
        let spans: Vec<(usize, usize, usize)> = column_span(&piece)
            .into_iter()
            .enumerate()
            .filter_map(|(x, span)| span.map(|(first, last)| (x, first, last)))
            .collect();
        let middle = &spans[spans.len() / 4..spans.len() - spans.len() / 4];
        let share = |side: f64, row: fn(&(usize, usize, usize)) -> usize| {
            let at =
                |span: &(usize, usize, usize)| self.share(span.0 as f64, row(span) as f64 + side);
            median(&middle.iter().map(at).collect::<Vec<f64>>()).clamp(0.0, 1.0)
        };
        let (from, to) = (share(-0.5, |span| span.1), share(0.5, |span| span.2));
        let (first, last) = (self.xs[0], self.xs[self.xs.len() - 1]);
        if to - from > 0.5
            && let Some(bite) = bite(dark, &spans, (first, last))
        {
            let centre = f64::midpoint(first, last);
            let meet = self.share(centre, bite(centre)).clamp(0.0, 1.0);
            // The line goes with the upper row, which covers the lower one.
            let line = (0.008 * (last - first)).max(1.0);
            let columns = column_span(&piece);
            let rows = [true, false].map(|above| {
                piece.like(|(y, x)| {
                    let inside = columns[x].is_some_and(|(top, end)| (top..=end).contains(&y));
                    inside && (y as f64 <= bite(x as f64) + line) == above
                })
            });
            let [upper, lower] = rows;
            return [(upper, meet), (lower, 1.0 - meet)].map(|row| row.0.any().then_some(row));
        }
        if from > 0.5 {
            [None, Some((piece, 1.0 - from))]
        } else {
            [Some((piece, to)), None]
        }
    }
}

/// What a picture shows below a mouth.
#[derive(Debug, Clone, Copy)]
pub struct Below {
    /// How deep the lower lip is painted all the way across the mouth.
    pub lip: Contour,
    /// How much darker than that lip the shadow is that ends it, of 255.
    pub shadow: f64,
}

impl Below {
    pub const NOTHING: Self = Self {
        lip: [0.0; 33],
        shadow: 0.0,
    };

    /// `painted` is paint and no bare skin, below the `edge` that the mouth has at
    /// `xs`.
    pub fn read(light: &Gray, painted: &Mask, xs: &[f64], edge: &[f64]) -> Self {
        let spans = column_span(painted);
        let end = |x: f64| spans[x as usize].map_or(0, |(_, last)| last + 1);
        let depth = |(&x, edge): (&f64, &f64)| (end(x) as f64 - 0.5 - edge).max(0.0);
        let depths: Vec<f64> = xs.iter().zip(edge).map(depth).collect();
        let across = linspace(xs[0], xs[xs.len() - 1], 33);
        let depths: Vec<f64> = across.iter().map(|&x| interp(x, xs, &depths)).collect();
        let depths = gaussian_1d(&depths, 0.8, Edge::Nearest);

        let third = xs.len() / 3;
        let middle = xs.iter().zip(edge).skip(third).take(third);
        let shadows = middle.map(|(&x, edge)| {
            let rows = edge.ceil() as usize + 2..end(x);
            let light: Vec<f64> = rows.map(|y| f64::from(light[(y, x as usize)])).collect();
            let half = light.len() / 2;
            if half < 2 {
                return 0.0;
            }
            let darkest = light[half..].iter().copied().fold(f64::MAX, f64::min);
            median(&light[..=half]) - darkest
        });
        let shadows: Vec<f64> = shadows.collect();
        Self {
            lip: std::array::from_fn(|i| depths[i]),
            shadow: if shadows.is_empty() {
                0.0
            } else {
                median(&shadows)
            },
        }
    }
}

/// An edge that bows down without its notches of up to twice `reach`.
fn notchless(edge: &[f64], reach: f64) -> Vec<f64> {
    let (reach, count) = (reach as usize, edge.len());
    let lowest = |at: usize| {
        let near = &edge[at.saturating_sub(2 * reach)..(at + 1).min(count)];
        near.iter().copied().fold(f64::MIN, f64::max)
    };
    let lowest: Vec<f64> = (0..count + 2 * reach).map(lowest).collect();
    let windows = lowest.windows(2 * reach + 1);
    let highest = windows.map(|near| near.iter().copied().fold(f64::MAX, f64::min));
    highest.collect()
}

/// The line along which two rows of teeth meet. It often fades out in the
/// middle, so it is a bow through what there is of it.
fn bite(
    dark: &Grid<u8>,
    spans: &[(usize, usize, usize)],
    (first, last): (f64, f64),
) -> Option<impl Fn(f64) -> f64 + use<>> {
    const FAINT: u8 = 4;
    let mark = |&(x, top, bottom): &(usize, usize, usize)| {
        let count = bottom - top + 1;
        let column: Vec<u8> = (top..=bottom).map(|y| dark[(y, x)]).collect();
        let inset = |share: f64| (share * count as f64).round().max(2.0) as usize;
        let depth = |j: usize| {
            let lightest = |side: &[u8]| side.iter().copied().min().unwrap_or(0);
            let paler = lightest(&column[..j]).max(lightest(&column[j + 1..]));
            column[j].saturating_sub(paler)
        };
        let deepest = (inset(0.2)..count.saturating_sub(inset(0.15)))
            .map(|j| (depth(j), j))
            .fold(
                (0, 0),
                |best, mark| if mark.0 > best.0 { mark } else { best },
            );
        (deepest.0 >= FAINT).then(|| {
            let u = 2.0 * (x as f64 - first) / (last - first) - 1.0;
            let weight = f64::from(deepest.0.min(30)).sqrt();
            (u, (top + deepest.1) as f64, weight)
        })
    };
    let marks: Vec<(f64, f64, f64)> = spans.iter().filter_map(mark).collect();
    if (marks.len() as f64) < 0.2 * (last - first) {
        return None;
    }
    let mut bow = [0.0; 3];
    let mut kept = marks.clone();
    for _ in 0..6 {
        let rows: Vec<[f64; 3]> = kept
            .iter()
            .map(|&(u, _, w)| [w, w * u, w * u * u])
            .collect();
        let heights: Vec<[f64; 1]> = kept.iter().map(|&(_, y, w)| [w * y]).collect();
        bow = lstsq(&rows, &heights).map(|[c]| c);
        let off = |&(u, y, _): &(f64, f64, f64)| (bow[0] + u * (bow[1] + u * bow[2]) - y).abs();
        let near = (1.5 * median(&kept.iter().map(off).collect::<Vec<_>>())).max(1.0);
        kept = marks
            .iter()
            .copied()
            .filter(|mark| off(mark) <= 2.0 * near)
            .collect();
    }
    Some(move |x: f64| {
        let u = 2.0 * (x - first) / (last - first) - 1.0;
        bow[0] + u * (bow[1] + u * bow[2])
    })
}

struct Drawing {
    solid: Mask,
    /// How dark each texel is, by its luma or its green if that is less. Clear
    /// ones are not dark at all.
    dark: Grid<u8>,
    darkest: f64,
    teeth: Mask,
    /// What can be teeth in the shade of the mouth's corners.
    shaded: Mask,
    /// The teeth and the tongue with the edge of what is round them.
    light: Mask,
}

impl Drawing {
    fn new(image: &Rgba8) -> Option<Self> {
        let solid = image.map(|p| p[3] > 100);
        let dark = image.map(|&[r, g, b, a]| {
            let light = luma([r, g, b].map(f32::from)).round().min(f32::from(g));
            if a > 100 { 255 - light as u8 } else { 0 }
        });
        let shown: Vec<f32> = dark.select(&solid).into_iter().map(f32::from).collect();
        let [pale, darkest] = percentiles_f32(&shown, [5.0, 97.0]);
        if shown.is_empty() || darkest - pale < PLAIN {
            return None;
        }
        let bars = barred(&dark);
        let within =
            solid.like(|at| solid[at] && i32::from(bars[at]) - i32::from(dark[at]) >= SHUT_IN);
        let pieces = label(&within, false);
        let mut leads = vec![Vec::new(); pieces.count];
        for (y, x, &piece) in pieces.map.cells() {
            if piece > 0 {
                let [r, g, ..] = image[(y, x)];
                leads[piece as usize - 1].push(i32::from(r) - i32::from(g));
            }
        }
        let least = 0.008 * shown.len() as f64;
        let red: Vec<Option<i32>> = leads
            .iter_mut()
            .map(|leads| {
                leads.sort_unstable();
                (leads.len() as f64 >= least).then(|| leads[leads.len() / 2])
            })
            .collect();
        let teeth = pieces.mask_where(|piece| red[piece - 1].is_some_and(|red| red < TEETH));
        let tongue = pieces.mask_where(|piece| red[piece - 1].is_some_and(|red| red > TONGUE));
        let light = morph::dilate(&teeth.or(&tongue), &morph::cross(), 1).and(&solid);
        let shaded = image.zip(&dark, |&[r, g, ..], &dark| {
            i32::from(r) - i32::from(g) < TEETH && f64::from(dark) < 0.5 * darkest
        });
        Some(Self {
            shaded: shaded.and(&solid).or(&teeth),
            solid,
            dark,
            darkest,
            teeth,
            light,
        })
    }

    /// How dark the texel `by` rows from another is. `None` where the picture is
    /// clear.
    fn at(&self, (y, x): (usize, usize), by: isize) -> Option<f64> {
        let y = y.checked_add_signed(by).filter(|&y| y < self.dark.h())?;
        self.solid[(y, x)].then(|| self.dark[(y, x)].into())
    }

    /// The opening up to its line. A level too low lets it out over the lips and
    /// one too high lets the lips in over a tongue, so it is the level whose
    /// outline is the best. Some that are as good lose the ends of the mouth.
    fn core(&self) -> Option<Mask> {
        let (first, step, count) = LEVELS;
        let tried: Vec<(f64, [f64; 2], Mask)> = (0..count)
            .map(|i| {
                let level = (first + step * f64::from(i)) * self.darkest;
                let inked = self
                    .solid
                    .zip(&self.dark, |&on, &d| on && f64::from(d) >= level);
                let core = largest(&morph::fill_holes(&inked.or(&self.light)));
                let width = core.bounds().map_or(0, |found| found.w());
                let area = core.count();
                (self.quality(&core), [width, area].map(|n| n as f64), core)
            })
            .collect();
        let best = tried.iter().map(|tried| tried.0).fold(f64::MIN, f64::max);
        let good = || tried.iter().filter(|tried| tried.0 >= best - TIE);
        let [widest, largest] = [0, 1].map(|i| good().map(|good| good.1[i]).fold(0.0, f64::max));
        let whole =
            good().filter(|good| good.1[0] >= WHOLE[0] * widest && good.1[1] >= WHOLE[1] * largest);
        let (.., core) = whole.max_by(|a, b| a.0.total_cmp(&b.0))?;
        (best >= GOOD).then(|| core.clone())
    }

    /// How well a dark line goes round `core`, less what bites into it from
    /// below, where a tongue has let the lips in.
    fn quality(&self, core: &Mask) -> f64 {
        let width = |mask: &Mask| mask.bounds().map_or(0, |found| found.w());
        if (width(core) as f64) < 0.6 * width(&self.solid) as f64 {
            return f64::MIN;
        }
        let reach = (0.03 * core.w() as f64).round().max(2.0) as isize;
        let edge = |x: usize, y: usize, out: isize| {
            let inside = (0..reach).filter_map(|j| self.at((y, x), -out * j));
            let ink = inside.fold(0.0, f64::max);
            let beyond: Vec<f64> = (1..=reach)
                .filter_map(|j| self.at((y, x), out * j))
                .collect();
            let shut_in = (0..reach).any(|j| {
                let y = y.checked_add_signed(-out * j);
                y.is_some_and(|y| y < core.h() && self.teeth[(y, x)])
            });
            let mark = if 2 * beyond.len() as isize > reach {
                let paler = beyond.into_iter().fold(f64::MAX, f64::min);
                (ink - paler) / (0.25 * self.darkest)
            } else {
                // Nothing is painted round it, so it has to end in ink.
                (ink / self.darkest - 0.8) / 0.1
            };
            mark.clamp(if shut_in { 0.8 } else { 0.0 }, 1.0)
        };
        let (mut xs, mut lower, mut area, mut good) = (Vec::new(), Vec::new(), 0.0, 0.0);
        for (x, span) in column_span(core).into_iter().enumerate() {
            let Some((top, bottom)) = span else { continue };
            good += edge(x, top, -1) + edge(x, bottom, 1);
            area += (bottom - top + 1) as f64;
            xs.push(x as f64);
            lower.push(bottom as f64);
        }
        let hull = envelope(&xs, &lower);
        let bitten: f64 = hull.iter().zip(&lower).map(|(hull, y)| hull - y).sum();
        good / (2 * xs.len()) as f64 - 1.5 * bitten / area
    }

    /// Where the outer edge of the line at `y`, a row at the edge of `core`,
    /// lies: at half of its darkness. An edge between two rows of texels is
    /// taken as the middle of the inner one.
    fn edge(&self, core: &Mask, x: usize, y: usize, out: isize) -> f64 {
        let reach = (0.02 * core.w() as f64).round().max(3.0) as isize;
        let dark = |by: isize| self.at((y, x), out * by);
        let ink = |by: isize| dark(by).unwrap_or(0.0);
        // The darkest texel on the way to lighter paint, which can be teeth of
        // hardly a texel.
        let climb = |step: isize, reach: isize| {
            let mut line = 0;
            for by in (1..=reach).map(|by| step * by) {
                if ink(by) > ink(line) {
                    line = by;
                } else if ink(by) < ink(line) - f64::from(SHUT_IN) {
                    break;
                }
            }
            line
        };
        // A faint line over the teeth lies outside.
        let mut line = climb(1, 2 * reach);
        if ink(line) <= ink(0) + f64::from(SHUT_IN) {
            line = climb(-1, reach);
        }
        let paler = (1..=reach + 1).filter_map(|by| dark(line + by));
        let paler = paler.reduce(f64::min).unwrap_or(0.0);
        if ink(line) - paler < f64::from(SHUT_IN) {
            return y as f64;
        }
        // Beside the teeth a faint line borders on the dark of the mouth.
        let half = paler + (0.5 * (ink(line) - paler)).min(0.25 * self.darkest);
        let last = line + 2 * reach;
        let end = (line..last).find(|&by| ink(by + 1) < half).unwrap_or(last);
        let over = (ink(end) - half) / (ink(end) - ink(end + 1)).max(1e-6);
        y as f64 + out as f64 * (end as f64 + over.clamp(0.0, 1.0) - 0.5)
    }

    /// The pieces of teeth in `core`, without specks.
    fn rows(&self, core: &Mask) -> Vec<Mask> {
        let width = core.bounds().map_or(0, |found| found.w());
        let teeth = morph::propagate(
            &self.teeth.and(core),
            &self.shaded.and(core),
            &morph::cross(),
        );
        let pieces = label(&teeth, false);
        let windows = pieces.windows();
        (1..=pieces.count)
            .filter(|&piece| 10 * windows[piece - 1].w() >= 3 * width)
            .map(|piece| pieces.mask(piece))
            .collect()
    }
}

/// How dark the darkest texel is that has to be crossed to get to each from
/// outside.
fn barred(dark: &Grid<u8>) -> Grid<u8> {
    let (h, w) = dark.shape();
    let mut due = vec![Vec::new(); 256];
    for (y, x, &level) in dark.cells() {
        if y == 0 || x == 0 || y + 1 == h || x + 1 == w {
            due[usize::from(level)].push((y, x));
        }
    }
    let mut bars = dark.map(|_| None);
    for level in 0..=u8::MAX {
        while let Some((y, x)) = due[usize::from(level)].pop() {
            if bars[(y, x)].replace(level).is_some() {
                continue;
            }
            let near = [
                (y.wrapping_sub(1), x),
                (y + 1, x),
                (y, x.wrapping_sub(1)),
                (y, x + 1),
            ];
            for at in near {
                if at.0 < h && at.1 < w && bars[at].is_none() {
                    due[usize::from(level.max(dark[at]))].push(at);
                }
            }
        }
    }
    bars.map(|level| level.unwrap_or(0))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use glam::dvec2;

    const LIP: [u8; 4] = [250, 214, 196, 255];
    const LINE: [u8; 4] = [120, 60, 55, 255];
    const CAVITY: [u8; 4] = [110, 45, 45, 255];
    const TONGUE: [u8; 4] = [246, 165, 155, 255];
    const TEETH: [u8; 4] = [252, 246, 236, 255];

    /// A mouth 81 texels wide on a patch of lip. Its upper edge is at row 8 and
    /// its lower one bows down by `depth`. `inside` paints what the line, two
    /// texels thick, goes round, by the column from the middle and the share of
    /// the gap.
    pub fn mouth(depth: f64, inside: impl Fn(f64, f64) -> [u8; 4]) -> Rgba8 {
        Rgba8::from_fn(depth as usize + 24, 91, |y, x| {
            let (dx, y) = (x as f64 - 45.0, y as f64 - 8.0);
            let gap = depth * (1.0 - (dx / 41.0).powi(2));
            let patch = (dx / 45.0).powi(2) + ((y - 0.5 * depth) / (0.5 * depth + 9.0)).powi(2);
            if gap > 0.0 && (0.0..=gap).contains(&y) {
                if y < 2.0 || gap - y < 2.0 {
                    LINE
                } else {
                    inside(dx, y / gap)
                }
            } else if patch < 1.0 {
                LIP
            } else {
                [0; 4]
            }
        })
    }

    fn middle(opening: &Opening) -> [f64; 2] {
        opening
            .edges
            .each_ref()
            .map(|edge| interp(45.0, &opening.xs, edge))
    }

    #[test]
    fn a_tongue_as_light_as_the_lips_stays_inside_the_mouth() {
        let drawn = mouth(40.0, |_, down| if down > 0.45 { TONGUE } else { CAVITY });
        let faint = drawn.like(|at| match drawn[at] {
            LINE if at.0 > 26 => [215, 140, 130, 255],
            own => own,
        });
        for picture in [drawn, faint] {
            let opening = Opening::read(&picture).unwrap();
            let [top, bottom] = middle(&opening);
            assert!(
                (top - 8.0).abs() < 0.6 && (bottom - 47.5).abs() < 0.8,
                "{top} {bottom}"
            );
            assert!(opening.teeth.iter().all(Option::is_none));
            let steps = opening.edges[1]
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs());
            assert!(steps.fold(0.0, f64::max) < 4.0);
        }
    }

    pub const BITE: [u8; 4] = [205, 190, 186, 255];

    /// Two rows of teeth that meet at row 23, with a line between them that
    /// fades out in the middle.
    pub fn grin() -> Rgba8 {
        mouth(30.0, |dx, down| {
            let bite = (down - 0.5).abs() < 0.035 && dx.abs() > 12.0;
            match dx.abs() {
                36.0.. => CAVITY,
                _ if bite => BITE,
                _ => TEETH,
            }
        })
    }

    #[test]
    fn a_picture_tells_how_deep_the_lower_lip_is_and_whether_a_shadow_ends_it() {
        let plain = mouth(40.0, |_, _| CAVITY);
        let shaded = plain.like(|at| match plain[at] {
            LIP if at.0 > 52 => [150, 90, 80, 255],
            own => own,
        });
        let below = [plain, shaded].map(|picture| {
            let opening = Opening::read(&picture).unwrap();
            let light = picture.map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)));
            let solid = picture.map(|p| p[3] > 100);
            Below::read(&light, &solid, &opening.xs, &opening.edges[1])
        });
        // The lip goes on for nine rows below the middle of the mouth.
        for Below { lip, .. } in below {
            assert!((lip[16] - 9.0).abs() < 1.0, "{}", lip[16]);
        }
        let [plain, shaded] = below.map(|below| below.shadow);
        assert!(plain.abs() < 1.0 && shaded > 50.0, "{plain} {shaded}");
    }

    #[test]
    fn a_grin_shows_two_rows_of_teeth_though_the_line_between_them_fades() {
        let opening = Opening::read(&grin()).unwrap();
        let [top, bottom] = middle(&opening);
        assert!(
            (top - 8.0).abs() < 0.6 && (bottom - 37.5).abs() < 0.8,
            "{top} {bottom}"
        );
        let [upper, lower] = opening.teeth.map(Option::unwrap);
        assert!((upper.share - 0.5).abs() < 0.05, "{}", upper.share);
        assert!((upper.share + lower.share - 1.0).abs() < 1e-9);
        assert!(upper.paint[(15, 45)] && !upper.paint[(31, 45)]);
        assert!(lower.paint[(31, 45)] && !lower.paint[(15, 45)]);
        assert!(upper.paint[(17, 20)] && !lower.paint[(17, 20)]);
    }

    /// How far the upper edge is off row 8 at most, `reach` columns to either
    /// side of the middle.
    fn off_line(picture: &Rgba8, reach: usize) -> f64 {
        let opening = Opening::read(picture).unwrap();
        let near = opening.xs.iter().zip(&opening.edges[0]);
        near.filter(|(x, _)| (*x - 45.0).abs() <= reach as f64)
            .fold(0.0, |most, (_, y)| most.max((y - 8.0).abs()))
    }

    #[test]
    fn teeth_as_thin_as_a_texel_leave_the_line_above_them_where_it_is() {
        // The line is paler than the dark of the mouth below the teeth.
        let thin = mouth(30.0, |dx, down| {
            let below = down * 30.0 * (1.0 - (dx / 41.0).powi(2)) - 2.0;
            if below < 5.0 * (1.0 - (dx / 34.0).powi(2)) {
                TEETH
            } else {
                CAVITY
            }
        });
        let faint = thin.map(|&p| if p == LINE { [190, 130, 120, 255] } else { p });
        assert!(off_line(&faint, 31) < 0.6, "{}", off_line(&faint, 31));
    }

    #[test]
    fn a_lip_in_shade_above_the_line_stays_out_of_the_mouth() {
        let open = mouth(40.0, |_, down| if down > 0.5 { TONGUE } else { CAVITY });
        let shaded = open.like(|(y, x)| {
            let near = x.abs_diff(45) < 14 && y < 8;
            match open[(y, x)] {
                LIP if near => [150, 122, 112, 255],
                own => own,
            }
        });
        assert!(off_line(&shaded, 30) < 0.8, "{}", off_line(&shaded, 30));
    }

    #[test]
    fn the_shade_in_the_corners_belongs_to_the_teeth() {
        let shaded = mouth(30.0, |dx, down| match dx.abs() {
            _ if down > 0.4 => CAVITY,
            26.0..33.0 => [160, 146, 140, 255],
            ..26.0 => TEETH,
            _ => CAVITY,
        });
        let [upper, _] = Opening::read(&shaded).unwrap().teeth;
        let width = upper.unwrap().paint.bounds().unwrap().w();
        assert!((63..68).contains(&width), "{width}");
    }

    #[test]
    fn a_row_bows_as_much_as_it_is_drawn_to() {
        let ends = [dvec2(4.0, 8.0), dvec2(86.0, 8.0)];
        for bow in [0.0, 6.0] {
            let picture = mouth(40.0, |dx, down| {
                let gap = 40.0 * (1.0 - (dx / 41.0).powi(2));
                let edge = 8.0 + bow * (1.0 - (dx / 32.0).powi(2));
                if dx.abs() < 32.0 && down * gap < edge {
                    TEETH
                } else {
                    CAVITY
                }
            });
            let [upper, _] = Opening::read(&picture).unwrap().teeth;
            let (found, wanted) = (upper.unwrap().bow(ends), bow * (20.5_f64 / 32.0).powi(2));
            assert!((found - wanted).abs() < 0.4, "{found} {wanted}");
        }
    }

    #[test]
    fn a_narrow_notch_in_an_edge_is_closed_and_a_wide_one_stays() {
        let bowl = |x: usize| 9.0 - (x as f64 - 20.0).abs() / 4.0;
        let whole: Vec<f64> = (0..41).map(bowl).collect();
        let cut = |by: usize| -> Vec<f64> {
            let cut = |(x, y): (usize, &f64)| if x.abs_diff(20) < by { 2.0 } else { *y };
            whole.iter().enumerate().map(cut).collect()
        };
        assert_eq!(notchless(&whole, 4.0), whole);
        let closed = notchless(&cut(3), 4.0);
        assert_eq!((closed[20], closed[0], closed[40]), (8.25, 4.0, 4.0));
        assert_eq!(notchless(&cut(8), 4.0)[20], 2.0);
    }

    #[test]
    fn rows_apart_are_told_by_where_they_are_and_one_row_has_no_bite() {
        let row = |from: f64, to: f64| {
            let picture = mouth(30.0, move |dx, down| {
                let teeth = dx.abs() < 32.0 && (from..to).contains(&down);
                let low = dx.abs() < 26.0 && down > 0.75;
                if teeth || (to < 0.5 && low) {
                    TEETH
                } else {
                    CAVITY
                }
            });
            let teeth = Opening::read(&picture).unwrap().teeth;
            teeth.map(|row| row.map(|row| (20.0 * row.share).round() / 20.0))
        };
        assert_eq!(row(0.0, 0.3), [Some(0.3), Some(0.25)]);
        assert_eq!(row(0.0, 0.8), [Some(0.8), None]);
    }

    #[test]
    fn paint_with_no_line_round_it_is_no_opening() {
        let plain = mouth(20.0, |_, _| LIP).map(|&p| if p == LINE { LIP } else { p });
        assert!(Opening::read(&plain).is_none());
        assert!(Opening::read(&Rgba8::new(4, 4, [0; 4])).is_none());
    }
}
