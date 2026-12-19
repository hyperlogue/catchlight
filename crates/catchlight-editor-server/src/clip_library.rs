//! The clip library: review clips made from what a model has rather than
//! written keyframe by keyframe, so one recipe plays on any mapped
//! character. A made clip is a function of the model and the recipe alone.

mod frames;
mod score;
mod standard;
mod talk;
#[cfg(test)]
pub mod tests;
mod uses;
mod video;

use std::collections::BTreeMap;

use catchlight_core::{Model, ModelNodeKind};
use catchlight_editor_protocol::{CameraKey, ClipLane, ClipMark};
use catchlight_extension_animations::{Animations, Clip};
use catchlight_extension_expressions::{Expressions, Group};
use catchlight_extension_humanoid::{Humanoid, control};

pub use frames::{Frames, Poses, Shot};
// The checks, which judge the face by its features, are native only.
#[cfg(not(target_arch = "wasm32"))]
pub use frames::features;
pub use standard::standard;
pub use talk::talk;
pub use uses::made as use_clip;
#[cfg_attr(
    not(all(feature = "tracking", not(target_arch = "wasm32"))),
    expect(unused_imports, reason = "only the tracker follows a video yet")
)]
pub use video::{Parts, Seen, Span, video};

/// Frames a second of every clip the library writes: the fixed clock a
/// review clip is seeked on.
const RATE: f32 = 60.0;
/// A review sheet's cell when nothing says better, in pixels.
const SQUARE: [u32; 2] = [768, 768];
/// The most a note says, as a review clip keeps it.
const MAX_NOTE_BYTES: usize = 280;

/// A clip made, not yet put.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// What the recipe calls it.
    pub name: String,
    pub title: String,
    /// Seconds per frame.
    pub timestep: f32,
    /// In frames.
    pub length: u32,
    pub lanes: Vec<ClipLane>,
    pub camera: Vec<CameraKey>,
    /// The pixels of a review sheet's cell its camera fills.
    pub cell: [u32; 2],
    pub note: Option<String>,
    pub marks: Vec<ClipMark>,
}

/// Which ways a control moves its param from neutral: a side its mapping
/// leaves where 0 has it plays nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sides {
    low: bool,
    high: bool,
}

/// What a model offers a clip: the controls it maps and the ways each
/// moves, its expressions and visemes, whether anything of it responds to
/// motion, its own idle, and where its camera subjects lie at rest.
#[derive(Debug, Clone)]
pub struct Cast {
    controls: BTreeMap<String, Sides>,
    expressions: Vec<String>,
    visemes: Vec<String>,
    responses: bool,
    idle: Option<Clip>,
    frames: Option<Frames>,
}

impl Cast {
    #[must_use]
    pub fn of(model: &Model) -> Self {
        let humanoid = model.extension::<Humanoid>().ok();
        let controls: BTreeMap<String, Sides> = humanoid.map_or_default(|h| {
            h.mappings()
                .filter_map(|(name, mapping)| {
                    let param = model.param(&mapping.param)?;
                    let (lo, hi) = (param.min.min(param.max), param.max.max(param.min));
                    let [low, mid, high] = mapping.stops.map(|v| v.clamp(lo, hi));
                    let one_sided = control(name).is_some_and(|c| c.one_sided);
                    let sides = Sides {
                        low: !one_sided && low != mid,
                        high: high != mid,
                    };
                    (sides.low || sides.high).then(|| (name.to_owned(), sides))
                })
                .collect()
        });
        let names = |group: Group| -> Vec<String> {
            model
                .extension::<Expressions>()
                .map_or_default(|e| e.names(group).map(str::to_owned).collect())
        };
        let responses = model.nodes_in_order().iter().any(|id| {
            matches!(
                model.node(id).map(|n| &n.kind),
                Some(ModelNodeKind::MotionResponse(_))
            )
        });
        let idle = model
            .extension::<Animations>()
            .ok()
            .and_then(|a| a.clip("idle"))
            .filter(|c| c.length > 1 && c.timestep > 0.0 && c.timestep.is_finite());
        let far = |names: &[&'static str]| -> Vec<(&'static str, f32)> {
            names
                .iter()
                .filter_map(|&name| {
                    let sides = controls.get(name)?;
                    Some((name, if sides.high { 1.0 } else { -1.0 }))
                })
                .collect()
        };
        let closed = ["eye_left_open", "eye_right_open"]
            .into_iter()
            .filter(|name| controls.get(*name).is_some_and(|s| s.low))
            .map(|name| (name, -1.0))
            .collect();
        let poses = Poses {
            head: far(&["head_yaw", "head_pitch"]),
            eyes: closed,
            mouth: far(&["mouth_open"]),
            motion: standard::motion_poses(),
            body: standard::body_poses(),
        };
        Self {
            frames: Frames::measure(model, &poses),
            controls,
            expressions: names(Group::Expression),
            visemes: names(Group::Viseme),
            responses,
            idle,
        }
    }

    /// Whether `value` moves `control` on this model: it is mapped, and
    /// moves that way from neutral.
    fn moves(&self, control: &str, value: f32) -> bool {
        self.controls.get(control).is_some_and(|sides| {
            if value < 0.0 {
                sides.low
            } else if value > 0.0 {
                sides.high
            } else {
                true
            }
        })
    }

    fn has_expression(&self, name: &str) -> bool {
        self.expressions.iter().any(|e| e == name)
    }

    fn has_viseme(&self, name: &str) -> bool {
        self.visemes.iter().any(|v| v == name)
    }

    /// A review sheet's cell that `shot` fills.
    fn cell(&self, shot: Shot) -> [u32; 2] {
        self.frames.map_or(SQUARE, |frames| frames.cell(shot))
    }

    /// `camera`, written for `old`'s model, framing on this one what it
    /// framed there: each key moved and scaled with the shot it is nearest.
    #[must_use]
    pub fn refit(&self, old: &Self, camera: &[CameraKey]) -> Vec<CameraKey> {
        let (Some(new), Some(old)) = (self.frames, old.frames) else {
            return camera.to_vec();
        };
        camera
            .iter()
            .map(|key| {
                let moved = new.refit(
                    &old,
                    catchlight_editor_protocol::Camera {
                        center: key.center,
                        height: key.height,
                    },
                );
                CameraKey {
                    frame: key.frame,
                    center: moved.center,
                    height: moved.height,
                }
            })
            .collect()
    }

    /// One camera key framing `shot`; none when the model draws nothing.
    fn camera(&self, shot: Shot) -> Vec<CameraKey> {
        self.frames.map_or_default(|frames| {
            let camera = frames.camera(shot);
            vec![CameraKey {
                frame: 0,
                center: camera.center,
                height: camera.height,
            }]
        })
    }
}

/// `text` cut to what a note holds, at a character's edge.
fn note(text: &str) -> String {
    let mut end = text.len().min(MAX_NOTE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim().to_owned()
}
