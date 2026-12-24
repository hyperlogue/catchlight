use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use super::layers::{Layer, Rect, SOLID, Stack};
use super::skull::twin::Set;
use super::skull::{Facing, Mark};
use crate::error::{Result, RigError};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace};
use crate::ops::par;

pub const SIDES: [&str; 2] = ["l", "r"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roll {
    pub angle: f64,
    pub pivot: DVec2,
}

impl Roll {
    fn turn(&self, p: DVec2, angle: f64) -> DVec2 {
        DVec2::from_angle(angle).rotate(p - self.pivot) + self.pivot
    }

    #[must_use]
    pub fn to_aligned(&self, p: DVec2) -> DVec2 {
        self.turn(p, -self.angle)
    }

    #[must_use]
    pub fn to_canvas(&self, p: DVec2) -> DVec2 {
        self.turn(p, self.angle)
    }

    #[must_use]
    pub fn box_to_aligned(&self, rect: &Rect) -> Rect {
        Rect::of(&rect.corners().map(|p| self.to_aligned(p)))
    }

    #[must_use]
    pub fn box_to_canvas(&self, rect: &Rect) -> Rect {
        Rect::of(&rect.corners().map(|p| self.to_canvas(p)))
    }

    pub(super) fn solid_points(&self, layer: &Layer) -> Vec<DVec2> {
        let mut points = layer.solid_points(SOLID);
        for p in &mut points {
            *p = self.to_aligned(*p);
        }
        points
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Eye {
    pub opening: Rect,
    pub corners: [DVec2; 2],
    /// The two ends of its lash, or its corners if it has none.
    pub lash: [DVec2; 2],
    pub region: Rect,
    pub iris: Option<Rect>,
    /// How far the iris can go to the left and to the right before the opening
    /// shows less of it.
    pub room: [f64; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub ys: Vec<f64>,
    pub left: Vec<f64>,
    pub right: Vec<f64>,
}

impl Outline {
    #[must_use]
    pub fn half(&self, left: bool, y: f64) -> f64 {
        let side = if left { &self.left } else { &self.right };
        // Measured outlines have one sample per pixel. A supplied outline
        // can have irregular rows, so verify the interval before using it.
        let i = (y - self.ys[0]) as usize;
        if i < self.ys.len() - 1
            && self.ys[i] <= y
            && y < self.ys[i + 1]
            && self.ys[i + 1] - self.ys[i] == 1.0
        {
            return side[i] + (side[i + 1] - side[i]) * (y - self.ys[i]);
        }
        interp(y, &self.ys, side)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Anchors {
    pub roll: Roll,
    pub face: Rect,
    /// The face's middle line at the eyes and nose.
    pub cx: f64,
    /// The axis the head turns about: the middle line of a head drawn facing
    /// the viewer, and off it by the nose's lead on one drawn turned. The
    /// outlines and `rx` reach out from here.
    pub axis: f64,
    /// How far the drawing itself turns the head, in radians to the viewer's
    /// right.
    pub facing: f64,
    /// Half the width of the face at the cheeks, seen from the front.
    pub unit: f64,
    pub rx: f64,
    pub ry: f64,
    pub eye_y: f64,
    pub mouth_y: f64,
    pub chin_y: f64,
    pub crown_y: f64,
    pub head_outline: Outline,
    pub eyes: BTreeMap<&'static str, Eye>,
    pub brows: BTreeMap<&'static str, Rect>,
    pub ears: BTreeMap<&'static str, Rect>,
    /// Where the ear is that the drawing hides, if it was made.
    pub hidden_ear: Option<Set>,
    pub nose: Option<Rect>,
    /// The middle of its paint, less what lies near the eyes.
    pub nose_middle: Option<DVec2>,
    pub mouth: Option<Rect>,
    pub torso: Option<Rect>,
    pub shoulder_y: f64,
    pub waist_y: f64,
}

impl Anchors {
    /// These, with the head turned as `drawn` measured it.
    pub(crate) fn facing_as(self, drawn: &Self) -> Self {
        Self {
            axis: drawn.axis,
            facing: drawn.facing,
            unit: drawn.unit,
            hidden_ear: drawn.hidden_ear,
            ..self
        }
    }
}

fn chest(shoulder_y: f64, face: Rect) -> f64 {
    shoulder_y + face.h() * 0.5
}

pub(super) fn chest_guide(stack: &Stack, a: &Anchors) -> Option<f64> {
    let lower = stack.bbox(&["bottomwear"])?;
    let face = stack
        .get("face")
        .or_else(|| stack.get("head"))?
        .bbox(SOLID)?;
    let row = chest(a.shoulder_y, face);
    (lower.y0 < row && row < a.waist_y).then_some(row)
}

#[must_use]
pub fn aligned_box(layer: Option<&Layer>, roll: &Roll) -> Option<Rect> {
    let points = roll.solid_points(layer?);
    (!points.is_empty()).then(|| Rect::of(&points))
}

#[must_use]
pub fn mean(points: impl IntoIterator<Item = DVec2>) -> DVec2 {
    let (sum, count) = points
        .into_iter()
        .fold((DVec2::ZERO, 0.0), |(sum, count), p| (sum + p, count + 1.0));
    sum / count
}

fn corners(layer: &Layer, roll: &Roll) -> [DVec2; 2] {
    let points = roll.solid_points(layer);
    let bounds = Rect::of(&points);
    let band = bounds.w() * 0.04;
    let points = || points.iter().copied();
    [
        mean(points().filter(|p| p.x <= bounds.x0 + band)),
        mean(points().filter(|p| p.x >= bounds.x1 - band)),
    ]
}

/// How far `iris` can go to the left and to the right within `opening`.
fn room(iris: &Layer, opening: &Layer, roll: &Roll) -> [f64; 2] {
    let points = iris.solid_points(SOLID);
    let wide = Rect::of(&points).w();
    [-1.0, 1.0].map(|side| {
        let way = side * DVec2::from_angle(roll.angle);
        let shows = |by: f64| {
            let inside = |p: &&DVec2| opening.sample(**p + way * by) >= SOLID;
            points.iter().filter(inside).count() as f64
        };
        let least = 0.95 * shows(0.0);
        let steps = linspace(0.0, 0.4 * wide, 17).into_iter();
        steps
            .take_while(|&by| shows(by) >= least)
            .last()
            .unwrap_or(0.0)
    })
}

/// The highest row of paint near the middle line at `cx`.
fn crown(layer: &Layer, roll: Roll, cx: f64, half_width: f64) -> f64 {
    let rotation = DVec2::from_angle(-roll.angle);
    let rows: Vec<usize> = (0..layer.alpha.h()).collect();
    let tops = par::map(&rows, |&y| {
        let mut top = f64::INFINITY;
        for (x, &alpha) in layer.alpha.row(y).iter().enumerate() {
            if alpha >= SOLID as f32 {
                let point = layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
                let p = rotation.rotate(point - roll.pivot) + roll.pivot;
                if (p.x - cx).abs() < half_width {
                    top = top.min(p.y);
                }
            }
        }
        top
    });
    tops.into_iter().fold(f64::INFINITY, f64::min)
}

fn outline(points: &[DVec2], cx: f64, face: &Rect) -> Outline {
    if points.is_empty() {
        return Outline {
            ys: vec![face.y0, face.y1],
            left: vec![cx - face.x0; 2],
            right: vec![face.x1 - cx; 2],
        };
    }
    let row = |y: f64| y.round_ties_even() as i64;
    let bounds = Rect::of(points);
    let (low, high) = (row(bounds.y0), row(bounds.y1));
    let count = (high - low) as usize + 1;
    let mut left = vec![0.0_f64; count];
    let mut right = vec![0.0_f64; count];
    let mut hit = vec![false; count];
    for p in points {
        let at = (row(p.y) - low) as usize;
        left[at] = left[at].max(cx - p.x);
        right[at] = right[at].max(p.x - cx);
        hit[at] = true;
    }
    let smooth = |side: Vec<f64>| {
        let at: Vec<f64> = (0..count).filter(|&i| hit[i]).map(|i| i as f64).collect();
        let known: Vec<f64> = (0..count).filter(|&i| hit[i]).map(|i| side[i]).collect();
        let side: Vec<f64> = (0..count).map(|i| interp(i as f64, &at, &known)).collect();
        let mut side = gaussian_1d(&side, 0.1 * face.h(), Edge::Nearest);
        for half in &mut side {
            *half = half.max(1.0);
        }
        side
    };
    Outline {
        ys: (low..=high).map(|y| y as f64).collect(),
        left: smooth(left),
        right: smooth(right),
    }
}

fn opening<'a>(stack: &'a Stack, side: &str) -> Option<&'a Layer> {
    ["eye-aperture", "eyewhite"]
        .iter()
        .filter_map(|tag| stack.get(&format!("{tag}-{side}")))
        .find(|layer| layer.bbox(SOLID).is_some())
}

/// The middle of the points below row `y`.
fn below(points: &[DVec2], y: f64) -> DVec2 {
    mean(points.iter().copied().filter(|p| p.y > y))
}

/// The features that tell how a face is drawn turned. Each lies at much the same
/// place of every head.
fn marks(
    skin: &[DVec2],
    face: &Rect,
    eyes: &BTreeMap<&str, Eye>,
    brows: &BTreeMap<&str, Rect>,
    nose: Option<DVec2>,
    [mouth, eye_y, mouth_y]: [f64; 3],
) -> Vec<Mark> {
    let mark = |seen, side, depth, weight| Mark {
        seen,
        side,
        depth,
        weight,
    };
    let sign = |side: &str| if side == "l" { 1.0 } else { -1.0 };
    let mut out = Vec::new();
    for (side, eye) in eyes {
        let [left, right] = eye.corners.map(|p| p.x);
        let sign = sign(side);
        let (inner, outer) = if sign > 0.0 {
            (left, right)
        } else {
            (right, left)
        };
        out.push(mark(inner, 0.30 * sign, Some(0.79), 1.0));
        out.push(mark(outer, 0.75 * sign, Some(0.57), 1.0));
    }
    for (side, brow) in brows {
        out.push(mark(brow.cx(), 0.55 * sign(side), Some(0.76), 0.5));
    }
    if let Some(tip) = nose {
        out.push(mark(tip.x, 0.0, Some(1.14), 1.0));
    }
    if mouth.is_finite() {
        out.push(mark(mouth, 0.0, Some(0.80), 1.0));
    }
    let chin = below(skin, face.y1 - 0.012 * face.h());
    out.push(mark(chin.x, 0.0, Some(0.72), 0.6));
    let rows = [
        (eye_y + 0.25 * (mouth_y - eye_y), 0.98, 0.5),
        (mouth_y, 0.72, 1.0),
    ];
    for (row, wide, weight) in rows {
        let near = skin.iter().filter(|p| (p.y - row).abs() < 0.01 * face.h());
        let ends = near.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], p| {
            [low.min(p.x), high.max(p.x)]
        });
        if ends[0] < ends[1] {
            out.push(mark(ends[0], -wide, None, weight));
            out.push(mark(ends[1], wide, None, weight));
        }
    }
    out
}

pub fn measure(stack: &Stack) -> Result<Anchors> {
    let missing = || RigError::Rig("the rig needs a face layer to place the head".to_owned());
    let face_layer = stack
        .get("face")
        .or_else(|| stack.get("head"))
        .ok_or_else(missing)?;
    let face0 = face_layer.bbox(SOLID).ok_or_else(missing)?;

    let mut angle = 0.0;
    let centre = |layer: Option<&Layer>| {
        let points = layer?.solid_points(SOLID);
        (!points.is_empty()).then(|| mean(points))
    };
    let apart = |[left, right]: [Option<&Layer>; 2]| Some(centre(left)? - centre(right)?);
    let pair = |tag: &str| SIDES.map(|side| stack.get(&format!("{tag}-{side}")));
    let level = apart(SIDES.map(|side| opening(stack, side)))
        .or_else(|| apart(pair("irides")))
        .or_else(|| apart(pair("eyelash")))
        .or_else(|| apart(pair("ears")))
        .or_else(|| apart(pair("eyebrow")));
    if let Some(level) = level {
        angle = level.to_angle();
        if angle.abs() < 1.5_f64.to_radians() {
            angle = 0.0;
        }
    }
    let roll = Roll {
        angle,
        pivot: dvec2(face0.cx(), face0.cy()),
    };
    let aligned = |tag: &str| aligned_box(stack.get(tag), &roll);
    let sided = |tag: &str| {
        SIDES
            .into_iter()
            .filter_map(|side| Some((side, aligned(&format!("{tag}-{side}"))?)))
            .collect::<BTreeMap<_, _>>()
    };
    let skin = roll.solid_points(face_layer);
    let face = Rect::of(&skin);
    let eye = |side: &str| {
        let layer = opening(stack, side)?;
        let lash = stack.get(&format!("eyelash-{side}"));
        let lash = lash.filter(|layer| layer.bbox(SOLID).is_some());
        let iris = stack.get(&format!("irides-{side}"));
        let iris = iris.filter(|layer| layer.bbox(SOLID).is_some());
        let parts = [
            "eyewhite",
            "eyelash",
            "eyelash-bottom",
            "irides",
            "eye-aperture",
        ];
        Some(Eye {
            opening: aligned_box(Some(layer), &roll)?,
            corners: corners(layer, &roll),
            lash: corners(lash.unwrap_or(layer), &roll),
            region: Rect::union_all(parts.map(|tag| aligned(&format!("{tag}-{side}"))))?,
            iris: aligned_box(iris, &roll),
            room: iris.map_or([0.0; 2], |iris| room(iris, layer, &roll)),
        })
    };
    let eyes: BTreeMap<_, _> = SIDES
        .into_iter()
        .filter_map(|side| Some((side, eye(side)?)))
        .collect();
    let nose = aligned("nose");
    let mouth = aligned("mouth").or_else(|| {
        let parts = stack.layers.iter().filter(|l| l.tag.starts_with("mouth-"));
        Rect::union_all(parts.map(|layer| aligned_box(Some(layer), &roll)))
    });

    let brows = sided("eyebrow");
    let sockets: Vec<DVec2> = SIDES
        .into_iter()
        .filter_map(|side| {
            let drawn = ["irides", "eyelash"].iter();
            let found = eyes.get(side).map(|eye| eye.opening);
            found.or_else(|| {
                drawn
                    .into_iter()
                    .find_map(|tag| aligned(&format!("{tag}-{side}")))
            })
        })
        .map(|found| dvec2(found.cx(), found.cy()))
        .collect();
    let mut eye_centre = if sockets.is_empty() {
        dvec2(face.cx(), face.y0 + face.h() * 0.45)
    } else {
        mean(sockets.iter().copied())
    };
    // A lone eye gives the height of the pair but not its middle.
    if sockets.len() < 2 {
        eye_centre.x = match (brows.get("l"), brows.get("r"), mouth) {
            (Some(left), Some(right), _) => f64::midpoint(left.cx(), right.cx()),
            (_, _, Some(mouth)) => mouth.cx(),
            _ => face.cx(),
        };
    }
    let mouth_y = mouth.map_or_else(|| face.y0 + face.h() * 0.78, |mouth| mouth.cy());
    let cx = match (nose, mouth) {
        (Some(nose), _) => eye_centre.x * 0.72 + nose.cx() * 0.28,
        (None, Some(mouth)) => eye_centre.x * 0.82 + mouth.cx() * 0.18,
        (None, None) => eye_centre.x,
    };
    let inner = |x: f64| x.clamp(face.x0 + face.w() * 0.3, face.x1 - face.w() * 0.3);
    let cx = inner(cx);
    let low_nose = nose.zip(stack.get("nose")).map(|(nose, layer)| {
        let points = roll.solid_points(layer);
        let tip = nose.y1 - (0.25 * nose.h()).max(3.0);
        let half = f64::midpoint(eye_centre.y, nose.y1);
        [tip, half].map(|row| below(&points, row.min(tip)))
    });
    let marks = marks(
        &skin,
        &face,
        &eyes,
        &brows,
        low_nose.map(|[tip, _]| tip),
        [
            mouth.map_or(f64::NAN, |mouth| mouth.cx()),
            eye_centre.y,
            mouth_y,
        ],
    );
    let Facing { yaw, axis, unit } = Facing::read(&marks);
    let axis = inner(axis);
    let cy = (eye_centre.y + (mouth_y - eye_centre.y) * 0.38)
        .clamp(face.y0 + face.h() * 0.3, face.y0 + face.h() * 0.62);

    let hair = stack.layers.iter();
    let hair = hair.filter(|l| l.tag.contains("hair") && !l.tag.contains("shadow"));
    let mut crown_y = hair
        .map(|layer| crown(layer, roll, axis, 0.15 * face.w()))
        .fold(f64::INFINITY, f64::min);
    if !crown_y.is_finite() {
        crown_y = face.y0 - 0.4 * face.h();
    }

    let torso = stack.bbox(&["topwear"]);
    let shoulder_y = torso.map_or_else(|| face0.y1 + face0.h() * 0.2, |torso| torso.y0);
    let shortest = chest(shoulder_y, face0);
    let waist_y = match (stack.bbox(&["bottomwear"]), torso) {
        // A continuous underlayer can reach up to the collar. Treating
        // that as the waist compresses the turn into the neck and puts
        // the chest in front of the projection camera.
        (Some(lower), Some(upper)) if lower.y0 < shortest && upper.y1 < lower.y1 => upper.y1,
        (Some(lower), _) => lower.y0,
        // A figure drawn in one piece goes on below its waist.
        (None, Some(torso)) => torso.y1.min(face0.y1 + 1.65 * face0.h()),
        (None, None) => shoulder_y + face0.h() * 1.5,
    };

    Ok(Anchors {
        roll,
        face,
        cx,
        axis,
        facing: yaw,
        unit,
        rx: (axis - face.x0).max(face.x1 - axis),
        ry: (cy - face.y0).max(face.y1 - cy),
        eye_y: eye_centre.y,
        mouth_y,
        chin_y: face.y1,
        crown_y: crown_y.min(face.y0),
        head_outline: outline(&skin, axis, &face),
        eyes,
        brows,
        ears: sided("ears"),
        hidden_ear: None,
        nose,
        nose_middle: low_nose.map(|[_, middle]| middle),
        mouth,
        torso,
        shoulder_y,
        waist_y: waist_y.max(shortest),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::grid::{Grid, Rgba8};
    use crate::layers::Place;

    fn layer(name: &str, place: Place) -> Layer {
        let size = (place[3] as usize, place[2] as usize);
        Layer::new(name, place, Rgba8::new(size.0, size.1, [90, 80, 70, 255]))
    }

    #[test]
    fn half_width_matches_interpolation_on_pixel_and_irregular_rows() {
        for ys in [vec![-1., 0., 1., 2.], vec![-1., -0.25, 0.75, 2.]] {
            let shape = Outline {
                ys,
                left: vec![3., 7., 2., 1.],
                right: vec![2., 5., 1., 4.],
            };
            for i in -16..=24 {
                let y = f64::from(i) / 8.;
                for (left, side) in [(true, &shape.left), (false, &shape.right)] {
                    assert_eq!(shape.half(left, y), interp(y, &shape.ys, side));
                }
            }
        }
    }

    #[test]
    fn the_crown_is_the_highest_paint_near_the_middle_line() {
        let mut lock = layer("hair", [-3., 5., 21., 32.]);
        let roll = Roll {
            angle: -0.35,
            pivot: dvec2(3., 8.),
        };
        for y in 2..9 {
            lock.alpha.row_mut(y).fill(0.);
        }
        let near = roll.solid_points(&lock).into_iter();
        let near = near.filter(|p| (p.x - 4.).abs() < 2.).map(|p| p.y);
        assert_eq!(
            crown(&lock, roll, 4., 2.),
            near.fold(f64::INFINITY, f64::min)
        );
    }

    pub fn portrait() -> Stack {
        let (w, h) = (100, 120);
        let oval = Grid::from_fn(h, w, |y, x| {
            let u = (x as f64 + 0.5) / w as f64 * 2.0 - 1.0;
            let v = (y as f64 + 0.5) / h as f64 * 2.0 - 1.0;
            [230, 190, 170, if u * u + v * v < 1.0 { 255 } else { 0 }]
        });
        Stack::new(
            dvec2(300.0, 400.0),
            vec![
                layer("back hair", [85.0, 20.0, 130.0, 160.0]),
                Layer::new("face", [100.0, 40.0, 100.0, 120.0], oval),
                layer("nose", [148.0, 110.0, 4.0, 6.0]),
                layer("mouth", [140.0, 130.0, 20.0, 4.0]),
                layer("eyewhite-r", [112.0, 90.0, 24.0, 12.0]),
                layer("eyewhite-l", [164.0, 90.0, 24.0, 12.0]),
                layer("irides-r", [119.0, 90.0, 10.0, 12.0]),
                layer("irides-l", [171.0, 90.0, 10.0, 12.0]),
                layer("ears-l", [196.0, 90.0, 10.0, 20.0]),
                layer("torso", [90.0, 180.0, 120.0, 100.0]),
                layer("pelvis", [100.0, 270.0, 100.0, 60.0]),
            ],
        )
    }

    #[test]
    fn a_level_face_is_measured_around_its_features() {
        let a = measure(&portrait()).unwrap();
        assert_eq!(a.roll.angle, 0.0);
        assert_eq!((a.face.y0, a.face.y1), (40.5, 159.5));
        assert_eq!((a.cx, a.eye_y, a.mouth_y), (150.0, 96.0, 132.0));
        assert_eq!(a.crown_y, 20.5);
        assert_eq!((a.shoulder_y, a.waist_y), (180.0, 270.0));
        assert_eq!(
            a.eyes["r"].corners,
            [dvec2(112.5, 96.0), dvec2(135.5, 96.0)]
        );
        assert_eq!(a.ears.keys().copied().collect::<Vec<_>>(), ["l"]);
        let head = a.head_outline.half(false, 100.0);
        assert!((head - 48.591_565_621_790_8).abs() < 1e-9);
    }

    #[test]
    fn a_lower_layer_reaching_the_collar_does_not_fold_the_shirt_on_a_turn() {
        use crate::rig::body::{Body, Role};
        use crate::rig::fields::Tuning;

        let mut layers = portrait().layers;
        layers.retain(|l| l.name != "torso" && l.name != "pelvis");
        layers.extend([
            layer("torso", [10., 180., 280., 200.]),
            layer("pelvis", [40., 188., 220., 400.]),
            layer("handwear-l", [270., 224., 30., 160.]),
        ]);
        let stack = Stack::new(dvec2(300., 600.), layers);
        let a = measure(&stack).unwrap();
        assert_eq!(a.waist_y, 380.);
        assert_eq!(chest_guide(&stack, &a), Some(240.));
        let body = Body::measure(&a, &stack, &Tuning::default());
        for yaw in [-7.5, 7.5] {
            for y in (180..380).step_by(5) {
                let row: Vec<_> = (10..290)
                    .step_by(5)
                    .map(|x| dvec2(f64::from(x), f64::from(y)))
                    .collect();
                let posed = body.turn(&row, yaw, Role::Torso);
                assert!(posed.windows(2).all(|w| w[0].x < w[1].x));
            }
        }
    }

    #[test]
    fn a_tilted_head_is_measured_upright() {
        let mut stack = portrait();
        for layer in &mut stack.layers {
            if layer.tag.ends_with("-l") {
                layer.place[1] += 10.0;
            }
        }
        let a = measure(&stack).unwrap();
        assert!((a.roll.angle - (10.0_f64 / 52.0).atan()).abs() < 1e-9);
        let eyes = a.eyes.values().map(|eye| eye.opening.cy());
        let [left, right] = eyes.collect::<Vec<_>>()[..] else {
            unreachable!()
        };
        assert!((left - right).abs() < 0.1);
        let p = dvec2(7.0, 9.0);
        assert!((a.roll.to_canvas(a.roll.to_aligned(p)) - p).length() < 1e-9);
    }

    #[test]
    fn hidden_eyes_leave_the_face_centred_and_upright() {
        for (hidden, seen, eye_y) in [
            (&["eyewhite-l", "irides-l"][..], 1, 96.0),
            (&["eyewhite-r", "irides-r"], 1, 96.0),
            (&["eyewhite-l", "eyewhite-r"], 0, 96.0),
            (
                &["eyewhite-l", "eyewhite-r", "irides-l", "irides-r"],
                0,
                94.05,
            ),
        ] {
            let mut stack = portrait();
            stack
                .layers
                .retain(|layer| !hidden.contains(&layer.tag.as_str()));
            let a = measure(&stack).unwrap();
            assert_eq!(a.eyes.len(), seen);
            assert_eq!((a.cx, a.roll.angle), (150.0, 0.0));
            assert!((a.eye_y - eye_y).abs() < 1e-9, "{}", a.eye_y);
            if hidden.len() == 2 && seen == 0 {
                continue;
            }

            stack.layers.extend([
                layer("ears-r", [94.0, 80.0, 10.0, 20.0]),
                layer("eyebrow-r", [112.0, 70.0, 24.0, 4.0]),
                layer("eyebrow-l", [164.0, 60.0, 24.0, 4.0]),
            ]);
            let a = measure(&stack).unwrap();
            assert!((a.roll.angle - (10.0_f64 / 102.0).atan()).abs() < 1e-9);
        }
    }

    #[test]
    fn a_sleeve_is_no_torso() {
        let mut stack = portrait();
        stack.layers.retain(|layer| layer.name != "torso");
        let mut sleeve = layer("upper-arm-r", [70.0, 180.0, 20.0, 50.0]);
        sleeve.tag = "topwear".into();
        stack.layers.push(sleeve);
        assert_eq!(measure(&stack).unwrap().torso, None);
    }

    #[test]
    fn a_stack_without_a_face_is_refused() {
        let stack = Stack::new(dvec2(10.0, 10.0), vec![layer("nose", [0.0, 0.0, 4.0, 4.0])]);
        assert!(measure(&stack).is_err());
    }
}
