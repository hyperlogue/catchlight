//! Where a made clip's camera looks: the model's marked zones and landmarks,
//! or, where it marks none, where they lie on the art.

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry};
use catchlight_core::{Model, ModelNodeKind, NodeId, ParamId, Puppet, Vec2};
use catchlight_editor_protocol::Camera;
use catchlight_extension_humanoid::{Body, ControlValues, Humanoid, Landmark, Zone};

/// What a camera frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    /// The head, close, for the eyes and the mouth.
    Face,
    /// The head with room around it, for what a face clip changes beside
    /// it, such as blush.
    Head,
    /// The head with room to turn, and the neck under it.
    Neck,
    /// From the crown to the chest.
    Bust,
    /// From the crown to the waist.
    WaistUp,
    FullBody,
    /// The full body wherever the body clip takes its arms and legs.
    Body,
    /// The head and whatever the motion responses move, wherever the
    /// motion clip takes them.
    Motion,
}

impl Shot {
    pub const ALL: [Self; 8] = [
        Self::Face,
        Self::Head,
        Self::Neck,
        Self::Bust,
        Self::WaistUp,
        Self::FullBody,
        Self::Body,
        Self::Motion,
    ];

    /// The share of the subject the frame's height takes, so a turning head
    /// or a swinging arm stays in it.
    const fn room(self) -> f32 {
        match self {
            Self::Face => 1.15,
            Self::Neck => 1.2,
            Self::Head => 1.35,
            Self::Bust | Self::WaistUp => 1.08,
            Self::FullBody => 1.1,
            Self::Body => 1.06,
            Self::Motion => 1.25,
        }
    }
}

/// Poses of the standard controls, each a control and its value.
pub struct Poses {
    /// The head controls at an extreme each, which find the head on a
    /// model that marks none.
    pub head: Vec<(&'static str, f32)>,
    /// The eyes closed and the mouth open, which find the face.
    pub eyes: Vec<(&'static str, f32)>,
    pub mouth: Vec<(&'static str, f32)>,
    /// Where the motion and body clips go, which their cameras must hold.
    pub motion: Vec<Vec<(&'static str, f32)>>,
    pub body: Vec<Vec<(&'static str, f32)>>,
}

/// Where each subject lies at rest, in world units with Y up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frames {
    /// The marked face, or from the brows to the chin and cheek to cheek.
    face: Bounds2,
    head: Bounds2,
    bust: Bounds2,
    waist_up: Bounds2,
    full_body: Bounds2,
    body: Bounds2,
    motion: Bounds2,
}

/// The pixels a review sheet's cell is tall; its width follows the subject.
const CELL_HEIGHT: f32 = 768.0;

/// A vertex moves with the head when a head control carries it at least
/// this share of the farthest any vertex goes.
const CARRIED: f32 = 0.25;
/// A vertex responds to motion when the responses' outputs at their ends
/// carry it at least this share of the farthest any vertex goes.
const RESPONDING: f32 = 0.1;
/// Head heights the neck reaches below the head.
const NECK_HEADS: f32 = 0.5;
/// A face reaches above the eyes, and below the mouth, these shares of the
/// way from the eyes down to the mouth; it is this many times as wide as
/// the eyes.
const BROW: f32 = 1.4;
const CHIN: f32 = 0.9;
const CHEEKS: f32 = 1.5;
/// What the head controls carry, cut to the face grown this many times
/// about its centre, is the head without the hair that hangs below it.
const HEAD_FACES: f32 = 1.7;
/// Without a marked head or a head control, the head is taken as this share
/// of the full body's height, at its top.
const HEAD_SHARE: f32 = 0.2;
/// Head heights from the crown down to the chest, and to the waist, on a
/// figure that marks neither.
const BUST_HEADS: f32 = 2.0;
const WAIST_HEADS: f32 = 3.2;

impl Frames {
    /// `None` when the model draws nothing.
    #[must_use]
    pub fn measure(model: &Model, poses: &Poses) -> Option<Self> {
        let humanoid = model.extension::<Humanoid>().ok();
        let rest = still(model, humanoid, &ControlValues::new());
        let geometry = EvaluatedGeometry::new(model, &rest).ok()?;
        let full_body = Body::zone(model, &geometry, Zone::FullBody)
            .ok()
            .flatten()?;
        let parts = parts(model);
        let points: Vec<Vec2> = parts
            .iter()
            .flat_map(|id| points_of(&geometry, id))
            .collect();
        let marked = Body::zone(model, &geometry, Zone::Head).ok().flatten();
        let marked_face = Body::zone(model, &geometry, Zone::Face).ok().flatten();
        let pose = |pose: &[(&str, f32)]| posed(model, humanoid, pose);
        let face = (!poses.eyes.is_empty() && !poses.mouth.is_empty())
            .then(|| {
                let eyes = moved(model, &geometry, &parts, [pose(&poses.eyes)], CARRIED)?;
                let mouth = moved(model, &geometry, &parts, [pose(&poses.mouth)], CARRIED)?;
                between(eyes, mouth)
            })
            .flatten();
        let head = marked.unwrap_or_else(|| {
            let carried = humanoid.and_then(|_| {
                let posed = poses.head.iter().map(|&p| pose(&[p]));
                moved(model, &geometry, &parts, posed, CARRIED)
            });
            match (carried, face) {
                (Some(carried), Some(face)) => meet(carried, grown(face, HEAD_FACES)),
                (Some(carried), None) => carried,
                (None, Some(face)) => grown(face, HEAD_FACES),
                (None, None) => crown(&points, full_body),
            }
        });
        let outputs = response_outputs(model);
        let responding = (!outputs.is_empty())
            .then(|| {
                let mut puppet = Puppet::new(model);
                puppet.set_motion_responses_enabled(false);
                for (param, value) in &outputs {
                    puppet.set_param_value(param, *value);
                }
                puppet.tick(model, 0.0);
                moved(model, &geometry, &parts, [puppet], RESPONDING)
            })
            .flatten();
        let motion = swept(
            model,
            humanoid,
            &geometry,
            &parts,
            responding.map_or(full_body, |moved| moved.union(head)),
            &poses.motion,
        );
        let body = swept(model, humanoid, &geometry, &parts, full_body, &poses.body);
        let down_to = |landmark: Landmark, heads: f32| {
            marked
                .and_then(|_| {
                    Body::head_down_to(model, &geometry, landmark)
                        .ok()
                        .flatten()
                })
                .unwrap_or_else(|| band(&points, head, heads, full_body))
        };
        Some(Self {
            face: marked_face.unwrap_or_else(|| face.map_or(head, |face| meet(face, head))),
            head,
            bust: down_to(Landmark::Chest, BUST_HEADS),
            waist_up: down_to(Landmark::Waist, WAIST_HEADS),
            full_body,
            body,
            motion,
        })
    }

    fn subject(&self, shot: Shot) -> Bounds2 {
        match shot {
            Shot::Face => self.face,
            Shot::Head => self.head,
            Shot::Neck => {
                let down = (self.head.max.y - self.head.min.y) * NECK_HEADS;
                Bounds2 {
                    min: Vec2::new(self.head.min.x, self.head.min.y - down),
                    max: self.head.max,
                }
            }
            Shot::Bust => self.bust,
            Shot::WaistUp => self.waist_up,
            Shot::FullBody => self.full_body,
            Shot::Body => self.body,
            Shot::Motion => self.motion,
        }
    }

    /// The size, in pixels, of a review sheet's cell that `shot` fills: as
    /// tall as it is, and as wide as its subject, never wider than square.
    #[must_use]
    pub fn cell(&self, shot: Shot) -> [u32; 2] {
        let size = self.subject(shot).max - self.subject(shot).min;
        let aspect = match shot {
            Shot::Bust | Shot::WaistUp => 1.0,
            _ if size.y > 0.0 => (size.x / size.y).clamp(0.5, 1.0),
            _ => 1.0,
        };
        let width = (CELL_HEIGHT * aspect / 16.0).round() * 16.0;
        [width as u32, CELL_HEIGHT as u32]
    }

    /// `camera`, which looked at `old`'s subjects, moved and scaled as the
    /// shot it frames most nearly moved and grew from `old` to these.
    #[must_use]
    pub fn refit(&self, old: &Self, camera: Camera) -> Camera {
        let off = |shot: Shot| {
            let at = old.camera(shot);
            let dx = (camera.center[0] - at.center[0]) / at.height;
            let dy = (camera.center[1] - at.center[1]) / at.height;
            (dx.hypot(dy) + (camera.height / at.height).ln().abs(), shot)
        };
        let Some((_, shot)) = Shot::ALL
            .into_iter()
            .map(off)
            .filter(|(score, _)| score.is_finite())
            .min_by(|a, b| a.0.total_cmp(&b.0))
        else {
            return camera;
        };
        let (was, now) = (old.camera(shot), self.camera(shot));
        let scale = now.height / was.height;
        Camera {
            center: [
                now.center[0] + (camera.center[0] - was.center[0]) * scale,
                now.center[1] + (camera.center[1] - was.center[1]) * scale,
            ],
            height: camera.height * scale,
        }
    }

    /// A camera with all of `shot` in a square frame, and room around it.
    #[must_use]
    pub fn camera(&self, shot: Shot) -> Camera {
        let subject = self.subject(shot);
        let size = subject.max - subject.min;
        let center = (subject.min + subject.max) * 0.5;
        // A bust or waist-up shot is framed by its height: the shoulders
        // and arms may run off its sides.
        let across = match shot {
            Shot::Bust | Shot::WaistUp => size.y,
            _ => size.x.max(size.y),
        };
        Camera {
            center: [center.x, center.y],
            height: (across * shot.room()).max(1.0),
        }
    }
}

/// A puppet of `model` with each control of `pose` at its value.
fn posed(model: &Model, humanoid: Option<&Humanoid>, pose: &[(&str, f32)]) -> Puppet {
    let mut controls = ControlValues::new();
    for &(control, value) in pose {
        controls.set(control, value);
    }
    still(model, humanoid, &controls)
}

/// The face around `eyes` and `mouth`, where closing the eyes and opening
/// the mouth move the art; `None` unless the eyes are above the mouth.
fn between(eyes: Bounds2, mouth: Bounds2) -> Option<Bounds2> {
    let reach = (eyes.min.y + eyes.max.y - mouth.min.y - mouth.max.y) * 0.5;
    if reach.is_nan() || reach <= 0.0 {
        return None;
    }
    let centre = (eyes.min.x + eyes.max.x) * 0.5;
    let half = ((eyes.max.x - eyes.min.x) * CHEEKS).max(reach * 2.0) * 0.5;
    Some(Bounds2 {
        min: Vec2::new(centre - half, mouth.min.y - reach * CHIN),
        max: Vec2::new(centre + half, eyes.max.y + reach * BROW),
    })
}

/// `bounds` grown `times` about its centre.
fn grown(bounds: Bounds2, times: f32) -> Bounds2 {
    let centre = (bounds.min + bounds.max) * 0.5;
    let half = (bounds.max - bounds.min) * 0.5 * times;
    Bounds2 {
        min: centre - half,
        max: centre + half,
    }
}

/// What `a` and `b` share, or `a` when they share nothing.
fn meet(a: Bounds2, b: Bounds2) -> Bounds2 {
    let min = a.min.max(b.min);
    let max = a.max.min(b.max);
    if min.x < max.x && min.y < max.y {
        Bounds2 { min, max }
    } else {
        a
    }
}

/// A puppet of `model` posed by `controls` alone: no motion responses, no
/// time passed.
fn still(model: &Model, humanoid: Option<&Humanoid>, controls: &ControlValues) -> Puppet {
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    if let Some(humanoid) = humanoid {
        humanoid.pose(controls, &mut puppet);
    }
    puppet.tick(model, 0.0);
    puppet
}

fn parts(model: &Model) -> Vec<NodeId> {
    model
        .nodes_in_order()
        .into_iter()
        .filter(|id| {
            matches!(
                model.node(id).map(|n| &n.kind),
                Some(ModelNodeKind::Part(_))
            )
        })
        .collect()
}

fn points_of(geometry: &EvaluatedGeometry, part: &NodeId) -> Vec<Vec2> {
    geometry
        .mesh(part)
        .map_or_default(|mesh| mesh.vertices().map(|v| v.world.truncate()).collect())
}

fn bounds_of(points: impl IntoIterator<Item = Vec2>) -> Option<Bounds2> {
    points
        .into_iter()
        .filter(|p| p.is_finite())
        .fold(None, |bounds, p| {
            let point = Bounds2 { min: p, max: p };
            Some(bounds.map_or(point, |b: Bounds2| b.union(point)))
        })
}

/// Each motion response's output param at the end of its range farther
/// from its default.
fn response_outputs(model: &Model) -> Vec<(ParamId, f32)> {
    model
        .nodes_in_order()
        .iter()
        .filter_map(|id| match model.node(id).map(|n| &n.kind) {
            Some(ModelNodeKind::MotionResponse(response)) => response.output_param.clone(),
            _ => None,
        })
        .filter_map(|param| {
            let range = model.param(&param)?;
            let far = if range.max - range.default >= range.default - range.min {
                range.max
            } else {
                range.min
            };
            Some((param, far))
        })
        .collect()
}

/// The rest box of the vertices the `posed` puppets carry at least `share`
/// of the farthest any goes: for the head controls, the head and what is
/// drawn on and around it.
fn moved(
    model: &Model,
    rest: &EvaluatedGeometry,
    parts: &[NodeId],
    posed: impl IntoIterator<Item = Puppet>,
    share: f32,
) -> Option<Bounds2> {
    let at_rest: Vec<Vec<Vec2>> = parts.iter().map(|id| points_of(rest, id)).collect();
    let mut moved: Vec<Vec<f32>> = at_rest.iter().map(|p| vec![0.0; p.len()]).collect();
    for posed in posed {
        let Ok(geometry) = EvaluatedGeometry::new(model, &posed) else {
            continue;
        };
        for ((id, rest), moved) in parts.iter().zip(&at_rest).zip(&mut moved) {
            for ((a, b), m) in rest.iter().zip(points_of(&geometry, id)).zip(moved) {
                let d = a.distance(b);
                if d.is_finite() && d > *m {
                    *m = d;
                }
            }
        }
    }
    let farthest = moved.iter().flatten().fold(0.0_f32, |a, &b| a.max(b));
    if farthest <= 0.0 {
        return None;
    }
    bounds_of(
        at_rest
            .iter()
            .flatten()
            .zip(moved.iter().flatten())
            .filter(|(_, m)| **m >= share * farthest)
            .map(|(p, _)| *p),
    )
}

/// `subject` grown to hold what lies in it at rest wherever `poses` take
/// it.
fn swept(
    model: &Model,
    humanoid: Option<&Humanoid>,
    rest: &EvaluatedGeometry,
    parts: &[NodeId],
    subject: Bounds2,
    poses: &[Vec<(&str, f32)>],
) -> Bounds2 {
    let Some(humanoid) = humanoid else {
        return subject;
    };
    let inside = |p: &Vec2| {
        p.x >= subject.min.x && p.x <= subject.max.x && p.y >= subject.min.y && p.y <= subject.max.y
    };
    let held: Vec<Vec<bool>> = parts
        .iter()
        .map(|id| points_of(rest, id).iter().map(inside).collect())
        .collect();
    let mut bounds = subject;
    for pose in poses {
        let posed = posed(model, Some(humanoid), pose);
        let Ok(geometry) = EvaluatedGeometry::new(model, &posed) else {
            continue;
        };
        let points = parts.iter().zip(&held).flat_map(|(id, held)| {
            points_of(&geometry, id)
                .into_iter()
                .zip(held.clone())
                .filter_map(|(p, held)| held.then_some(p))
        });
        if let Some(moved) = bounds_of(points) {
            bounds = bounds.union(moved);
        }
    }
    bounds
}

/// The top of the figure, a head's height down, as wide as what is drawn
/// there.
fn crown(points: &[Vec2], full_body: Bounds2) -> Bounds2 {
    let height = (full_body.max.y - full_body.min.y) * HEAD_SHARE;
    let top = full_body.max.y;
    let bottom = top - height;
    let across = bounds_of(points.iter().copied().filter(|p| p.y >= bottom)).unwrap_or(full_body);
    Bounds2 {
        min: Vec2::new(across.min.x, bottom),
        max: Vec2::new(across.max.x, top),
    }
}

/// From the head's top down `heads` head heights, no lower than the full
/// body, as wide as the head and what is drawn in that band.
fn band(points: &[Vec2], head: Bounds2, heads: f32, full_body: Bounds2) -> Bounds2 {
    let top = head.max.y;
    let bottom = (top - heads * (head.max.y - head.min.y)).max(full_body.min.y);
    let across = bounds_of(
        points
            .iter()
            .copied()
            .filter(|p| p.y >= bottom && p.y <= top),
    )
    .map_or(head, |b| b.union(head));
    Bounds2 {
        min: Vec2::new(across.min.x, bottom.min(head.min.y)),
        max: Vec2::new(across.max.x, top),
    }
}

/// The share of a feature's box it is grown by on each side, so the art
/// round what its controls move is judged with it.
#[cfg(not(target_arch = "wasm32"))]
const FEATURE_ROOM: f32 = 1.3;

/// Where the eyes, brows and mouth lie at rest, each the art its controls
/// carry when posed to their ends, and the face round all three. A feature
/// whose controls the model maps none of, or that move nothing, is left out.
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn features(model: &Model) -> Vec<(&'static str, Bounds2)> {
    let Ok(humanoid) = model.extension::<Humanoid>() else {
        return Vec::new();
    };
    let rest = still(model, Some(humanoid), &ControlValues::new());
    let Ok(geometry) = EvaluatedGeometry::new(model, &rest) else {
        return Vec::new();
    };
    let parts = parts(model);
    let mut found = Vec::new();
    for (name, prefixes) in [
        (
            "eyes",
            &[
                "eye_left_open",
                "eye_right_open",
                "eye_left_gaze",
                "eye_right_gaze",
            ][..],
        ),
        ("brows", &["brow_"][..]),
        ("mouth", &["mouth_", "lip_", "teeth_", "tongue_"][..]),
    ] {
        let poses: Vec<Puppet> = humanoid
            .mappings()
            .filter(|(control, _)| prefixes.iter().any(|p| control.starts_with(p)))
            .flat_map(|(control, _)| {
                [-1.0, 1.0].map(|value| posed(model, Some(humanoid), &[(control, value)]))
            })
            .collect();
        if poses.is_empty() {
            continue;
        }
        if let Some(moved) = moved(model, &geometry, &parts, poses, CARRIED) {
            found.push((name, grown(moved, FEATURE_ROOM)));
        }
    }
    let face = found.iter().map(|(_, b)| *b).reduce(Bounds2::union);
    if let Some(face) = face {
        found.insert(0, ("face", grown(face, FEATURE_ROOM)));
    }
    found
}
