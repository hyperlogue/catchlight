//! The head graph: the character's bare head drawn in nine views, turned and
//! nodded, which the head's turn and nod are fitted to.

pub mod shadow;
mod solid;

use std::sync::Arc;

use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::face_landmarks::{Framing, Landmarks, POINTS};
use crate::grid::{Grid, Mask, Rgb8, Window};
use crate::ops::filter::Edge;
use crate::ops::{morph, par, pil, sample};
use crate::rig::frame::Anchors;
use crate::rig::head_fit::ViewPose;
use crate::rig::layers::Rect;
use solid::{Atlas, Camera, Shown};

/// A head turned `yaw` and nodded `pitch` of the way to its full turn and
/// nod: toward the viewer's right and up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub yaw: f64,
    pub pitch: f64,
}

const CELLS: [&str; 9] = [
    "top-left",
    "top",
    "top-right",
    "left",
    "centre",
    "right",
    "bottom-left",
    "bottom",
    "bottom-right",
];

impl Pose {
    /// The pose of the graph's cell at `row` and `column`.
    #[must_use]
    pub fn of_cell(row: usize, column: usize) -> Self {
        Self {
            yaw: column as f64 - 1.0,
            pitch: 1.0 - row as f64,
        }
    }

    /// The nearest of the graph's nine poses.
    #[must_use]
    pub fn node(self) -> Self {
        Self {
            yaw: self.yaw.round().clamp(-1.0, 1.0) + 0.0,
            pitch: self.pitch.round().clamp(-1.0, 1.0) + 0.0,
        }
    }

    /// The graph's cell that draws the nearest of its nine poses, counted
    /// along the rows from the top left.
    #[must_use]
    pub fn cell(self) -> usize {
        let node = self.node();
        (1.0 - node.pitch) as usize * 3 + (node.yaw + 1.0) as usize
    }

    /// The name of [`Self::cell`].
    #[must_use]
    pub fn cell_name(self) -> &'static str {
        CELLS[self.cell()]
    }
}

/// The head turned and nodded from the drawing's own pose.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// The way it is turned and nodded, each -1, 0 or 1.
    pub node: Pose,
    /// How far, in shares of the full turn and nod.
    pub pose: Pose,
    /// Where each rest landmark goes, on the canvas, and how far to trust
    /// it; `None` where the pictures do not show it.
    pub points: [Option<(DVec2, f64)>; POINTS],
    pub silhouette: Option<Silhouette>,
}

/// A head drawn in one of the graph's cells, by its share in a silhouette.
#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    cell: usize,
    /// How deep inside the head each texel of the cell lies, and how far
    /// outside below zero.
    depth: Arc<Grid<f64>>,
    share: f64,
    /// Carries the silhouette's own place on the camera onto the cell's.
    shift: DVec2,
    /// Where a mirror stands that shows the head turned the other way.
    mirror: Option<f64>,
}

impl Drawn {
    fn at(&self, camera: DVec2) -> DVec2 {
        let p = self
            .mirror
            .map_or(camera, |axis| dvec2(2.0 * axis - camera.x, camera.y));
        p + self.shift
    }

    fn depth(&self, camera: DVec2) -> f64 {
        let p = self.at(camera);
        let (w, h) = (self.depth.w() as f64, self.depth.h() as f64);
        let inside = p.clamp(DVec2::ZERO, dvec2(w, h));
        let depth = sample::at(&self.depth, inside.y - 0.5, inside.x - 0.5, Edge::Nearest);
        depth - 2.0 * p.distance(inside)
    }
}

/// Where the bald head is at one pose, read through the canvas: the drawn
/// heads nearest the pose, the nearest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Silhouette {
    heads: Vec<Drawn>,
    /// Carries a canvas point onto the graph's camera: `turn * p + shift`,
    /// `turn` as a complex factor.
    turn: DVec2,
    shift: DVec2,
}

fn depths(head: &Mask) -> Grid<f64> {
    let outside = sample::distance(&head.map(|&inside| !inside));
    let mut depth = sample::distance(head);
    for (depth, outside) in depth.data_mut().iter_mut().zip(outside.data()) {
        *depth -= outside;
    }
    depth
}

impl Silhouette {
    #[cfg(test)]
    #[must_use]
    pub fn new(head: &Mask, turn: DVec2, shift: DVec2) -> Self {
        Self {
            heads: vec![Drawn {
                cell: 4,
                depth: Arc::new(depths(head)),
                share: 1.0,
                shift: DVec2::ZERO,
                mirror: None,
            }],
            turn,
            shift,
        }
    }

    fn at(&self, p: DVec2) -> DVec2 {
        dvec2(
            self.turn.x * p.x - self.turn.y * p.y,
            self.turn.y * p.x + self.turn.x * p.y,
        ) + self.shift
    }

    pub(crate) fn clipped_top(&self) -> bool {
        self.heads.first().is_none_or(|head| {
            head.depth.h() == 0 || head.depth.row(0).iter().any(|&depth| depth > 0.0)
        })
    }

    /// Whether the head covers `p` on the canvas.
    #[must_use]
    pub fn covers(&self, p: DVec2) -> bool {
        let at = self.at(p);
        let depth: f64 = self.heads.iter().map(|h| h.share * h.depth(at)).sum();
        depth > 0.0
    }
}

/// The bald head as the drawing holds it.
#[derive(Debug, Clone)]
pub struct Front {
    pub silhouette: Silhouette,
    picture: Rgb8,
}

impl Front {
    pub(crate) fn new(silhouette: Silhouette, graph: &Rgb8) -> Option<Self> {
        let head = silhouette.heads.first()?;
        let origin = |index: usize, side: usize| (index * side) as f64 / 3.0;
        let x = origin(head.cell % 3, graph.w()).round() as usize;
        let y = origin(head.cell / 3, graph.h()).round() as usize;
        let picture = graph.crop(Window {
            x0: x,
            y0: y,
            x1: x + head.depth.w(),
            y1: y + head.depth.h(),
        });
        Some(Self {
            silhouette,
            picture,
        })
    }

    pub(crate) fn colour(&self, canvas: DVec2) -> Option<[f32; 3]> {
        let p = self.silhouette.heads[0].at(self.silhouette.at(canvas)) - 0.5;
        self.silhouette
            .covers(canvas)
            .then(|| sample::at_rgb(&self.picture, p.y, p.x, Edge::Nearest).map(|v| v as f32))
    }
}

pub const SIZE: (usize, usize) = (2048, 2048);
pub const PROMPT: &str = "\
    Use the supplied picture as the identity, drawing-style and framing reference for this \
    character. Draw ONE head-turn chart: exactly THREE COLUMNS by THREE ROWS, nine views of \
    this character's head, neck and shoulders, and nothing else. No labels, text, numbers, \
    arrows or borders.\n\
    The character is drawn BALD in every cell: no hair at all, no hat, hood, ribbon or other \
    headwear, no glasses, so the whole smooth skull, both ears, the eyebrows and the full \
    outline of the face show. Keep the face exactly this character's: the same eyes, eyebrows, \
    nose, mouth, skin colour, line work and shading, and the same clothes at the neckline.\n\
    One fixed camera films all nine cells: every cell has the reference's framing, scale and \
    place, with no zoom, pan, crop or re-centring from one cell to another. The centre cell \
    shows the head exactly as in the reference, in the same place and at the same size: facing \
    the viewer squarely, level.\n\
    Columns: in the LEFT column the head is turned about 30 degrees toward the viewer's left, \
    so the face points to the left side of the image; in the MIDDLE column it is not turned; \
    in the RIGHT column it is turned about 30 degrees toward the viewer's right.\n\
    Rows: in the TOP row the head is tilted up about 25 degrees, chin raised, so the underside \
    of the jaw shows; in the MIDDLE row it is level; in the BOTTOM row it is tilted down about \
    25 degrees, chin lowered toward the chest, so more of the top of the skull shows.\n\
    The four corner cells combine their column's turn with their row's tilt.\n\
    Only the head moves, turning on the neck like a person turning their head while the chest \
    keeps facing the camera. As the camera stays put, the shoulders, the collar and the base of \
    the neck stay where the reference has them in every cell, and the head keeps its size. The \
    eyes are open and look the way the face points; the expression is neutral with the mouth \
    closed.\n\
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
/// The least turn and nod, in degrees, that tell how far a full one is.
const TURNED: f64 = 10.0;
const NODDED: f64 = 4.0;
/// The full nod of a graph that draws none.
const NOD: f64 = 12.0;
/// How far past the graph's own poses, in degrees, a head that is drawn
/// turned or nodded may go on the same way, and the least share of the full
/// turn and nod it always keeps.
const PAST_TURN: f64 = 8.0;
const PAST_NOD: f64 = 5.0;
const LEAST: f64 = 0.4;
/// How much of the angle it is drawn at such a head may add to a full turn or
/// nod the other way, to get past the middle.
const BACK: f64 = 0.35;
/// Heads drawn this far from a pose, in degrees, give its silhouette about a
/// third as much as one at the pose.
const BLEND: f64 = 10.0;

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

/// How the drawing itself holds the head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Home {
    /// In radians toward the viewer's right and up.
    pub yaw: f64,
    pub pitch: f64,
    /// Where the canvas shows the axis the head turns about.
    pub axis: DVec2,
}

#[derive(Debug, Clone)]
pub struct Reading {
    /// The head's landmarks at rest, on the canvas.
    pub rest: [DVec2; POINTS],
    pub home: Option<Home>,
    /// The head turned and nodded each way from rest.
    pub views: Vec<View>,
    /// The bald head at rest.
    pub bald: Option<Silhouette>,
    /// The pose each view of the graph is drawn at.
    pub drawn: Vec<ViewPose>,
    /// The neck's shadow as each cell draws it.
    pub casts: [Option<shadow::Light>; 9],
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

fn features(points: &[DVec2; POINTS]) -> DVec2 {
    mean(&points[5..])
}

/// The turn and scale that carry the features in `from` onto those in `to`,
/// as a complex factor.
fn carried(from: &[DVec2; POINTS], to: &[DVec2; POINTS]) -> DVec2 {
    let (home, there) = (features(from), features(to));
    let (mut cross, mut size) = (DVec2::ZERO, 0.0);
    for point in 5..POINTS {
        let (a, b) = (from[point] - home, to[point] - there);
        cross += dvec2(a.dot(b), a.perp_dot(b));
        size += a.length_squared();
    }
    cross / size.max(f64::MIN_POSITIVE)
}

fn times(a: DVec2, b: DVec2) -> DVec2 {
    dvec2(a.x * b.x - a.y * b.y, a.y * b.x + a.x * b.y)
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

/// How far a full turn and nod go in the graph, in radians, and how far the
/// drawing may go each way from its own pose.
#[derive(Debug, Clone, Copy)]
struct Travel {
    turn: f64,
    up: f64,
    down: f64,
    level: f64,
}

impl Travel {
    fn of(cameras: &[Camera], level: f64) -> Option<Self> {
        let average = |shares: Vec<f64>| {
            let count = shares.len();
            (count > 0).then(|| shares.iter().sum::<f64>() / count as f64)
        };
        let far = |least: f64, of: &dyn Fn(&Camera) -> f64| {
            average(
                cameras
                    .iter()
                    .map(of)
                    .filter(|&v| v > least.to_radians())
                    .collect(),
            )
        };
        let nod = NOD.to_radians();
        Some(Self {
            turn: far(TURNED, &|c| c.yaw.abs())?,
            up: far(NODDED, &|c| c.pitch - level).unwrap_or(nod),
            down: far(NODDED, &|c| level - c.pitch).unwrap_or(nod),
            level,
        })
    }

    /// `pose` in shares of the full turn and nod from the level view.
    fn share(&self, camera: &Camera) -> Pose {
        let nod = camera.pitch - self.level;
        Pose {
            yaw: camera.yaw / self.turn,
            pitch: nod / if nod >= 0.0 { self.up } else { self.down },
        }
    }

    /// How far a head held at `home` goes toward `node`, in shares of the
    /// full turn and nod, and the pose that takes it to.
    fn toward(&self, home: &Home, node: Pose) -> (Pose, [f64; 2]) {
        let go = |sign: f64, from: f64, full: f64, past: f64| {
            let room = full + past.to_radians() - sign * from;
            let most = 1.0 + BACK * (-sign * from).max(0.0) / full;
            sign * (room / full).clamp(LEAST, most)
        };
        let full = if node.pitch >= 0.0 {
            self.up
        } else {
            self.down
        };
        let pose = Pose {
            yaw: go(node.yaw, home.yaw, self.turn, PAST_TURN),
            pitch: go(node.pitch, home.pitch - self.level, full, PAST_NOD),
        };
        let at = [
            pose.yaw.mul_add(self.turn, home.yaw),
            pose.pitch.mul_add(full, home.pitch),
        ];
        (pose, at)
    }
}

/// A cell, the camera that shows it, and how deep inside the head's outline
/// each of its pixels lies.
struct Head {
    cell: usize,
    camera: Camera,
    depth: Arc<Grid<f64>>,
}

/// The views the graph draws, and what they tell of the head between them.
struct Chart {
    atlas: Atlas,
    heads: Vec<Head>,
    /// Carries the graph's camera onto the canvas, about `from` and `to`.
    carry: DVec2,
    from: DVec2,
    to: DVec2,
}

impl Chart {
    /// The head at `yaw` and `pitch`, blended from the heads drawn nearest
    /// it. A head drawn turned the other way counts as its mirror image.
    fn silhouette(&self, [yaw, pitch]: [f64; 2]) -> Option<Silhouette> {
        let place = self.atlas.axis(yaw, pitch);
        let mut heads = Vec::new();
        for Head {
            cell,
            camera,
            depth,
        } in &self.heads
        {
            for mirror in [None, Some(self.atlas.mirror())] {
                let side = if mirror.is_some() { -1.0 } else { 1.0 };
                let away = (side * camera.yaw - yaw).hypot(camera.pitch - pitch);
                let drawn = self.atlas.axis(camera.yaw, camera.pitch);
                let here = mirror.map_or(place, |axis| dvec2(2.0 * axis - place.x, place.y));
                heads.push(Drawn {
                    cell: *cell,
                    depth: Arc::clone(depth),
                    share: (-(away / BLEND.to_radians()).powi(2)).exp(),
                    shift: drawn - here,
                    mirror,
                });
            }
        }
        heads.sort_by(|a, b| b.share.total_cmp(&a.share));
        let most = heads.first()?.share;
        heads.retain(|head| head.share > 0.15 * most);
        let total: f64 = heads.iter().map(|head| head.share).sum();
        for head in &mut heads {
            head.share /= total.max(f64::MIN_POSITIVE);
        }
        let turn =
            dvec2(self.carry.x, -self.carry.y) / self.carry.length_squared().max(f64::MIN_POSITIVE);
        Some(Silhouette {
            heads,
            turn,
            shift: self.from - times(turn, self.to),
        })
    }
}

/// Reads `graph`, drawn from `frame` by [`PROMPT`]. `locate` finds the
/// face inside a region of a picture.
pub fn read(
    graph: &Rgb8,
    frame: &Frame,
    locate: impl Fn(&Rgb8, &Rect, Framing) -> Landmarks + Sync,
) -> Reading {
    let (w, h) = (graph.w() as f64 / 3.0, graph.h() as f64 / 3.0);
    let cell = |at: usize| {
        let (x, y) = ((at % 3) as f64 * w, (at / 3) as f64 * h);
        Rect::new(x, y, x + w, y + h)
    };
    let (mut rest, found) = par::join(
        || {
            locate(
                &frame.picture,
                &whole(&frame.picture),
                Framing::HeadAndShoulders,
            )
        },
        || {
            let cells: [Rect; 9] = std::array::from_fn(cell);
            par::map(&cells, |region| locate(graph, region, Framing::Head))
        },
    );
    let mut doubts = Vec::new();
    if mean_score(&rest) < FACE {
        doubts.push("no face is found in the drawing".to_owned());
    }
    for point in &mut rest {
        point.at = frame.origin + point.at / frame.scale;
    }
    let middle = &found[4];
    if mean_score(middle) < FACE {
        doubts.push("no face is found in the middle view".to_owned());
    }
    let shown: Vec<usize> = (0..9)
        .filter(|&at| at == 4 || mean_score(&found[at]) >= VIEW)
        .collect();
    if shown.len() <= VIEWS {
        doubts.push(format!(
            "only {} of the eight turned views show a face",
            shown.len() - 1
        ));
    }
    let origin = |at: usize| dvec2(cell(at).x0, cell(at).y0);
    let casts = std::array::from_fn(|at| {
        // One camera films every cell, so a view lies where its cell does.
        let offset = origin(at) - origin(4);
        shown
            .contains(&at)
            .then(|| shadow::measure(graph, &cell(at), middle, &found[at], offset))?
    });
    let mut reading = Reading {
        rest: rest.map(|point| point.at),
        home: None,
        views: Vec::new(),
        bald: None,
        drawn: Vec::new(),
        casts,
        doubts,
    };
    if !reading.doubts.is_empty() {
        return reading;
    }
    let placed: Vec<Landmarks> = shown
        .iter()
        .map(|&at| {
            found[at].map(|mut mark| {
                mark.at -= origin(at);
                mark
            })
        })
        .collect();
    let level = shown.iter().filter(|&&at| at < 4).count();
    let pictures: Vec<Shown<'_>> = shown
        .iter()
        .zip(&placed)
        .map(|(&at, marks)| {
            let Pose { yaw, pitch } = Pose::of_cell(at / 3, at % 3);
            let asked = Some(dvec2(0.5 * yaw, 0.35 * pitch));
            Shown { marks, asked }
        })
        .chain([Shown {
            marks: &rest,
            asked: None,
        }])
        .collect();
    let (solid, cameras) = solid::fit(&pictures, level);
    let (own, cameras) = (cameras[shown.len()], &cameras[..shown.len()]);
    let Some(travel) = Travel::of(cameras, cameras[level].pitch) else {
        reading
            .doubts
            .push("no view turns the head to either side".to_owned());
        return reading;
    };
    let home = Home {
        yaw: own.yaw,
        pitch: own.pitch,
        axis: own.axis,
    };
    let views: Vec<_> = cameras
        .iter()
        .zip(&placed)
        .map(|(camera, marks)| (*camera, solid.seen(camera, marks, POINT)))
        .collect();
    let atlas = Atlas::new(&solid, &views, &cameras[level]);
    let here = atlas.marks(home.yaw, home.pitch);
    let chart = Chart {
        heads: par::map(&(0..shown.len()).collect::<Vec<_>>(), |&k| {
            let marks = &found[shown[k]];
            let eyes = mean(&marks[11..23].iter().map(|p| p.at).collect::<Vec<_>>());
            Some(Head {
                cell: shown[k],
                camera: cameras[k],
                depth: Arc::new(depths(&head(graph, &cell(shown[k]), eyes)?)),
            })
        })
        .into_iter()
        .flatten()
        .collect(),
        carry: carried(&here, &reading.rest),
        from: features(&here),
        to: features(&reading.rest),
        atlas,
    };
    reading.home = Some(home);
    reading.bald = chart.silhouette([home.yaw, home.pitch]);
    reading.drawn = shown
        .iter()
        .zip(cameras)
        .filter(|&(&at, _)| at != 4)
        .map(|(&at, camera)| ViewPose {
            cell: Pose::of_cell(at / 3, at % 3),
            pose: travel.share(camera),
        })
        .collect();
    let trusts: [Option<f64>; POINTS] = std::array::from_fn(|point| {
        let score = placed.iter().map(|marks| marks[point].score.min(1.0));
        let score = score.sum::<f64>() / placed.len() as f64;
        (score.min(rest[point].score) >= POINT).then(|| (score * rest[point].score.min(1.0)).sqrt())
    });
    for at in (0..9).filter(|&at| at != 4) {
        let node = Pose::of_cell(at / 3, at % 3);
        let (pose, there) = travel.toward(&home, node);
        let marks = chart.atlas.marks(there[0], there[1]);
        reading.views.push(View {
            node,
            pose,
            points: std::array::from_fn(|point| {
                let moved = times(chart.carry, marks[point] - here[point]);
                Some((reading.rest[point] + moved, trusts[point]?))
            }),
            silhouette: chart.silhouette(there),
        });
    }
    reading
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_landmarks::Landmark;
    use crate::rig::frame::{self, tests::portrait};

    use super::solid::tests::{drawing, drawn, view};

    const CELL: usize = 240;

    fn graph() -> Rgb8 {
        Rgb8::new(3 * CELL, 3 * CELL, [255; 3])
    }

    /// The reading of a graph whose columns turn the head `turned` degrees,
    /// for a drawing that holds it at `rest`.
    fn reading(turned: [f64; 3], rest: (f64, f64)) -> Reading {
        let sent = Frame {
            picture: Rgb8::new(200, 200, [255; 3]),
            origin: dvec2(100.0, 50.0),
            scale: 0.5,
        };
        let marks = |points: [DVec2; POINTS]| points.map(|at| Landmark { at, score: 1.0 });
        read(&graph(), &sent, |picture, region, framing| {
            if picture.w() == 200 {
                assert_eq!(framing, Framing::HeadAndShoulders);
                return marks(drawn(&drawing(rest)).map(|p| (p - sent.origin) * sent.scale));
            }
            assert_eq!(framing, Framing::Head);
            let (row, column) = ((region.cy() as usize) / CELL, (region.cx() as usize) / CELL);
            let corner = dvec2((column * CELL) as f64, (row * CELL) as f64);
            let pitch = [14.0, 1.0, -11.0][row];
            marks(drawn(&view(turned[column], pitch)).map(|p| p + corner))
        })
    }

    /// Where the drawing's own camera would show the head at a view's pose.
    fn wanted(turned: [f64; 3], rest: (f64, f64), view: &View) -> [DVec2; POINTS] {
        let turn = (turned[2].abs() + turned[0].abs()) / 2.0;
        let nod = if view.pose.pitch > 0.0 { 13.0 } else { 12.0 };
        let at = (
            view.pose.yaw.mul_add(turn, rest.0),
            view.pose.pitch.mul_add(nod, rest.1),
        );
        let (still, moved) = (drawing(rest), solid::tests::view(at.0, at.1));
        let home = solid::tests::view(rest.0, rest.1);
        // The graph's camera also shows the head drift as it turns.
        let drift = DVec2::from_angle(-0.12).rotate(moved.axis - home.axis) * 3.7;
        drawn(&still.posed(&moved, still.axis + drift))
    }

    #[test]
    fn views_are_carried_to_the_canvas_around_the_drawings_own_pose() {
        for rest in [(0.0, 1.0), (-21.0, 4.0), (24.0, -5.0)] {
            let turned = [-29.0, 0.0, 31.0];
            let read = reading(turned, rest);
            assert_eq!((read.doubts.as_slice(), read.views.len()), (&[][..], 8));
            for (point, at) in read.rest.iter().zip(drawn(&drawing(rest))) {
                assert!(point.distance(at) < 1e-9);
            }
            let home = read.home.unwrap();
            assert!((home.yaw.to_degrees() - rest.0).abs() < 1.5, "{home:?}");
            for view in &read.views {
                for (seen, wanted) in view.points.iter().zip(wanted(turned, rest, view)) {
                    let at = seen.unwrap().0;
                    assert!(
                        at.distance(wanted) < 12.0,
                        "{rest:?} {:?} {at} {wanted}",
                        view.node
                    );
                }
            }
        }
    }

    #[test]
    fn a_head_drawn_turned_goes_less_far_on_that_way_and_farther_back() {
        let read = reading([-29.0, 0.0, 31.0], (-21.0, 1.0));
        let yaw = |node: f64| {
            let views = read.views.iter().filter(|view| view.node.yaw == node);
            views.map(|view| view.pose.yaw).next().unwrap()
        };
        assert!((-0.7..-0.4).contains(&yaw(-1.0)), "{}", yaw(-1.0));
        assert!((1.2..1.3).contains(&yaw(1.0)), "{}", yaw(1.0));
    }

    #[test]
    fn a_graph_with_no_head_turned_one_way_is_read_from_its_mirror() {
        let turned = [27.0, 1.0, 30.0];
        let read = reading(turned, (24.0, -5.0));
        assert!(read.doubts.is_empty(), "{:?}", read.doubts);
        let left = read.views.iter().filter(|view| view.node.yaw < 0.0);
        for view in left {
            for (seen, wanted) in view.points.iter().zip(wanted(turned, (24.0, -5.0), view)) {
                assert!(seen.unwrap().0.distance(wanted) < 14.0, "{:?}", view.node);
            }
        }
        let named: Vec<_> = read.drawn.iter().filter(|view| view.misdrawn()).collect();
        assert_eq!(named.len(), 3, "{named:?}");
    }

    #[test]
    fn a_graph_that_never_turns_the_head_is_refused() {
        let read = reading([-2.0, 0.0, 3.0], (0.0, 0.0));
        assert_eq!(read.doubts, ["no view turns the head to either side"]);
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
