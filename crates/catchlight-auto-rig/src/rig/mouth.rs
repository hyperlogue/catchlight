use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::expr::{self, Curve, Hole, Lip, mouth_expression_strength};
use super::expression_art::{self, LIP_SHADOW, RIM_LOWER, RIM_UNDER_TONGUE, rim_reach};
use super::expression_guides::{
    Bounds, MouthGuide, MouthName, MouthShape, SEAM_FADE, THINNED, transfer_y,
};
use super::frame::Roll;
use super::layers::{Layer, Rect};
use super::meshing::curve_indices;
use super::mouth_art::{CONTACT, DENSITY, TONGUE_FRONT, TONGUE_OUT, guides_within_reach};
use super::mouth_ribbon::{Ribbon, lip_at, turn};
use super::parts::{COVER, PartMesh, band_mesh, columns_within};
use super::tree::{Axis, Deform, Fade, Group, Node, Param, Part};
use crate::ops::math::{linspace, smoothstep};

pub const OPEN: Param = Param::new("mouth_open", 0.0, 1.0, 0.0);
pub const FORM: Param = Param::new("mouth_smile", -1.0, 1.0, 0.0);
const WIDTH: Param = Param::new("mouth_width", -1.0, 1.0, 0.0);
const SPEECH_WEIGHT: Param = Param::new("speech_weight", 0.0, 1.0, 0.0);
const PRESS: Param = Param::new("mouth_press", -1.0, 1.0, 0.0);
const TEETH: Param = Param::new("teeth_upper_raise", -1.0, 1.0, 0.0);
const FUNNEL: Param = Param::new("mouth_funnel", 0.0, 2.0, 0.0);
const LOWER: Param = Param::new("lip_lower_drop", -1.0, 1.0, 0.0);
const TONGUE: Param = Param::new("tongue_out", -1.0, 1.0, 0.0);
/// Up to here the tongue rises in the mouth, and from here on it comes out over
/// the lower lip.
pub const TONGUE_UP: f64 = 0.2;

const FORM_KEYS: [f64; 9] = [-1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0];
const OPEN_KEYS: [f64; 7] = [0.0, 0.08, 0.2, 0.3, 0.5, 0.75, 1.0];
const LOWER_KEYS: [f64; 5] = [-1.0, 0.0, 0.25, 0.5, 1.0];
const FUNNEL_KEYS: [f64; 3] = [0.0, 1.0, 2.0];
const ENDS: [f64; 3] = [-1.0, 0.0, 1.0];
const PRESS_REACH: f64 = 0.11;
const LOWER_SLOPE: f64 = 0.6;
const LOWER_REACH: f64 = 0.3;
pub const LIP_LIFT: f64 = 0.88;
pub const RIM_ROOM: f64 = 0.4;
const RIM_FADE: f64 = 0.1;
const TIP: f64 = 1.0 / 256.0;
const TIPS: [f64; 5] = [0.04, 0.08, 0.16, 0.32, 0.64];
const OVER: f64 = 1.5 / DENSITY;

fn with_opening(param: &Param, keys: &[f64]) -> [Axis; 2] {
    [Axis::new(param, keys), Axis::new(&OPEN, OPEN_KEYS)]
}

fn speech() -> [Axis; 2] {
    with_opening(&FORM, &FORM_KEYS)
}

fn wide() -> [Axis; 2] {
    with_opening(&WIDTH, &ENDS)
}

fn appear<'a>(by: f64) -> Fade<'a> {
    let axis = Axis::new(&OPEN, [0.0, by, 1.0]);
    Fade::new([axis], move |v| (v[0] / by).min(1.0))
}

fn across(x: f64, hole: &Hole) -> f64 {
    (2.0 * x - hole.x0 - hole.x1) / hole.span()
}

#[must_use]
pub fn pose(p: DVec2, hole: &Hole, form: f64, opening: f64) -> DVec2 {
    let form = form * mouth_expression_strength(opening);
    let (top, bottom, seam) = hole.edges(p.x);
    let nx = across(p.x, hole).abs();
    let closed = expr::mouth_closed(p, hole);
    let x = p.x * opening + p.x.clamp(hole.x0, hole.x1) * (1.0 - opening);
    let taper = 1.0 - (1.0 - opening) * smoothstep((nx - 0.92) / 0.1);
    let y = seam + (closed.y + (p.y - closed.y) * opening - seam) * taper;
    let [a, b] = hole.seam.map(|end| end.y);
    let line = a + (b - a) * ((p.x - hole.x0) / hole.span()).clamp(0.0, 1.0);
    let (up, down) = ((line - top) * opening, (bottom - line) * opening);
    let (smile, frown) = (form.max(0.0), (-form).max(0.0));
    let edge = nx.min(1.0);
    let corner = smoothstep((edge - 0.2) / 0.8) * (1.0 - (1.0 - edge).powf(0.3));
    let pinch = 1.0 - form.abs() * corner;
    let shift_top = up * (1.0 - (1.0 - 0.55 * smile - 0.1 * frown) * pinch);
    let shift_bottom = -down * (1.0 - (1.0 + 0.25 * smile - 0.55 * frown) * pinch);
    let (flatten, widen) = if form > 0.0 { (0.4, 0.06) } else { (0.6, 0.03) };
    let bend = -form * hole.height() * 0.25 * (1.0 - flatten * opening);
    let v = ((p.y - top) / (bottom - top).max(1e-5)).clamp(0.0, 1.0);
    dvec2(
        hole.centre() + (x - hole.centre()) * (1.0 + widen * form),
        y + bend * (edge.powf(1.7) - 0.2) + shift_top * (1.0 - v) + shift_bottom * v,
    )
}

fn contact(p: DVec2, hole: &Hole, form: f64, opening: f64) -> DVec2 {
    let x = p.x.clamp(hole.x0, hole.x1);
    let (top, _, seam) = hole.edges(x);
    let lift = (p.y - seam) * 0.75 * smoothstep(opening / 0.3);
    p + pose(dvec2(x, top), hole, form, opening) - dvec2(x, seam + lift)
}

#[must_use]
pub fn closed_lip(p: DVec2, hole: &Hole, opening: f64, lip: Lip) -> DVec2 {
    posed_lip(p, hole, 0.0, opening, lip)
}

fn posed_lip(p: DVec2, hole: &Hole, form: f64, opening: f64, lip: Lip) -> DVec2 {
    let x = p.x.clamp(hole.x0, hole.x1);
    let edge = dvec2(x, hole.edge(x, lip));
    p + pose(edge, hole, form, opening) - dvec2(x, hole.seam_y(x))
}

fn shape(p: DVec2, hole: &Hole, width: f64, press: f64) -> DVec2 {
    let x = p.x - hole.centre();
    let scale = 1.0 + width * if width < 0.0 { 0.48 } else { 0.5 };
    let tilt = (x / (hole.span() / 2.0)).clamp(-1.3, 1.3);
    let lift = press * hole.height() * PRESS_REACH * tilt;
    dvec2(hole.centre() + x * scale, p.y + lift)
}

#[must_use]
pub fn funnel_width(side: f64, value: f64, gate: f64) -> f64 {
    (1.0 + value.min(1.0) * gate * (0.08 - 0.42 * side))
        * (1.0 - 0.42 * (value - 1.0).max(0.0) * gate)
}

// An O stays as it is drawn, even a little wider. A sharp change of scale
// beyond it kinks the corners. Ease into compression over the width of the
// pucker.
pub(super) fn puckered_width(width: f64, round: f64, value: f64, gate: f64) -> f64 {
    let outside = (width - 1.15 * round).max(0.0).powi(2);
    let mix = outside / (outside + (0.7 * round).powi(2)).max(1e-12);
    width * (1.0 - mix * (1.0 - funnel_width(1.0, value, gate)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mouth {
    roll: Roll,
    pub hole: Hole,
    drawn: Option<MouthGuide>,
    guide: Option<MouthGuide>,
}

impl Mouth {
    #[must_use]
    pub fn new(roll: Roll, hole: Hole, drawn: Option<MouthGuide>) -> Self {
        Self {
            roll,
            guide: drawn
                .as_ref()
                .map(|drawn| guides_within_reach(drawn, &hole)),
            hole,
            drawn,
        }
    }

    /// The art it speaks by.
    #[must_use]
    pub const fn drawn(&self) -> Option<&MouthGuide> {
        self.drawn.as_ref()
    }

    fn deform<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a,
    ) -> Deform<'a> {
        Deform::aligned(self.roll, axes, field)
    }

    fn shift<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        shift: impl Fn(&[f64]) -> DVec2 + Send + Sync + 'a,
    ) -> Deform<'a> {
        self.deform(axes, move |points, v| {
            let shift = shift(v);
            points.iter().map(|&p| p + shift).collect()
        })
    }

    fn neutral_edges(&self, opening: f64) -> impl Fn(f64) -> (f64, f64, f64) + '_ {
        self.edges(opening, 0.0, 0.0)
    }

    fn edges(&self, opening: f64, form: f64, width: f64) -> impl Fn(f64) -> (f64, f64, f64) + '_ {
        let hole = &self.hole;
        let drawn = self.guide.as_ref().map(|guide| {
            let shape = guide.mouth_bounds(opening, width, form);
            let edges = [shape.upper, shape.lower].map(|edge| Curve::new(&edge));
            (guide.level(hole, opening), shape.width, edges)
        });
        move |x| {
            let Some((level, scale, edges)) = &drawn else {
                let (top, bottom, _) = hole.edges(x);
                let [top, bottom] = [top, bottom].map(|y| pose(dvec2(x, y), hole, form, opening).y);
                return (top, bottom, across(x, hole));
            };
            let span = hole.span();
            let u = 0.5 + (x - hole.centre()) / (span * scale);
            let level = level(hole.x0 + u * span);
            let [top, bottom] = edges.each_ref().map(|edge| level + span * edge.at(u));
            (top, bottom, 2.0 * u - 1.0)
        }
    }

    fn funnel_limit(&self) -> f64 {
        let round = self.guide.as_ref().map(|guide| &guide[MouthName::Round]);
        let gap = round.map(MouthShape::gap);
        self.hole.span() * gap.filter(|&gap| gap != 0.0).unwrap_or(0.5)
    }

    fn funnel_open_keys(&self) -> Vec<f64> {
        let heights = [0.0, 0.5, 1.0].map(|opening| {
            let (upper, lower, _) = self.neutral_edges(opening)(self.hole.centre());
            lower - upper
        });
        let target = self.funnel_limit() / 1.45;
        let mut keys = OPEN_KEYS.to_vec();
        for (start, pair) in [0.0, 0.5].into_iter().zip(heights.windows(2)) {
            if (target - pair[0]) * (target - pair[1]) < 0.0 {
                keys.push(start + 0.5 * (target - pair[0]) / (pair[1] - pair[0]));
            }
        }
        keys.sort_by(f64::total_cmp);
        keys.dedup();
        keys
    }

    fn funnel_axes(&self) -> [Axis; 2] {
        let keys = self.funnel_open_keys();
        [Axis::new(&FUNNEL, FUNNEL_KEYS), Axis::new(&OPEN, keys)]
    }

    fn funnel(&self, points: &[DVec2], value: f64, opening: f64) -> Vec<DVec2> {
        if value == 0.0 || opening == 0.0 {
            return points.to_vec();
        }
        let centre = self.hole.centre();
        let edges = self.neutral_edges(opening);
        let gate = smoothstep(opening / 0.18);
        let strength = value.min(1.0);
        if let Some(guide) = &self.guide {
            let round = guide[MouthName::Round].width;
            // The lips pucker; the paint beyond them, such as a drawn shadow
            // under the lower lip, eases back to rest instead of being drawn
            // into a point.
            let (upper, lower, _) = edges(centre);
            let lips = ((lower - upper) / 2.0).max(self.hole.span() * 0.08);
            let pucker = |p: &DVec2| {
                let (upper, lower, u) = edges(p.x);
                let side = smoothstep(u.abs());
                let off = p.y - f64::midpoint(upper, lower);
                let near = 1.0 - smoothstep((off.abs() / lips - 1.0) / 2.0);
                let width = 2.0 * (p.x - centre).abs() / self.hole.span();
                let target = puckered_width(width, round, value, gate);
                let shift = (target - width) * self.hole.span() * 0.5 * (p.x - centre).signum();
                dvec2(
                    p.x + shift * near,
                    p.y - strength * gate * 0.12 * side * off * near,
                )
            };
            return points.iter().map(pucker).collect();
        }
        let narrow = 1.0 - 0.42 * (value - 1.0).max(0.0) * gate;
        let (upper, lower, _) = edges(centre);
        let radius = ((lower - upper) * 1.45).min(self.funnel_limit()) / 2.0;
        let [left, right] = [self.hole.x0, self.hole.x1].map(|x| edges(x).0);
        let pucker = |p: &DVec2| {
            let (upper, lower, u) = edges(p.x);
            let line = left + (right - left) * f64::midpoint(u, 1.0).clamp(0.0, 1.0);
            let arch = radius * (1.0 - u * u).max(0.0).sqrt();
            let target = transfer_y(p.y, (upper, lower), (line - arch, line + arch));
            let weight = strength * smoothstep((1.2 - u.abs()) / 0.2);
            dvec2(
                centre + (p.x - centre) * (1.0 - 0.18 * weight) * narrow,
                p.y + weight * (target - p.y),
            )
        };
        points.iter().map(pucker).collect()
    }

    fn lower_lip(&self, points: &[DVec2], value: f64, opening: f64) -> Vec<DVec2> {
        let edges = self.neutral_edges(opening);
        let gate = smoothstep(opening / 0.18);
        let (pivot, _, _) = edges(self.hole.centre());
        let drop = LOWER_REACH * (1.0 - (1.0 - value).powf(LOWER_SLOPE / LOWER_REACH));
        let lowered = |p: &DVec2| {
            let shift = if value < 0.0 {
                LIP_LIFT * value * (p.y - pivot)
            } else {
                let (upper, lower, _) = edges(p.x);
                let weight = smoothstep((p.y - upper) / (lower - upper).max(1e-6));
                drop * self.hole.height() * weight
            };
            dvec2(p.x, p.y + shift * gate)
        };
        points.iter().map(lowered).collect()
    }

    fn interior_bounds(&self, opening: f64, form: f64, width: f64) -> [DVec2; 2] {
        let hole = &self.hole;
        let centre = hole.centre();
        let Some(guide) = &self.guide else {
            let (top, bottom, _) = hole.edges(centre);
            return [top, bottom].map(|y| pose(dvec2(centre, y), hole, form, opening));
        };
        let span = hole.span();
        let shape = guide.mouth_bounds(opening, width, form);
        let level = guide.level(hole, opening)(centre);
        [shape.upper, shape.lower].map(|edge| dvec2(centre, level + span * edge[16]))
    }

    /// How far the wide open mouth is open in the middle.
    fn open_gap(&self) -> f64 {
        let [top, bottom] = self.interior_bounds(1.0, 0.0, 0.0);
        (bottom.y - top.y).max(1e-6)
    }

    /// The tongue lies in the lower part of the mouth and takes as much of it
    /// however wide and far that is open, as artists draw it. Its middle rises
    /// for the sounds that are made with its tip.
    fn rig_tongue<'a>(&'a self, part: &mut Part<'a>) {
        /// How far up the mouth it rises, in gaps.
        const RISEN: f64 = 0.7;
        let hole = &self.hole;
        let (centre, gap) = (hole.centre(), self.open_gap());
        if self.guide.is_none() {
            let bounds = part.bounds(&self.roll);
            let xs = linspace(bounds.x0, bounds.x1, 65);
            let edges = |x| {
                let (top, bottom, _) = hole.edges(x);
                (top, bottom)
            };
            part.mesh = band_mesh(part.layer, &self.roll, &bounds, &xs, edges, [2, 8, 2]);
        }
        let root = self.interior_bounds(1.0, 0.0, 0.0)[1].y;
        let lies = move |p: &DVec2, opening: f64, form: f64, width: f64| {
            let [top, bottom] = self.interior_bounds(opening, form, width);
            let wide = |opening, form, width| {
                let guide = self.guide.as_ref();
                guide.map_or(1.0, |guide| guide.mouth_bounds(opening, width, form).width)
            };
            let across = wide(opening, form, width) / wide(1.0, 0.0, 0.0);
            // What lies below the lip's middle is there for its corners.
            let tall = if p.y > root {
                1.0
            } else {
                (bottom.y - top.y).max(0.0) / gap
            };
            dvec2(
                centre + (p.x - centre) * across,
                bottom.y + (p.y - root) * tall,
            )
        };
        part.fades.push(appear(0.06));
        part.deforms.push(self.deform(speech(), move |points, v| {
            points.iter().map(|p| lies(p, v[1], v[0], 0.0)).collect()
        }));
        if self.guide.is_some() {
            part.deforms.push(self.deform(wide(), move |points, v| {
                let moved = |p: &DVec2| *p + lies(p, v[1], 0.0, v[0]) - lies(p, v[1], 0.0, 0.0);
                points.iter().map(moved).collect()
            }));
        }
        let at = move |opening| self.interior_bounds(opening, 0.0, 0.0)[1];
        part.deforms.push(self.shift(self.funnel_axes(), move |v| {
            self.funnel(&[at(v[1])], v[0], v[1])[0] - at(v[1])
        }));
        let lower = with_opening(&LOWER, &LOWER_KEYS);
        part.deforms.push(self.deform(lower, move |points, v| {
            let [top, bottom] = self.interior_bounds(v[1], 0.0, 0.0);
            let moved = self.lower_lip(&[bottom], v[0], v[1])[0].y;
            let tall = (moved - top.y) / (bottom.y - top.y).max(1e-6);
            let shift = |p: &DVec2| {
                let above = lies(p, v[1], 0.0, 0.0).y - bottom.y;
                moved - bottom.y + above * (tall - 1.0)
            };
            points.iter().map(|p| *p + DVec2::Y * shift(p)).collect()
        }));
        let paint = part.layer.solid_points(COVER).into_iter();
        let paint: Vec<DVec2> = paint.map(|p| self.roll.to_aligned(p)).collect();
        if part.layer.opacity <= 0.0 || paint.is_empty() {
            return;
        }
        let paint = Rect::of(&paint);
        let (own, half) = ((root - paint.y0).max(1e-6), 0.45 * paint.w());
        let rise = (RISEN * gap - own).max(0.0);
        let axes = [
            Axis::new(&OPEN, [0.0, 0.5, 1.0]),
            Axis::new(&TONGUE, [-1.0, 0.0, TONGUE_UP, 1.0]),
        ];
        part.deforms.push(self.deform(axes, move |points, v| {
            let [top, bottom] = self.interior_bounds(v[0], 0.0, 0.0);
            let tall = (bottom.y - top.y).max(0.0) / gap;
            let up = rise * tall * (v[1] / TONGUE_UP).clamp(0.0, 1.0);
            let down = 0.8 * gap * v[0] * (-v[1]).max(0.0);
            let moved = points.iter().map(|p| {
                let high = ((root - p.y) / own).clamp(0.0, 1.0);
                let middle = (1.0 - ((p.x - centre) / half).powi(2)).max(0.0);
                *p + DVec2::Y * (down - up * high * middle)
            });
            moved.collect()
        }));
    }

    /// Goes where the lower lip takes the middle of its edge.
    fn with_lower_lip(&self) -> Deform<'_> {
        let at = move |opening| self.interior_bounds(opening, 0.0, 0.0)[1];
        self.shift(with_opening(&LOWER, &LOWER_KEYS), move |v| {
            self.lower_lip(&[at(v[1])], v[0], v[1])[0] - at(v[1])
        })
    }

    /// Teeth keep their size: they come out from behind their lip and go back.
    fn rig_teeth<'a>(&'a self, part: &mut Part<'a>) {
        let lower = part.layer.name == expression_art::TEETH[1];
        let gap = self.open_gap();
        let mut alpha = part.layer.alpha.data().iter();
        let painted = part.layer.opacity > 0.0 && alpha.any(|&alpha| alpha > COVER as f32);
        part.fades.push(appear(0.06));
        let row = self.row(lower);
        if let Some((guide, drawn)) = self.guide.as_ref().zip(row) {
            let bounds = part.bounds(&self.roll);
            let half = 0.5 * self.hole.span() * drawn.width;
            let across = linspace(-1.0, 1.0, 17).into_iter();
            let xs: Vec<f64> = across.map(|u| self.hole.centre() + half * u).collect();
            let xs = columns_within(&bounds, &xs);
            part.mesh = band_mesh(
                part.layer,
                &self.roll,
                &bounds,
                &xs,
                |_| (bounds.y1, bounds.y1),
                [1, 0, 0],
            );
            let lies = move |p: &DVec2, opening: f64, form: f64, width: f64| {
                let level = guide.level(&self.hole, opening)(self.hole.centre());
                let row = Row::of(
                    &guide.mouth_bounds(opening, width, form),
                    lower,
                    level,
                    self.hole.span(),
                );
                row.place(*p, &drawn, &self.hole)
            };
            part.deforms.push(self.deform(speech(), move |points, v| {
                points.iter().map(|p| lies(p, v[1], v[0], 0.0)).collect()
            }));
            part.deforms.push(self.deform(wide(), move |points, v| {
                let moved = |p: &DVec2| *p + lies(p, v[1], 0.0, v[0]) - lies(p, v[1], 0.0, 0.0);
                points.iter().map(moved).collect()
            }));
        } else {
            let upper = move |opening, form| self.interior_bounds(opening, form, 0.0)[0];
            part.deforms
                .push(self.shift(speech(), move |v| upper(v[1], v[0]) - upper(1.0, 0.0)));
        }
        // A pucker covers them, but the upper ones that a picture has of a round
        // mouth stay as they are drawn.
        if lower || row.is_none() {
            let away = 0.28 * if lower { gap } else { -gap };
            part.deforms.push(self.shift(self.funnel_axes(), move |v| {
                DVec2::Y * away * smoothstep(v[0] / 2.0) * smoothstep(v[1] / 0.18)
            }));
        }
        if lower {
            part.deforms.push(self.with_lower_lip());
        } else if painted {
            let travel = teeth_travel(gap, self.hole.span());
            let lift = move |v: &[f64]| dvec2(0.0, -v[0] * travel);
            part.deforms
                .push(self.shift([Axis::new(&TEETH, ENDS)], lift));
        }
    }

    /// How the paint of a row of teeth lies.
    fn row(&self, lower: bool) -> Option<Row> {
        let guide = self.guide.as_ref()?;
        let shape = guide.art.teeth[usize::from(lower)].as_ref()?.shape;
        let level = self.hole.chord_y(self.hole.centre());
        Some(Row::of(
            &Bounds::of(&guide[shape]),
            lower,
            level,
            self.hole.span(),
        ))
    }

    /// What comes out of the mouth lies over the drawn tongue as far as the edge
    /// of the lower lip, and hangs from there.
    fn tongue_tip<'a>(&'a self, part: &mut Part<'a>) {
        let (centre, gap) = (self.hole.centre(), self.open_gap());
        let edge = self.interior_bounds(1.0, 0.0, 0.0)[1].y;
        let bounds = part.bounds(&self.roll);
        let xs = linspace(bounds.x0, bounds.x1, 17);
        let halves = |_| (edge, edge);
        part.mesh = band_mesh(part.layer, &self.roll, &bounds, &xs, halves, [1, 0, 1]);
        let guide = self.guide.as_ref();
        let line = guide.map_or(0.0, |MouthGuide { art, .. }| {
            art.line_width * self.hole.span() / art.reference_width
        });
        let across = move |opening, form, width| {
            guide.map_or(1.0, |guide| guide.mouth_bounds(opening, width, form).width)
        };
        let lies = move |points: &[DVec2], opening: f64, form: f64, width: f64, tongue: f64| {
            let edges = self.edges(opening, form, width);
            let gate = (opening / 0.2).min(1.0);
            let narrow = gate * across(opening, form, width) / across(1.0, 0.0, 0.0);
            let out = ((tongue - TONGUE_UP) / (1.0 - TONGUE_UP)).max(0.0);
            let placed = points.iter().map(|p| {
                let x = centre + (p.x - centre) * narrow;
                let (upper, lower, _) = edges(x);
                let below = p.y - edge;
                // It covers the line along the lip too.
                let inside = (lower - upper) / gap + line / (TONGUE_OUT[0] * gap);
                dvec2(
                    x,
                    lower + below * if below < 0.0 { inside } else { out * gate },
                )
            });
            placed.collect::<Vec<_>>()
        };
        let axes = [
            Axis::new(&OPEN, OPEN_KEYS),
            Axis::new(&TONGUE, [0.0, TONGUE_UP, 1.0]),
        ];
        part.deforms
            .push(self.deform(axes, move |points, v| lies(points, v[0], 0.0, 0.0, v[1])));
        let moved = move |points: &[DVec2], opening: f64, form: f64, width: f64| {
            let to = lies(points, opening, form, width, 1.0).into_iter();
            let from = lies(points, opening, 0.0, 0.0, 1.0);
            let by = to.zip(from).map(|(to, from)| to - from);
            points.iter().zip(by).map(|(&p, by)| p + by).collect()
        };
        part.deforms
            .push(self.deform(speech(), move |points, v| moved(points, v[1], v[0], 0.0)));
        if guide.is_some() {
            part.deforms
                .push(self.deform(wide(), move |points, v| moved(points, v[1], 0.0, v[0])));
        }
        let axes = [
            Axis::new(&OPEN, [0.0, 0.02, 1.0]),
            Axis::new(&TONGUE, [0.0, TONGUE_UP, 1.25 * TONGUE_UP, 1.0]),
        ];
        part.fades.push(Fade::new(axes, |v| {
            (v[0] / 0.02).min(1.0) * (4.0 * (v[1] / TONGUE_UP - 1.0)).clamp(0.0, 1.0)
        }));
    }

    fn columns(&self, edge_error: f64) -> Vec<f64> {
        let hole = &self.hole;
        let span = hole.span();
        let x = linspace(hole.x0, hole.x1, 129);
        let edges = [Lip::Upper, Lip::Lower];
        let flat = |xs: &[f64]| xs.iter().map(|&x| dvec2(x, 0.0)).collect();
        let along = |xs: &[f64], lip| -> Vec<DVec2> {
            xs.iter().map(|&x| dvec2(x, hole.edge(x, lip))).collect()
        };
        let mut curves: Vec<Vec<DVec2>> = vec![flat(&x)];
        let forms: &[f64] = if self.drawn.is_some() { &[0.0] } else { &ENDS };
        for edge in edges.map(|lip| along(&x, lip)) {
            for &form in forms {
                for opening in OPEN_KEYS {
                    curves.push(edge.iter().map(|&p| pose(p, hole, form, opening)).collect());
                }
            }
        }
        for shape in self.drawn.iter().flat_map(|drawn| &drawn.shapes) {
            for edge in [&shape.upper, &shape.lower] {
                let edge = Curve::new(edge);
                let y = |x: f64| span * edge.at((x - hole.x0) / span);
                curves.push(x.iter().map(|&x| dvec2(x, y(x))).collect());
            }
        }
        let [upper, lower] = edges.map(|lip| along(hole.xs(), lip));
        let outline = [flat(hole.xs()), upper, lower];
        let knots = [0.0, 0.04, 0.125, 0.5, 0.875, 0.96, 1.0];
        let mut columns: Vec<f64> = knots.iter().map(|u| hole.x0 + span * u).collect();
        columns.extend(curve_indices(&curves, 0.12).into_iter().map(|i| x[i]));
        let kept = curve_indices(&outline, edge_error).into_iter();
        columns.extend(kept.map(|i| hole.xs()[i]));
        columns
    }

    // Where along the mouth the paint of a drawn outline gets its vertices:
    // on the shared columns, and ever closer towards each corner, where an
    // open mouth's outline turns fastest.
    fn stations(&self, columns: &[f64]) -> Vec<f64> {
        let hole = &self.hole;
        let along = |x: &f64| (x - hole.x0) / hole.span();
        let tips = TIPS.map(|over| 0.5 - 0.5 * over.cos());
        let mut us: Vec<f64> = columns.iter().map(along).collect();
        us.extend(tips.iter().flat_map(|u| [*u, 1.0 - u]));
        us.retain(|u| (1e-9..=1.0 - 1e-9).contains(u));
        us.sort_by(f64::total_cmp);
        us.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        us
    }

    fn rim(
        &self,
        drawn: &MouthGuide,
        fitted: DVec2,
        columns: &[f64],
        under_tongue: bool,
    ) -> Ribbon {
        let hole = &self.hole;
        let shape = &drawn[MouthName::Open];
        let curves = [&shape.upper, &shape.lower].map(|edge| Curve::new(edge));
        let gap = |u: f64| curves[1].at(u) - curves[0].at(u);
        let size = hole.span() * fitted * dvec2(shape.width, 1.0);
        let [left, right] = hole.seam;
        let outline = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let line = left.y + u * (right.y - left.y);
            let depth = curves[usize::from(lip == Lip::Lower)].at(u);
            dvec2(hole.centre() + (u - 0.5) * size.x, line + size.y * depth)
        };
        // The outline's ink is shown as thin as the hole held it before the
        // mouth opened.
        let thin = |u: f64| {
            let u = u.clamp(TIP, 1.0 - TIP);
            let (top, bottom, _) = hole.edges(hole.x0 + u * hole.span());
            (bottom - top) / (hole.span() * gap(u)).max(1e-9)
        };
        let reach = rim_reach(&drawn.art);
        let [skirt, ink] = reach.map(|painted| painted * size.y / drawn.art.reference_width);
        // At a corner the ink lies beside the outline, where a round mouth has
        // room for it and a pointed one has not.
        let beside = (ink / size.x).min(0.5);
        let room = |u: f64| size.y * gap(u.clamp(beside, 1.0 - beside)) / 3.0;
        let out = |row: usize, turn: f64| {
            let u = lip_at(turn).1;
            let painted = [skirt, 0.0, -ink.min(room(u))][row];
            let shown = if row == 2 { thin(u) } else { 1.0 };
            [painted, shown * painted / fitted.y]
        };
        let [from, to] = drawn.art.open_corners;
        let lap = (reach[0] + 1.5) / (to.x - from.x);
        let cut = (1.0 - RIM_UNDER_TONGUE) / 2.0;
        let stations = self.stations(columns);
        let between = |from: f64, to: f64| {
            let inside = stations
                .iter()
                .copied()
                .filter(move |&u| from < u && u < to);
            inside.chain([from, to])
        };
        let under = |u: f64| turn(u, Lip::Lower);
        let mut turns: Vec<f64> = if under_tongue {
            between(cut - lap, 1.0 - cut + lap).map(under).collect()
        } else {
            let left = between(0.0, cut + lap).map(|u| under(u) - TAU);
            let right = between(1.0 - cut - lap, 1.0).map(under);
            let over = between(0.0, 1.0).map(|u| turn(u, Lip::Upper));
            over.chain(left).chain(right).collect()
        };
        turns.sort_by(f64::total_cmp);
        turns.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        Ribbon::new(&turns, 3, outline, out)
    }

    // The cavity reaches out under the rim, whose paint is its visible edge.
    fn cavity(&self, columns: &[f64]) -> Ribbon {
        let hole = &self.hole;
        let outline = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let x = hole.x0 + u * hole.span();
            dvec2(x, hole.edge(x, lip))
        };
        let stations = self.stations(columns);
        let upper = stations.iter().map(|&u| turn(u, Lip::Upper));
        let lower = stations.iter().rev().map(|&u| turn(u, Lip::Lower));
        let mut turns = vec![0.0];
        turns.extend(upper.chain([PI]).chain(lower));
        Ribbon::new(&turns, 2, outline, |row, _| [[OVER, 0.0][row]; 2]).filled()
    }

    fn rig_lip<'a>(&'a self, part: &mut Part<'a>, columns: &[f64]) {
        let (hole, layer) = (&self.hole, part.layer);
        let lip = match &*layer.tag {
            "mouth-upper" => Some(Lip::Upper),
            "mouth-lower" => Some(Lip::Lower),
            _ => None,
        }
        .filter(|_| self.guide.is_some());
        let meets = layer.tag == CONTACT;
        let field = move |p: DVec2, form: f64, opening: f64| match lip {
            Some(lip) => posed_lip(p, hole, form, opening, lip),
            None if meets => contact(p, hole, form, opening),
            None => pose(p, hole, form, opening),
        };
        let mut ribbon = None;
        if let Some(guide) = &self.guide {
            ribbon = self.ribbon(guide, layer, columns).map(Arc::new);
            let closed = move |p: DVec2, opening: f64| field(p, 0.0, opening);
            let [spoken, widened] = self.guided(guide, ribbon.clone(), lip, closed);
            part.deforms.extend(if layer.tag == "mouth-rim" {
                [widened, spoken]
            } else {
                [spoken, widened]
            });
        } else {
            part.deforms.push(self.deform(speech(), move |points, v| {
                points.iter().map(|&p| field(p, v[0], v[1])).collect()
            }));
        }
        part.mesh = match ribbon {
            Some(ribbon) => ribbon.mesh(layer, &self.roll),
            None => self.band(part, columns, lip),
        };
        part.fades.extend(self.fade(layer));
    }

    /// The mesh of a piece that lies along the lips.
    fn band(&self, part: &Part<'_>, columns: &[f64], lip: Option<Lip>) -> PartMesh {
        let bounds = part.bounds(&self.roll);
        let edges = |x| {
            let (top, bottom, seam) = self.hole.edges(x);
            if lip.is_some() {
                (seam, seam)
            } else {
                (top, bottom)
            }
        };
        let rows = match lip {
            Some(Lip::Lower) if self.guide.is_some() => [1, 0, 8],
            Some(_) => [1, 0, 1],
            None => [1, 1, 1],
        };
        let xs = columns_within(&bounds, columns);
        band_mesh(part.layer, &self.roll, &bounds, &xs, edges, rows)
    }

    /// The drawn paint that a rim or a cavity shows instead of its own.
    fn ribbon(&self, guide: &MouthGuide, layer: &Layer, columns: &[f64]) -> Option<Ribbon> {
        let drawn = self.drawn.as_ref()?;
        match &*layer.tag {
            "mouth-rim" => {
                let fitted = guide[MouthName::Open].against(&drawn[MouthName::Open]);
                Some(self.rim(drawn, fitted, columns, layer.name == RIM_LOWER))
            }
            "mouth-cavity" => Some(self.cavity(columns)),
            _ => None,
        }
    }

    /// How a piece takes on the drawn shapes as the mouth speaks and as it
    /// widens. `closed` says where its points go before that.
    fn guided<'a>(
        &'a self,
        guide: &'a MouthGuide,
        ribbon: Option<Arc<Ribbon>>,
        lip: Option<Lip>,
        closed: impl Fn(DVec2, f64) -> DVec2 + Copy + Send + Sync + 'a,
    ) -> [Deform<'a>; 2] {
        let hole = &self.hole;
        let drawn = move |points: &[DVec2], opening, width, form| {
            let posed = |points: &[DVec2]| {
                let closed: Vec<DVec2> = points.iter().map(|&p| closed(p, opening)).collect();
                guide.mouth_pose(&closed, hole, opening, width, form, lip)
            };
            match &ribbon {
                Some(ribbon) => ribbon.posed(points, hole, posed),
                None => posed(points),
            }
        };
        let still = drawn.clone();
        [
            self.deform(speech(), move |points, v| still(points, v[1], 0.0, v[0])),
            self.deform(wide(), move |points, v| {
                let wide = drawn(points, v[1], v[0], 0.0);
                let still = drawn(points, v[1], 0.0, 0.0);
                let pairs = wide.iter().zip(&still).zip(points);
                pairs.map(|((wide, still), p)| p + wide - still).collect()
            }),
        ]
    }

    /// How a piece comes or goes as the mouth opens.
    fn fade<'a>(&'a self, layer: &Layer) -> Option<Fade<'a>> {
        let guided = self.guide.is_some();
        let closed = layer.tag == "mouth-upper" || layer.name == LIP_SHADOW;
        match &*layer.tag {
            "mouth-cavity" => Some(appear(0.06)),
            "mouth-under-shadow" => {
                let axis = Axis::new(&OPEN, [0.0, 0.25, 1.0]);
                Some(Fade::new([axis], |v| 0.75 + 0.25 * (v[0] / 0.25).min(1.0)))
            }
            // Fade the closed seam and the shadow below its lip as the upper rim
            // comes in, keeping the lower lip with its gloss.
            _ if guided && closed => {
                let axis = Axis::new(&OPEN, [0.0, 0.03, 0.06, 0.09, SEAM_FADE, 1.0]);
                Some(Fade::new([axis], |v| 1.0 - smoothstep(v[0] / SEAM_FADE)))
            }
            // Paint gets denser as it is pressed together, or a thin gloss would be
            // lost.
            "mouth-lower" if self.hole.lip_gain > 1.0 => self.guide.as_ref().map(|guide| {
                let gain = self.hole.lip_gain;
                let opening = Axis::new(&OPEN, [0.0, 0.05, 0.1, 0.15, THINNED, 0.5, 1.0]);
                let width = Axis::new(&WIDTH, [-1.0, 0.0, 1.0]);
                let dense = |v: &[f64]| guide.lip_kept(v[0], v[1]).powf(-0.5);
                Fade::new([opening, width], move |v| (dense(v) / gain).min(1.0))
            }),
            "mouth-rim" => Some(appear(if guided { RIM_FADE } else { 0.25 })),
            _ => None,
        }
    }

    /// What moves the pieces of a mouth above a chin at `chin_y`.
    #[must_use]
    pub fn rig<'a>(&'a self, members: Vec<Part<'a>>, chin_y: f64) -> Vec<Node<'a>> {
        let texels = members.iter().map(|p| p.layer.texels_per_unit());
        let finest = texels.map(DVec2::max_element).fold(0.0, f64::max);
        let columns = self.columns(0.5 / finest);
        let highest = members.iter().map(|p| p.layer.rank).max().unwrap_or(0);
        let sticks_out = members.iter().any(|p| p.layer.tag == TONGUE_FRONT);
        let (mut lips, mut interiors, mut front) = (Vec::new(), Vec::new(), None);
        let mut teeth = Vec::new();
        for mut part in members {
            let above = match &*part.layer.name {
                "mouth-teeth" => Some(0.1),
                "mouth-rim" => Some(0.2),
                "mouth-upper" => Some(0.3),
                _ => None,
            };
            part.draw_rank = above
                .filter(|_| sticks_out)
                .map(|above| highest as f64 + above);
            match &*part.layer.tag {
                "mouth-teeth" => {
                    self.rig_teeth(&mut part);
                    teeth.push(part.into());
                }
                "mouth-tongue" => {
                    self.rig_tongue(&mut part);
                    interiors.push(part.into());
                }
                TONGUE_FRONT => {
                    self.tongue_tip(&mut part);
                    front.get_or_insert_with(|| part.into());
                }
                _ => {
                    self.rig_lip(&mut part, &columns);
                    lips.push(part.into());
                }
            }
        }
        lips.extend(front);
        let speech = Group {
            guide_rows: vec![chin_y],
            ..self.group(&columns, lips, interiors)
        };
        teeth.insert(0, speech.into());
        teeth
    }

    fn group<'a>(
        &'a self,
        columns: &[f64],
        lips: Vec<Node<'a>>,
        interiors: Vec<Node<'a>>,
    ) -> Group<'a> {
        let hole = &self.hole;
        let centre = hole.centre();
        let mut guides = Vec::new();
        for opening in self.funnel_open_keys() {
            let guide = self.guide.as_ref();
            let scale = guide.map_or(1.0, |guide| guide.mouth_bounds(opening, 0.0, 0.0).width);
            let edges = self.neutral_edges(opening);
            for x in columns.iter().map(|x| centre + (x - centre) * scale) {
                let (top, bottom, _) = edges(x);
                guides.extend([top, bottom].map(|y| {
                    let p = self.roll.to_canvas(dvec2(x, y)) * 4.0;
                    p.map(f64::round_ties_even) / 4.0
                }));
            }
        }
        let funnel = self.deform(self.funnel_axes(), |points, v| {
            self.funnel(points, v[0], v[1])
        });
        let rounded = Group {
            guide_points: Some(guides),
            ..Group::new("Mouth Funnel", [funnel], (6, 3), lips)
        };
        let axes = with_opening(&LOWER, &LOWER_KEYS);
        let lower = self.deform(axes, |points, v| self.lower_lip(points, v[0], v[1]));
        let lowered = Group::new("Lower Lip", [lower], (8, 4), vec![rounded.into()]);
        let axes = [Axis::new(&WIDTH, ENDS), Axis::new(&PRESS, ENDS)];
        let shaped = self.deform(axes, |points, v| {
            let width = if self.guide.is_some() { 0.0 } else { v[0] };
            let shaped = points.iter().map(|&p| shape(p, hole, width, v[1]));
            shaped.collect()
        });
        let painted = Group::new("Mouth Shape", [shaped], (2, 2), vec![lowered.into()]);
        let speaking = self.deform([Axis::new(&SPEECH_WEIGHT, [0.0, 1.0])], move |points, v| {
            let narrow = |p: &DVec2| dvec2(p.x - 0.15 * v[0] * (p.x - centre), p.y);
            points.iter().map(narrow).collect()
        });
        let mut children = vec![painted.into()];
        children.extend(interiors);
        Group::new("Mouth Rig", [speaking], (1, 1), children)
    }
}

/// How far their own control moves the upper teeth either way in a mouth that
/// opens by `gap` at most. In a flat one they still have to come out for an F.
#[must_use]
pub fn teeth_travel(gap: f64, span: f64) -> f64 {
    0.28 * gap.max(0.4 * span)
}

/// The free edge of a row of teeth in some shape of the mouth.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// Its height in the middle, and how much lower that is than a quarter of
    /// the mouth to either side.
    edge: f64,
    bow: f64,
    /// The mouth's, in widths of the hole.
    width: f64,
}

impl Row {
    fn of(mouth: &Bounds, lower: bool, level: f64, span: f64) -> Self {
        /// How far behind its lip each row lies that does not show, and by what
        /// share of the gap that ends. The upper one has to come out for an F,
        /// and the lower one to stay hidden until a grin is almost whole.
        const HIDDEN: [f64; 2] = [0.035, 0.2];
        const SHOWN: f64 = 0.05;
        let shown = mouth.teeth[usize::from(lower)];
        let share = shown / mouth.gap().max(1e-6);
        let shown = shown - HIDDEN[usize::from(lower)] * (1.0 - share / SHOWN).max(0.0);
        let edge = if lower {
            mouth.lower[16] - shown
        } else {
            mouth.upper[16] + shown
        };
        Self {
            edge: level + span * edge,
            // Teeth do not arch up.
            bow: span * mouth.bows[usize::from(lower)].max(0.0),
            width: mouth.width,
        }
    }

    /// Where a point of the paint, which lies as `drawn`, goes. The teeth in the
    /// middle only slide and those at the corners follow them, so that a mouth
    /// of any width stays dark at its ends.
    fn place(&self, p: DVec2, drawn: &Self, hole: &Hole) -> DVec2 {
        const KEPT: f64 = 0.6;
        let across = |x: f64, row: &Self| 2.0 * (x - hole.centre()) / (hole.span() * row.width);
        let u = across(p.x, drawn);
        let ends = (self.width / drawn.width).max(KEPT + 0.1) - 1.0;
        let follow = (u.abs() - KEPT).max(0.0) / (1.0 - KEPT) * ends * u.signum();
        let x = p.x + 0.5 * hole.span() * drawn.width * follow;
        let bow = |x: f64, row: &Self| {
            let u = across(x, row).clamp(-1.0, 1.0);
            row.edge - 4.0 * row.bow * u * u
        };
        dvec2(x, p.y + bow(x, self) - bow(p.x, drawn))
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model, NodeId, ParamId};

    use super::super::expression_guides::TeethArt;
    use super::super::expression_guides::tests::{guide, hole};
    use super::super::frame::{measure, tests::portrait};
    use super::super::layers::{Layer, Stack};
    use super::super::material::bind;
    use super::super::parts::{Detail, mesh};
    use super::super::{compact, tree::flatten};
    use super::*;
    use crate::grid::Rgba8;
    use crate::mouthsheet::tests::assert_near;
    use crate::rigmeasure::geometry;

    #[test]
    fn both_lips_meet_on_the_seam_when_the_mouth_is_closed() {
        let hole = hole();
        for i in 1..20 {
            let x = f64::from(i);
            let (top, bottom, _) = hole.edges(x);
            let upper = pose(dvec2(x, top), &hole, 0.0, 0.0);
            let lower = pose(dvec2(x, bottom), &hole, 0.0, 0.0);
            assert!(upper.distance(lower) < 1e-6, "{upper} {lower}");
        }
    }

    #[test]
    fn a_resting_funnel_keeps_its_width_and_a_full_one_narrows() {
        assert_eq!(funnel_width(1.0, 0.0, 1.0), 1.0);
        assert!(funnel_width(1.0, 1.0, 1.0) < 0.7);
        assert!(funnel_width(1.0, 2.0, 1.0) < funnel_width(1.0, 1.0, 1.0));
    }

    #[test]
    fn a_pucker_rounds_the_lips_and_leaves_paint_well_below_them() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let (upper, lower, _) = mouth.neutral_edges(1.0)(10.0);
        let lip = dvec2(18.0, lower);
        let shadow = [
            dvec2(4.0, lower + 3.0 * (lower - upper)),
            dvec2(16.0, lower + 3.0 * (lower - upper)),
        ];
        let moved = mouth.funnel(&[lip, shadow[0], shadow[1]], 1.0, 1.0);
        assert!(moved[0].x < lip.x - 0.7, "{}", moved[0]);
        for (before, after) in shadow.iter().zip(&moved[1..]) {
            assert!(before.distance(*after) < 0.05, "{before} {after}");
        }
    }

    /// A model of a mouth with one part, 40 wide and high from (-10, 30) on a
    /// canvas whose middle is (10, 50), where the hole's is.
    fn model(mouth: &Mouth, layer: Layer) -> Model {
        let stack = Stack::new(dvec2(20., 100.), vec![layer]);
        let layer = &stack.layers[0];
        let part = Part::new(layer, mesh(layer, Detail::Feature));
        let group = Group::new("Mouth", [], (1, 1), mouth.rig(vec![part], 100.0));
        let rig = flatten(&group, &stack).unwrap();
        let textures = vec![compact::png(&layer.image).unwrap()];
        let file = crate::clm::file(rig.structure().unwrap(), textures).unwrap();
        Model::from_clm_file(&file).unwrap()
    }

    fn painted(name: &str) -> Layer {
        let image = Rgba8::new(80, 80, [230, 120, 110, 255]);
        Layer::new(name, [-10., 30., 40., 40.], image)
    }

    /// Where paint at `at` goes in a pose, both on the canvas.
    fn posed(model: &Model, part: &str, at: &[DVec2], pose: &[(&str, f64)]) -> Vec<DVec2> {
        let part = NodeId::new(part).unwrap();
        let mesh = crate::rigmeasure::mesh(model, &part).unwrap();
        let uvs: Vec<DVec2> = at.iter().map(|p| (*p - dvec2(-10., 30.)) / 40.).collect();
        let ids = pose.iter().map(|(name, _)| ParamId::new(*name).unwrap());
        let ids: Vec<ParamId> = ids.collect();
        let pose: Vec<_> = ids.iter().zip(pose).map(|(id, set)| (id, set.1)).collect();
        let points = geometry(model, &pose, [&part]).unwrap();
        let found = bind(&mesh.uvs, &mesh.tris, &uvs).evaluate(&points[&part]);
        let canvas = |p: Option<DVec2>| p.map(|p| dvec2(10. + p.x, 50. - p.y));
        found.into_iter().map(|p| canvas(p).unwrap()).collect()
    }

    #[test]
    fn a_pucker_narrows_a_wide_mouth_and_leaves_a_round_one_as_drawn() {
        let round = 0.3;
        for width in [0.1, 0.2, 0.3, 0.33] {
            assert_eq!(puckered_width(width, round, 2.0, 1.0), width);
        }
        assert!(puckered_width(1.0, round, 1.0, 1.0) < 0.75);
        // Nowhere does the scale change sharply, which would kink the corners.
        let widths = linspace(0.0, 1.2, 241);
        let slopes: Vec<f64> = widths
            .windows(2)
            .map(|w| {
                let [near, far] = [w[0], w[1]].map(|w| puckered_width(w, round, 1.0, 1.0));
                (far - near) / (w[1] - w[0])
            })
            .collect();
        let turn = slopes.windows(2).map(|s| (s[1] - s[0]).abs());
        assert!(turn.fold(0.0, f64::max) < 0.04);
    }

    #[test]
    fn a_tongue_keeps_its_share_of_the_mouth() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let model = model(&mouth, painted("mouth-tongue"));
        let [top, bottom] = mouth.interior_bounds(1.0, 0.0, 0.0);
        let tip = bottom.lerp(top, 0.4);
        for (opening, width, drop) in [
            (1.0, 0.0, 0.0),
            (0.5, 0.0, 0.0),
            (0.2, 1.0, 0.0),
            (0.3, -1.0, 0.0),
            (0.3, -1.0, -0.5),
            (1.0, 0.0, 0.5),
        ] {
            let [top, bottom] = mouth.interior_bounds(opening, 0.0, width);
            let bottom = mouth.lower_lip(&[bottom], drop, opening)[0];
            let pose = [
                ("mouth_open", opening),
                ("mouth_width", width),
                ("lip_lower_drop", drop),
            ];
            let tip = posed(&model, "mouth-tongue", &[tip], &pose)[0];
            let share = (bottom.y - tip.y) / (bottom.y - top.y);
            let slack = if drop == 0.0 { 0.02 } else { 0.08 };
            assert!((share - 0.4).abs() < slack, "{pose:?} {share}");
        }
    }

    #[test]
    fn a_tongue_lies_on_the_lower_lip_down_to_the_corners_of_a_sad_mouth() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let model = model(&mouth, painted("mouth-tongue"));
        let below = mouth.interior_bounds(1.0, 0.0, 0.0)[1] + DVec2::Y * 4.0;
        for opening in [0.2, 0.5, 1.0] {
            let pose = [("mouth_open", opening), ("mouth_smile", -1.0)];
            let lip = mouth.interior_bounds(opening, -1.0, 0.0)[1];
            let spare = posed(&model, "mouth-tongue", &[below], &pose)[0].y - lip.y;
            assert!(spare > 3.5, "{opening}: {spare}");
        }
    }

    const SHAPES: [[f64; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [0.5, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [1.0, 1.0, 0.0],
        [0.5, -1.0, 0.0],
    ];

    fn sticking(tongue: f64, [opening, form, width]: [f64; 3]) -> [(&'static str, f64); 4] {
        [
            ("mouth_open", opening),
            ("mouth_smile", form),
            ("mouth_width", width),
            ("tongue_out", tongue),
        ]
    }

    #[test]
    fn the_middle_of_a_low_tongue_rises_to_the_teeth_while_its_sides_stay() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let image = Rgba8::from_fn(80, 80, |y, _| [230, 120, 110, if y < 50 { 0 } else { 255 }]);
        let model = model(
            &mouth,
            Layer::new("mouth-tongue", [-10., 30., 40., 40.], image),
        );
        let top = [10.0, -9.0].map(|x| dvec2(x, 55.1));
        for opening in [0.5, 1.0] {
            let [upper, lower] = mouth.interior_bounds(opening, 0.0, 0.0);
            let share = |tongue| {
                let pose = sticking(tongue, [opening, 0.0, 0.0]);
                let top = posed(&model, "mouth-tongue", &top, &pose);
                top.into_iter()
                    .map(move |p| (lower.y - p.y) / (lower.y - upper.y))
            };
            let [low, half, high, out] =
                [0.0, 0.5 * TONGUE_UP, TONGUE_UP, 1.0].map(|t| share(t).collect::<Vec<_>>());
            assert!(low[0] < 0.4 && low[0] + 0.1 < half[0] && half[0] + 0.1 < high[0]);
            assert!((0.6..0.75).contains(&high[0]), "{high:?}");
            assert_near(&[high[0], low[1]], &[out[0], high[1]], 0.02);
        }
    }

    #[test]
    fn a_tongue_comes_out_from_the_edge_of_the_lower_lip_in_every_mouth() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let model = model(&mouth, painted("mouth-tongue-front"));
        let [_, edge] = mouth.interior_bounds(1.0, 0.0, 0.0);
        let hangs = edge + DVec2::Y * 0.4 * mouth.open_gap();
        for shape in SHAPES {
            let [_, lip] = mouth.interior_bounds(shape[0], shape[1], shape[2]);
            for (tongue, out) in [(TONGUE_UP, 0.0), (0.6, 0.2), (1.0, 0.4)] {
                let pose = sticking(tongue, shape);
                let [on, below] = posed(&model, "mouth-tongue-front", &[edge, hangs], &pose)[..]
                else {
                    unreachable!()
                };
                let hangs = (below.y - lip.y) / mouth.open_gap();
                assert!((on.y - lip.y).abs() < 0.02, "{pose:?} {on} {lip}");
                assert!((hangs - out).abs() < 0.01, "{pose:?} {hangs}");
            }
        }
    }

    #[test]
    fn rows_of_teeth_come_out_from_behind_their_lips_and_keep_their_size() {
        let roll = measure(&portrait()).unwrap().roll;
        let mut guide = guide();
        guide[MouthName::Round].teeth[1] = 0.2;
        let row = TeethArt {
            shape: MouthName::Wide,
            corners: [DVec2::ZERO, DVec2::X],
            image: Rgba8::new(1, 1, [0; 4]),
            columns: vec![],
            edge: vec![],
        };
        guide.art.teeth = [Some(row.clone()), Some(row)];
        let mouth = Mouth::new(roll, hole(), Some(guide));
        // Both edges are at 49.6 in the grin that they are painted for. The
        // edges of the lips are at 48 and 52 there, at 46 and 60 in an open
        // mouth and at 46 and 54 in a round one.
        let raised = 46.0 - 0.035 * 20.0;
        for (name, away, poses) in [
            (
                "mouth-teeth",
                -6.0,
                [
                    (0.2, 1.0, 0.0, 0.0, 49.6),
                    (1.0, 0.0, 0.0, 0.0, 46.0 + 0.3 * 14.0),
                    (0.3, -1.0, 0.0, 0.0, raised),
                    (0.3, -1.0, 2.0, 0.0, raised),
                    (0.3, -1.0, 2.0, -1.0, raised + 0.28 * 14.0),
                ],
            ),
            (
                "mouth-teeth-lower",
                6.0,
                [
                    (0.2, 1.0, 0.0, 0.0, 49.6),
                    (1.0, 0.0, 0.0, 0.0, 60.0 + 0.2 * 20.0),
                    (0.3, -1.0, 0.0, 0.0, 54.0 - 0.2 * 8.0),
                    (0.3, -1.0, 2.0, 0.0, 54.0 - 0.2 * 8.0 + 0.28 * 14.0),
                    (0.3, -1.0, 2.0, -1.0, 54.0 - 0.2 * 8.0 + 0.28 * 14.0),
                ],
            ),
        ] {
            let layer = Layer {
                tag: "mouth-teeth".to_owned(),
                ..painted(name)
            };
            let model = model(&mouth, layer);
            let at = [0.0, away].map(|y| dvec2(10.0, 49.6 + y));
            for (opening, width, pucker, raise, edge) in poses {
                let mut pose = vec![
                    ("mouth_open", opening),
                    ("mouth_width", width),
                    ("mouth_funnel", pucker),
                ];
                if away < 0.0 {
                    pose.push(("teeth_upper_raise", raise));
                }
                let found = posed(&model, name, &at, &pose);
                assert!(
                    (found[0].y - edge).abs() < 0.05,
                    "{name} {pose:?} {found:?}"
                );
                assert!((found[1].y - found[0].y - away).abs() < 0.01, "{found:?}");
            }
        }
    }

    #[test]
    fn the_teeth_of_a_flat_mouth_still_come_out_for_an_f() {
        let drawn = guide();
        let shown = |span: f64, open: &MouthShape| {
            let row = Row::of(&Bounds::of(&drawn[MouthName::Round]), false, 0.0, span);
            let lip = span * drawn[MouthName::Round].upper[16];
            row.edge + teeth_travel(span * open.gap(), span) - lip
        };
        let mut flat = drawn[MouthName::Open].clone();
        for y in flat.upper.iter_mut().chain(&mut flat.lower) {
            *y *= 0.3;
        }
        assert!(shown(20.0, &flat) > 0.15 * 20.0 * drawn[MouthName::Round].gap());
    }

    #[test]
    fn a_lower_lip_is_thinner_under_an_open_mouth() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let model = model(&mouth, painted("mouth-lower"));
        let paint = [51.0, 54.0].map(|y| dvec2(10.0, y));
        for (opening, width, share) in [
            (0.0, 0.0, 1.0),
            (0.0, -1.0, 1.0),
            (0.2, 1.0, 0.5),
            (0.3, -1.0, 0.5),
            (0.5, 0.0, 0.5),
            (1.0, 0.0, 0.5),
        ] {
            let pose = [("mouth_open", opening), ("mouth_width", width)];
            let [top, end] = posed(&model, "mouth-lower", &paint, &pose)
                .try_into()
                .unwrap();
            let thick: f64 = (end.y - top.y) / 3.0;
            assert!((thick - share).abs() < 0.07, "{pose:?} {thick}");
        }
    }

    #[test]
    fn a_lower_lip_gets_denser_and_the_shadow_below_it_goes_as_the_mouth_opens() {
        let roll = measure(&portrait()).unwrap().roll;
        let mut mouth = Mouth::new(roll, hole(), Some(guide()));
        let lip = painted("mouth-lower");
        assert!(mouth.fade(&lip).is_none());
        mouth.hole.lip_gain = 2.0;
        let fade = mouth.fade(&lip).unwrap();
        let shown = |opening: f64, width: f64| 2.0 * (fade.value)(&[opening, width]);
        assert_eq!([shown(0.0, 0.0), shown(0.0, -1.0)], [1.0; 2]);
        for (opening, width) in [(0.2, 1.0), (0.3, -1.0), (1.0, 0.0)] {
            assert!((shown(opening, width) - 2.0_f64.sqrt()).abs() < 1e-9);
        }
        let shadow = Layer {
            tag: "mouth-lower".to_owned(),
            ..painted(LIP_SHADOW)
        };
        let fade = mouth.fade(&shadow).unwrap();
        assert_eq!(
            [0.0, SEAM_FADE].map(|opening| (fade.value)(&[opening])),
            [1.0, 0.0]
        );
    }

    #[test]
    fn every_mouth_deform_is_finite_with_and_without_a_guide() {
        let roll = measure(&portrait()).unwrap().roll;
        let names = [
            "mouth-cavity",
            "mouth-teeth",
            "mouth-tongue",
            "mouth-rim",
            "mouth-upper",
        ];
        let layers = names.map(|name| {
            let image = Rgba8::new(40, 80, [120, 40, 40, 255]);
            Layer::new(name, [-10.0, 40.0, 40.0, 20.0], image)
        });
        let seam = [dvec2(0.0, 50.0), dvec2(20.0, 50.0)];
        let flat = Hole::new(vec![0.0, 20.0], vec![50.0; 2], vec![50.0; 2], seam);
        for (hole, guide) in [
            (hole(), None),
            (hole(), Some(guide())),
            (flat.clone(), None),
            (flat, Some(guide())),
        ] {
            let mouth = Mouth::new(roll, hole, guide);
            let parts = layers
                .iter()
                .map(|l| Part::new(l, mesh(l, Detail::Feature)));
            let group = Group::new("Mouth", [], (1, 1), mouth.rig(parts.collect(), 100.0));
            let mut pending = vec![&group];
            let mut checked = 0;
            while let Some(group) = pending.pop() {
                for child in &group.children {
                    match child {
                        Node::Group(group) => pending.push(group),
                        Node::Part(part) => {
                            for deform in &part.deforms {
                                let ends = [0, usize::MAX].map(|at| {
                                    let keys = deform.axes.iter().map(|axis| &axis.keys);
                                    keys.map(|k| k[at.min(k.len() - 1)]).collect::<Vec<_>>()
                                });
                                for values in ends {
                                    let moved = (deform.field)(&part.mesh.verts, &values);
                                    assert!(moved.iter().all(|p| p.is_finite()));
                                    checked += 1;
                                }
                            }
                        }
                    }
                }
            }
            assert!(checked > 4);
        }
    }
}
