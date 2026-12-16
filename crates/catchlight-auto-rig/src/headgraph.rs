//! The head graph: the character's bare head drawn in nine views, turned and
//! nodded, which the head's turn and nod are fitted to.

pub mod shadow;

use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::face_landmarks::{Landmarks, POINTS};
use crate::grid::{Gray, Grid, Mask, Rgb8, Window};
use crate::ops::{morph, par, pil};
use crate::rig::frame::Anchors;
use crate::rig::layers::Rect;

/// The head drawn `yaw` and `pitch` of the way to its full turn and nod.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub yaw: f64,
    pub pitch: f64,
    /// Where each rest landmark is drawn, on the canvas, and how far to
    /// trust it; `None` where the view does not show it.
    pub points: [Option<(DVec2, f64)>; POINTS],
    /// Whether the view is registered to the rest picture. One that is not
    /// tells the head's shape but not its place.
    pub placed: bool,
    pub silhouette: Option<Silhouette>,
}

/// Where a view draws the bald head, read through the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Silhouette {
    head: Mask,
    /// Carries a canvas point onto `head`: `turn * p + shift`, `turn` as a
    /// complex factor.
    turn: DVec2,
    shift: DVec2,
}

impl Silhouette {
    #[must_use]
    pub const fn new(head: Mask, turn: DVec2, shift: DVec2) -> Self {
        Self { head, turn, shift }
    }

    fn at(&self, p: DVec2) -> DVec2 {
        dvec2(
            self.turn.x * p.x - self.turn.y * p.y,
            self.turn.y * p.x + self.turn.x * p.y,
        ) + self.shift
    }

    /// Whether the head covers `p` on the canvas.
    #[must_use]
    pub fn covers(&self, p: DVec2) -> bool {
        let at = self.at(p);
        at.x >= 0.0
            && at.y >= 0.0
            && (at.x as usize) < self.head.w()
            && (at.y as usize) < self.head.h()
            && self.head[(at.y as usize, at.x as usize)]
    }
}

#[derive(Debug, Clone)]
pub struct Front {
    pub silhouette: Silhouette,
    picture: Rgb8,
}

impl Front {
    pub(crate) fn new(silhouette: Silhouette, graph: &Rgb8) -> Self {
        let x = (graph.w() as f64 / 3.0).round() as usize;
        let y = (graph.h() as f64 / 3.0).round() as usize;
        let picture = graph.crop(Window {
            x0: x,
            y0: y,
            x1: x + silhouette.head.w(),
            y1: y + silhouette.head.h(),
        });
        Self {
            silhouette,
            picture,
        }
    }

    pub(crate) fn colour(&self, canvas: DVec2) -> Option<[f32; 3]> {
        let p = self.silhouette.at(canvas) - 0.5;
        self.silhouette.covers(canvas).then(|| {
            crate::ops::sample::at_rgb(&self.picture, p.y, p.x, crate::ops::filter::Edge::Nearest)
                .map(|v| v as f32)
        })
    }
}

pub const SIZE: (usize, usize) = (2048, 2048);
pub const PROMPT: &str = "\
    Use the supplied picture only as the identity and drawing-style reference for this \
    character. Draw ONE head-turn chart: exactly THREE COLUMNS by THREE ROWS, nine views of \
    this character's head, neck and shoulders, and nothing else. No labels, text, numbers, \
    arrows or borders.\n\
    The character is drawn BALD in every cell: no hair at all, no hat, hood, ribbon or other \
    headwear, no glasses, so the whole smooth skull, both ears, the eyebrows and the full \
    outline of the face show. Keep the face exactly this character's: the same eyes, eyebrows, \
    nose, mouth, skin colour, line work and shading, and the same clothes at the neckline.\n\
    The centre cell shows the head exactly as in the reference: facing the viewer squarely, \
    level.\n\
    Columns: in the LEFT column the head is turned about 30 degrees toward the viewer's left, \
    so the face points to the left side of the image; in the MIDDLE column it is not turned; \
    in the RIGHT column it is turned about 30 degrees toward the viewer's right.\n\
    Rows: in the TOP row the head is tilted up about 25 degrees, chin raised, so the underside \
    of the jaw shows; in the MIDDLE row it is level; in the BOTTOM row it is tilted down about \
    25 degrees, chin lowered toward the chest, so more of the top of the skull shows.\n\
    The four corner cells combine their column's turn with their row's tilt.\n\
    Only the head moves, turning on the neck like a person turning their head while the chest \
    keeps facing the camera. In every cell the shoulders, the collar and the base of the neck \
    are identical: the same place, the same size, level and symmetric. The head is the same \
    size in every cell: one common scale, no zoom. The eyes are open and look the way the face \
    points; the expression is neutral with the mouth closed.\n\
    Each cell has a plain white background. Equal square cells, thin even white gutters, every \
    cell used once.";

const SENT: usize = 1024;
/// A channel this dark or darker is drawn on, not the white page.
const PAPER: u8 = 236;
/// A face read with a lower mean score than this is not one.
const FACE: f64 = 0.6;
const VIEW: f64 = 0.5;
const POINT: f64 = 0.4;
/// The fewest views a fit is worth making from.
const VIEWS: usize = 4;
/// Shares of a cell: the shoulders' band, and how far it is looked for.
const BAND: [f64; 4] = [0.1, 0.72, 0.9, 0.96];
const REACH: f64 = 0.12;
const SAME_BODY: f64 = 0.4;
/// Eyes that rise and drop this far apart against the shoulders, in eye
/// spans, are a nod.
const SLIDE: f64 = 0.16;
/// The band's longer side while it is looked for, in pixels.
const COARSE: f64 = 96.0;

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

/// The head and shoulders as sent with [`PROMPT`]: `picture` shows the
/// canvas from `origin` at `scale` pixels a unit.
#[derive(Debug, Clone)]
pub struct Frame {
    pub picture: Rgb8,
    origin: DVec2,
    scale: f64,
}

pub fn frame(reference: &Rgb8, a: &Anchors) -> Result<Frame> {
    let (top, bottom) = (a.face.y0 - 0.7 * a.ry, a.chin_y + 0.72 * a.ry);
    let side = (4.4 * a.rx).max(bottom - top).ceil();
    let centre = a.roll.to_canvas(dvec2(a.cx, f64::midpoint(top, bottom)));
    let origin = (centre - side / 2.0).floor();
    let (h, w) = reference.shape();
    let shown = |from: f64, most: usize| {
        (from.clamp(0.0, most as f64) as usize)..((from + side).clamp(0.0, most as f64) as usize)
    };
    let (columns, rows) = (shown(origin.x, w), shown(origin.y, h));
    if columns.is_empty() || rows.is_empty() {
        return Err(refused("the head lies outside the drawing"));
    }
    let mut page = Rgb8::new(side as usize, side as usize, [255; 3]);
    let window = Window {
        y0: rows.start,
        y1: rows.end,
        x0: columns.start,
        x1: columns.end,
    };
    let at = dvec2(columns.start as f64, rows.start as f64) - origin;
    page.paste(at.y as usize, at.x as usize, &reference.crop(window));
    let sent = (side as usize).min(SENT);
    Ok(Frame {
        picture: pil::resize(&page, (sent, sent), pil::Filter::Lanczos),
        origin,
        scale: sent as f64 / side,
    })
}

/// What carries the turned views onto the middle one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Each view's drawn shoulders, matched to the middle cell's. A view
    /// whose shoulders do not match is not placed.
    Shoulders,
    /// The cells alone, taken to share one camera, since no view's
    /// shoulders matched.
    Camera,
}

#[derive(Debug, Clone)]
pub struct Reading {
    /// The head's landmarks at rest, on the canvas.
    pub rest: [DVec2; POINTS],
    pub views: Vec<View>,
    pub placement: Placement,
    /// Where the middle view draws the bald head.
    pub middle: Option<Silhouette>,
    pub cast: shadow::Cast,
    pub doubts: Vec<String>,
}

const fn whole(picture: &Rgb8) -> Rect {
    Rect::new(0.0, 0.0, picture.w() as f64, picture.h() as f64)
}

fn mean_score(found: &Landmarks) -> f64 {
    found.iter().map(|point| point.score).sum::<f64>() / POINTS as f64
}

fn mean(points: &[DVec2]) -> DVec2 {
    points.iter().sum::<DVec2>() / points.len().max(1) as f64
}

/// How far the nose sits from between the eyes, in eye spans: across grows
/// as the head turns to the viewer's right, down as it nods down.
fn lean(found: &Landmarks) -> DVec2 {
    let at = |points: std::ops::Range<usize>| {
        mean(
            &found[points]
                .iter()
                .map(|point| point.at)
                .collect::<Vec<_>>(),
        )
    };
    let (left, right) = (at(11..17), at(17..23));
    (found[23].at - left.midpoint(right)) / left.distance(right).max(1e-6)
}

fn gray(picture: &Rgb8, window: Window, step: usize) -> Gray {
    let (h, w) = (window.h() / step, window.w() / step);
    Grid::from_fn(h, w, |y, x| {
        let mut sum = 0.0;
        for dy in 0..step {
            for dx in 0..step {
                let [r, g, b] = picture[(window.y0 + y * step + dy, window.x0 + x * step + dx)];
                sum += 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
            }
        }
        sum / (step * step) as f32
    })
}

/// Where `band` lies in `field`, as its top left corner there, with how
/// alike the two are, -1..1.
fn find(field: &Gray, band: &Gray) -> Option<(DVec2, f64)> {
    let (h, w) = band.shape();
    if h == 0 || w == 0 || field.h() < h || field.w() < w {
        return None;
    }
    let count = (h * w) as f64;
    let mean = band.data().iter().map(|&v| f64::from(v)).sum::<f64>() / count;
    let spread: f64 = band
        .data()
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum();
    if spread / count < 4.0 {
        return None;
    }
    let places: Vec<(usize, usize)> = (0..=field.h() - h)
        .flat_map(|y| (0..=field.w() - w).map(move |x| (y, x)))
        .collect();
    let alike = par::map(&places, |&(top, left)| {
        let (mut sum, mut squares, mut cross) = (0.0, 0.0, 0.0);
        for y in 0..h {
            let row = &field.row(top + y)[left..left + w];
            for (&seen, &wanted) in row.iter().zip(band.row(y)) {
                let (seen, wanted) = (f64::from(seen), f64::from(wanted));
                sum += seen;
                squares += seen * seen;
                cross += seen * (wanted - mean);
            }
        }
        let seen_spread = squares - sum * sum / count;
        if seen_spread <= 0.0 {
            return -1.0;
        }
        cross / (seen_spread * spread).sqrt()
    });
    let best = (0..places.len()).max_by(|&a, &b| alike[a].total_cmp(&alike[b]))?;
    let (top, left) = places[best];
    Some((dvec2(left as f64, top as f64), alike[best]))
}

/// How far `cell`'s shoulders lie from where the middle cell has them.
fn slid(graph: &Rgb8, cell: &Rect, middle: &Rect) -> Option<DVec2> {
    let side = cell.w().min(cell.h());
    let step = ((BAND[2] - BAND[0]) * side / COARSE).floor().max(1.0) as usize;
    let edge = |at: f64, most: usize| at.round().clamp(0.0, most as f64) as usize;
    let window = |from: DVec2, grow: f64| Window {
        y0: edge(from.y + BAND[1] * side - grow, graph.h()),
        y1: edge(from.y + BAND[3] * side + grow, graph.h()),
        x0: edge(from.x + BAND[0] * side - grow, graph.w()),
        x1: edge(from.x + BAND[2] * side + grow, graph.w()),
    };
    let wanted = window(dvec2(middle.x0, middle.y0), 0.0);
    let corner = |window: Window| dvec2(window.x0 as f64, window.y0 as f64);
    let look = |from: DVec2, grow: f64, step: usize| {
        let searched = window(from, grow);
        let (at, alike) = find(&gray(graph, searched, step), &gray(graph, wanted, step))?;
        Some((corner(searched) + at * step as f64 - corner(wanted), alike))
    };
    let (rough, _) = look(dvec2(cell.x0, cell.y0), REACH * side, step)?;
    let (moved, alike) = look(dvec2(middle.x0, middle.y0) + rough, step as f64, 1)?;
    (alike >= SAME_BODY).then(|| moved - dvec2(cell.x0 - middle.x0, cell.y0 - middle.y0))
}

fn features(found: &Landmarks) -> DVec2 {
    mean(
        &found[5..POINTS]
            .iter()
            .map(|point| point.at)
            .collect::<Vec<_>>(),
    )
}

/// The turn and scale that carry the middle view's features onto the rest
/// picture's, as a complex factor.
fn carried(middle: &Landmarks, rest: &Landmarks) -> DVec2 {
    let (from, to) = (features(middle), features(rest));
    let (mut cross, mut size) = (DVec2::ZERO, 0.0);
    for point in 5..POINTS {
        let (a, b) = (middle[point].at - from, rest[point].at - to);
        cross += dvec2(a.dot(b), a.perp_dot(b));
        size += a.length_squared();
    }
    cross / size.max(f64::MIN_POSITIVE)
}

/// The head drawn in `cell` of `graph`, its holes filled, as far as it
/// reaches from `inside`, in the cell's pixels.
fn head(graph: &Rgb8, cell: &Rect, inside: DVec2) -> Option<Mask> {
    let edge = |at: f64, most: usize| (at.round().max(0.0) as usize).min(most);
    let window = Window {
        y0: edge(cell.y0, graph.h()),
        y1: edge(cell.y1, graph.h()),
        x0: edge(cell.x0, graph.w()),
        x1: edge(cell.x1, graph.w()),
    };
    let drawn = Grid::from_fn(window.h(), window.w(), |y, x| {
        graph[(window.y0 + y, window.x0 + x)]
            .into_iter()
            .min()
            .is_some_and(|darkest| darkest < PAPER)
    });
    let filled = morph::fill_holes(&drawn);
    let seed = inside - dvec2(window.x0 as f64, window.y0 as f64);
    let (y, x) = (seed.y.floor(), seed.x.floor());
    if y < 0.0 || x < 0.0 || y as usize >= filled.h() || x as usize >= filled.w() {
        return None;
    }
    let (y, x) = (y as usize, x as usize);
    if !filled[(y, x)] {
        return None;
    }
    let seed = Grid::from_fn(filled.h(), filled.w(), |row, column| {
        (row, column) == (y, x)
    });
    Some(morph::propagate(&seed, &filled, &morph::cross()))
}

/// Reads `graph`, drawn from `frame` by [`PROMPT`]. `locate` finds the
/// face inside a region of a picture.
pub fn read(graph: &Rgb8, frame: &Frame, locate: impl Fn(&Rgb8, &Rect) -> Landmarks) -> Reading {
    let mut doubts = Vec::new();
    let mut rest = locate(&frame.picture, &whole(&frame.picture));
    if mean_score(&rest) < FACE {
        doubts.push("no face is found in the drawing".to_owned());
    }
    for point in &mut rest {
        point.at = frame.origin + point.at / frame.scale;
    }
    let (w, h) = (graph.w() as f64 / 3.0, graph.h() as f64 / 3.0);
    let cell = |row: usize, column: usize| {
        let (x, y) = (column as f64 * w, row as f64 * h);
        Rect::new(x, y, x + w, y + h)
    };
    let found: Vec<Landmarks> = (0..9)
        .map(|at| locate(graph, &cell(at / 3, at % 3)))
        .collect();
    let middle = &found[4];
    if mean_score(middle) < FACE {
        doubts.push("no face is found in the middle view".to_owned());
    }
    let turned = |row: usize| [0, 1, 2].map(|column| lean(&found[row * 3 + column]).x);
    let nodded = |column: usize| [0, 1, 2].map(|row| lean(&found[row * 3 + column]).y);
    let across = turned(1);
    if !(across[0] < across[1] - 0.08 && across[2] > across[1] + 0.08) {
        doubts.push("the columns do not turn from the viewer's left to the right".to_owned());
    }
    let down = nodded(1);
    // One of the two rows is often drawn nodding far less than the other.
    let leans = down[0] < down[1] && down[1] < down[2] && down[2] - down[0] > 0.06;
    let carry = carried(middle, &rest);
    let (from, to) = (features(middle), features(&rest));
    let back = dvec2(carry.x, -carry.y) / carry.length_squared().max(f64::MIN_POSITIVE);
    let turned = |p: DVec2| dvec2(back.x * p.x - back.y * p.y, back.y * p.x + back.x * p.y);
    let outline = |row: usize, column: usize, seen: &Landmarks, offset: DVec2| {
        let here = cell(row, column);
        let eyes = mean(&seen[11..23].iter().map(|p| p.at).collect::<Vec<_>>());
        head(graph, &here, eyes).map(|mask| {
            let shift = from + offset - dvec2(here.x0, here.y0) - turned(to);
            Silhouette::new(mask, back, shift)
        })
    };
    let middle_outline = outline(1, 1, middle, DVec2::ZERO);
    let home = cell(1, 1);
    let mut casts = [None; 9];
    casts[4] = shadow::measure(graph, &home, middle, middle, DVec2::ZERO);
    let shown: Vec<(usize, Option<DVec2>)> = (0..9)
        .filter(|&at| at != 4 && mean_score(&found[at]) >= VIEW)
        .map(|at| (at, slid(graph, &cell(at / 3, at % 3), &home)))
        .collect();
    let placement = if shown.iter().any(|(_, slide)| slide.is_some()) {
        Placement::Shoulders
    } else {
        Placement::Camera
    };
    let mut views = Vec::new();
    for (at, slide) in shown {
        let (row, column, seen) = (at / 3, at % 3, &found[at]);
        let here = cell(row, column);
        let placed = slide.is_some() || placement == Placement::Camera;
        let offset = dvec2(here.x0 - home.x0, here.y0 - home.y0) + slide.unwrap_or(DVec2::ZERO);
        if placed {
            casts[at] = shadow::measure(graph, &here, middle, seen, offset);
        }
        let points = std::array::from_fn(|point| {
            let (seen, middle, rest) = (seen[point], middle[point], rest[point]);
            if seen.score.min(middle.score).min(rest.score) < POINT {
                return None;
            }
            let moved = seen.at - offset - middle.at;
            let moved = dvec2(
                carry.x * moved.x - carry.y * moved.y,
                carry.y * moved.x + carry.x * moved.y,
            );
            let trust = (seen.score.min(1.0) * middle.score.min(1.0)).sqrt();
            Some((rest.at + moved, trust))
        });
        let silhouette = outline(row, column, seen, offset);
        views.push(View {
            yaw: column as f64 - 1.0,
            pitch: 1.0 - row as f64,
            points,
            placed,
            silhouette,
        });
    }
    // A drawn nod may slide the features over the skull and leave the nose
    // as far below the eyes as it was.
    let eyes = 11..23;
    let span = mean(&rest[11..17].iter().map(|p| p.at).collect::<Vec<_>>())
        .distance(mean(&rest[17..23].iter().map(|p| p.at).collect::<Vec<_>>()));
    let dropped = |pitch: f64| {
        let view = views
            .iter()
            .find(|view| view.yaw == 0.0 && view.pitch == pitch && view.placed)?;
        let drops: Vec<f64> = eyes
            .clone()
            .filter_map(|point| Some(view.points[point]?.0.y - rest[point].at.y))
            .collect();
        (!drops.is_empty()).then(|| drops.iter().sum::<f64>() / drops.len() as f64 / span.max(1e-6))
    };
    let slides = matches!(
        (dropped(1.0), dropped(-1.0)),
        (Some(up), Some(down)) if up < 0.0 && down > 0.0 && down - up > SLIDE
    );
    if !(leans || slides) {
        doubts.push("the rows do not nod from up to down".to_owned());
    }
    if views.len() < VIEWS {
        doubts.push(format!(
            "only {} of the eight turned views show a face",
            views.len()
        ));
    }
    Reading {
        rest: rest.map(|point| point.at),
        views,
        placement,
        middle: middle_outline,
        cast: shadow::Cast::fit(&casts),
        doubts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_landmarks::Landmark;
    use crate::rig::frame::{self, tests::portrait};

    const CELL: usize = 240;

    /// A face's points about its middle, the nose leading the rest by `lead`.
    fn face(middle: DVec2, size: f64, lead: DVec2) -> Landmarks {
        leading(middle, size, lead, lead * 2.0)
    }

    /// A face whose points all sit `lead` from where they rest, but the
    /// nose, which sits `nose` from it.
    fn leading(middle: DVec2, size: f64, lead: DVec2, nose: DVec2) -> Landmarks {
        std::array::from_fn(|point| {
            let across = (point % 6) as f64 / 5.0 - 0.5;
            let at = match point {
                0..=4 => dvec2(
                    (point as f64 - 2.0) / 2.0,
                    1.0 - (point as f64 - 2.0).abs() / 2.0,
                ),
                5..=10 => dvec2(across, -0.5),
                11..=16 => dvec2(-0.5 + across * 0.3, -0.2),
                17..=22 => dvec2(0.5 + across * 0.3, -0.2),
                23 => dvec2(0.0, 0.2),
                _ => dvec2(across * 0.4, 0.6),
            };
            let lead = if point == 23 { nose } else { lead };
            Landmark {
                at: middle + at * size + lead,
                score: 1.0,
            }
        })
    }

    fn slide(row: usize, column: usize) -> DVec2 {
        dvec2(column as f64 * 5.0 - 3.0, 4.0 - row as f64 * 3.0)
            * f64::from(u8::from(row != 1 || column != 1))
    }

    fn lead(row: usize, column: usize) -> DVec2 {
        dvec2((column as f64 - 1.0) * 10.0, (row as f64 - 1.0) * 8.0)
    }

    fn graph() -> Rgb8 {
        Grid::from_fn(3 * CELL, 3 * CELL, |y, x| {
            let at = dvec2((x % CELL) as f64, (y % CELL) as f64) - slide(y / CELL, x / CELL);
            if at.y < 0.6 * CELL as f64 {
                return [255; 3];
            }
            let shade = 128.0 + 100.0 * (0.0005 * at.x * at.x).sin() * (0.0008 * at.y * at.y).cos();
            [shade as u8; 3]
        })
    }

    fn sent() -> Frame {
        Frame {
            picture: Rgb8::new(200, 200, [255; 3]),
            origin: dvec2(100.0, 50.0),
            scale: 0.5,
        }
    }

    fn located(swap: bool) -> impl Fn(&Rgb8, &Rect) -> Landmarks {
        drawn(swap, dvec2(1.0, 1.0), 2.0, slide)
    }

    /// A graph whose views lead by `nod` times the usual, the nose `nose`
    /// times as far down as the rest, each face slid as `slide` says.
    fn drawn(
        swap: bool,
        nod: DVec2,
        nose: f64,
        slide: fn(usize, usize) -> DVec2,
    ) -> impl Fn(&Rgb8, &Rect) -> Landmarks {
        move |picture, region| {
            if picture.w() == 200 {
                return face(dvec2(100.0, 90.0), 40.0, DVec2::ZERO);
            }
            let (row, column) = ((region.cy() as usize) / CELL, (region.cx() as usize) / CELL);
            let drawn = if swap { 2 - column } else { column };
            let corner = dvec2((column * CELL) as f64, (row * CELL) as f64);
            let middle = corner + dvec2(120.0, 90.0) + slide(row, column);
            let lead = lead(row, drawn) * nod;
            leading(middle, 20.0, lead, lead * dvec2(2.0, nose))
        }
    }

    /// Every turned view is placed and carries the rest face by its lead.
    fn carried_by_their_leads(read: &Reading) {
        assert_eq!((read.doubts.as_slice(), read.views.len()), (&[][..], 8));
        let rest = face(dvec2(300.0, 230.0), 80.0, DVec2::ZERO);
        for (point, at) in read.rest.iter().enumerate() {
            assert!(at.distance(rest[point].at) < 1e-9, "{point}");
        }
        for view in &read.views {
            assert!(view.placed);
            let (row, column) = ((1.0 - view.pitch) as usize, (view.yaw + 1.0) as usize);
            for (point, seen) in view.points.iter().enumerate() {
                let lead = lead(row, column) * if point == 23 { 8.0 } else { 4.0 };
                let (at, trust) = seen.unwrap();
                assert!(
                    at.distance(rest[point].at + lead) < 1e-6,
                    "{row} {column} {point}"
                );
                assert_eq!(trust, 1.0);
            }
        }
    }

    #[test]
    fn views_are_carried_to_the_canvas_against_their_shoulders() {
        let read = read(&graph(), &sent(), located(false));
        assert_eq!(read.placement, Placement::Shoulders);
        carried_by_their_leads(&read);
    }

    #[test]
    fn views_without_shoulders_are_carried_by_one_camera() {
        let bare = Rgb8::new(3 * CELL, 3 * CELL, [255; 3]);
        let still = drawn(false, dvec2(1.0, 1.0), 2.0, |_, _| DVec2::ZERO);
        let read = read(&bare, &sent(), still);
        assert_eq!(read.placement, Placement::Camera);
        carried_by_their_leads(&read);
    }

    #[test]
    fn a_graph_laid_out_the_other_way_round_is_doubted() {
        let read = read(&graph(), &sent(), located(true));
        assert!(read.doubts[0].contains("columns"), "{:?}", read.doubts);
    }

    #[test]
    fn a_nod_may_slide_the_features_over_the_skull() {
        let slid = read(&graph(), &sent(), drawn(false, dvec2(1.0, 1.0), 1.0, slide));
        assert_eq!((slid.doubts.as_slice(), slid.views.len()), (&[][..], 8));
        let level = read(&graph(), &sent(), drawn(false, dvec2(1.0, 0.0), 2.0, slide));
        assert_eq!(level.doubts, ["the rows do not nod from up to down"]);
    }

    #[test]
    fn a_view_without_shoulders_is_not_placed() {
        let mut bare = graph();
        for y in 0..CELL {
            for x in 0..CELL {
                bare[(y, x)] = [255; 3];
            }
        }
        let read = read(&bare, &sent(), located(false));
        let placed: Vec<bool> = read.views.iter().map(|view| view.placed).collect();
        assert_eq!(placed, [false, true, true, true, true, true, true, true]);
    }

    #[test]
    fn the_frame_shows_the_head_and_shoulders_on_white() {
        let stack = portrait();
        let a = frame::measure(&stack).unwrap();
        let drawing = Grid::from_fn(400, 300, |y, x| [x as u8, y as u8, 7]);
        let sent = frame(&drawing, &a).unwrap();
        let side = sent.picture.h();
        assert_eq!((sent.picture.w(), sent.scale), (side, 1.0));
        assert!(sent.origin.y < 0.0 && side as f64 >= 4.4 * a.rx);
        assert_eq!(sent.picture[(0, side / 2)], [255; 3]);
        let eye = dvec2(a.cx, a.eye_y).floor();
        let shown = eye - sent.origin;
        assert_eq!(
            sent.picture[(shown.y as usize, shown.x as usize)],
            [eye.x as u8, eye.y as u8, 7]
        );
    }

    #[test]
    fn a_drawn_head_is_read_whole_from_inside_it() {
        let page = Grid::from_fn(60, 60, |y, x| {
            let (dx, dy) = (x as f64 - 30.0, y as f64 - 30.0);
            let r = dx.hypot(dy);
            if r < 6.0 || r >= 20.0 {
                [255; 3]
            } else {
                [230, 190, 170]
            }
        });
        let cell = Rect::new(10.0, 0.0, 60.0, 60.0);
        let head = head(&page, &cell, dvec2(30.0, 45.0)).unwrap();
        assert_eq!((head.h(), head.w()), (60, 50));
        assert!(head[(30, 20)] && head[(45, 20)]);
        assert!(!head[(2, 2)] && !head[(30, 45)]);
        assert!(super::head(&page, &cell, dvec2(55.0, 5.0)).is_none());
    }
}
