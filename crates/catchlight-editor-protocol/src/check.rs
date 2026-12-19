//! What the checks an agent runs on its own work find: the rest pose
//! against the drawing, gaps and tears at the joins over every frame, and
//! unsteady motion. Each check answers with a level, its numbers and the
//! problems it found with where they are; [`Command::CheckAll`] keeps what
//! it found beside a version, for the round card.

use serde::{Deserialize, Serialize};

use crate::*;

/// How a check, or one problem it found, came out; the worst last.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CheckLevel {
    Pass,
    Warn,
    Fail,
}

/// What a check played or posed the model through.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CheckSource {
    /// A review clip, at the revision played.
    Clip { clip: u64, revision: u64 },
    /// One of the model's animations.
    Animation { name: String },
    /// The standard poses, each held still: every control the model maps
    /// at its ends and halfway, the head turned and nodded together, a
    /// blink, the mouth open; every param at its ends when it maps none.
    Poses,
}

/// What sort of problem a check found.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CheckProblemKind {
    /// The rest pose's paint differs from the drawing.
    Differs,
    /// Background showing through inside the figure where the drawing had
    /// paint.
    Gap,
    /// A part's outline split from its neighbour's at a join they shared
    /// at rest, with background between them.
    Tear,
    /// A piece of paint cut off from the figure it joined at rest.
    Detached,
    /// A part shaking back and forth from one frame to the next.
    Jitter,
    /// A motion response still moving long after its clip holds still.
    Unsettled,
    /// A part moving much further in one frame than in those around it.
    Jump,
}

/// One problem a check found, and where it is.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CheckProblem {
    pub kind: CheckProblemKind,
    pub level: CheckLevel,
    /// One plain line, such as `tear between "thigh-l" and "thigh-r", 40
    /// long, 2 wide`.
    pub line: String,
    /// What showed it; absent for the rest pose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CheckSource>,
    /// Seconds from the clip's start to the frame it is worst in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f32>,
    /// The first and last times it shows at, when it shows at more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[f32; 2]>,
    /// The standard pose it is worst in, as a preview takes controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<LiveInput>,
    /// The same pose's params, for a model that maps no controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<ParamPose>,
    /// The parts it is about, the main one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<NodeId>,
    /// A box round it at that frame, in world units with Y up.
    pub min: [f32; 2],
    pub max: [f32; 2],
    /// How much: differing pixels at the drawing's size; square world units
    /// of a gap, tear or detached piece; world units a part shook, kept
    /// moving or jumped.
    pub size: f32,
}

/// One clip, animation or the standard poses a check went over.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CheckedRun {
    pub source: CheckSource,
    /// Frames, or poses, looked at.
    pub frames: u32,
}

/// What the rest pose was held against.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum RestReference {
    /// The character job's current drawing.
    Drawing,
    /// The image sent with the check.
    Image,
}

/// [`Command::CheckRest`]: the rest pose, every param at its default and
/// motion responses still, drawn at the drawing's size against it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RestCheck {
    /// Pass at 1 % or less, warn to 3 %, fail above.
    pub level: CheckLevel,
    pub against: RestReference,
    /// Percent of the character's pixels whose colour on white differs from
    /// the drawing's by more than 32 of 255 in a channel, and from every
    /// drawing pixel within 1 px: the benchmark's rest number.
    pub differs: f32,
    /// The same without the 1 px allowance.
    pub differs_unshifted: f32,
    /// Pixels the drawing paints or the rest pose draws.
    pub character_pixels: u64,
    /// Of those, the ones `differs` counts.
    pub differing_pixels: u64,
    /// Pixels per world unit the rest pose was drawn at.
    pub scale: f32,
    /// The differing pixels grouped by the part that draws them, most first.
    pub problems: Vec<CheckProblem>,
    /// The face, and its eyes, brows and mouth, each judged alone, so a
    /// redrawn feature cannot hide in a small share of the whole body.
    /// Absent for a model that maps none of their controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RestRegion>,
}

/// One region of the rest pose against the drawing, as [`RestCheck`]
/// counts the whole.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RestRegion {
    /// `face`, `eyes`, `brows` or `mouth`.
    pub name: String,
    pub level: CheckLevel,
    /// Percent of the region's character pixels that differ after the 1 px
    /// allowance.
    pub differs: f32,
    pub character_pixels: u64,
    pub differing_pixels: u64,
    /// Its box, in world units with Y up.
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// [`Command::CheckSeams`]: gaps, tears and detached pieces over every
/// frame of a clip, or over the standard poses.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SeamsCheck {
    /// Fail when a problem shows at the size a person sees the character.
    pub level: CheckLevel,
    pub gaps: u32,
    pub tears: u32,
    pub detached: u32,
    pub runs: Vec<CheckedRun>,
    /// Pixels per world unit the frames were drawn at.
    pub scale: f32,
    /// Each found once, at the frame it is worst in, the worst first.
    pub problems: Vec<CheckProblem>,
}

/// [`Command::CheckMotion`]: unsteadiness over a clip, played on to rest.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MotionCheck {
    pub level: CheckLevel,
    pub jitters: u32,
    pub unsettled: u32,
    pub jumps: u32,
    pub runs: Vec<CheckedRun>,
    /// The worst first.
    pub problems: Vec<CheckProblem>,
}

/// What [`Command::CheckAll`] found, as it keeps it beside a version.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CheckRun {
    /// The version checked; absent for the live model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// The session's revision when the live model was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
    /// Milliseconds since the Unix epoch; 0 where the editor has no clock.
    pub time: u64,
    /// The worst of the checks'.
    pub level: CheckLevel,
    /// One line for a person, such as `rest 1.0 %, seams 0, motion 1 warn`.
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<RestCheck>,
    /// Why there is no rest check, such as a model with no drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_skipped: Option<String>,
    pub seams: SeamsCheck,
    /// Absent when no clip was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionCheck>,
    /// Why there is no motion check, such as a version with no review
    /// clips written for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_skipped: Option<String>,
    /// The version whose review clips were played, when the version
    /// checked has none written for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clips_from: Option<u64>,
}

/// One cell of a check's review sheet: a problem's frame, drawn round its
/// box, which is marked.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CheckSheetCell {
    /// Which of the reply's problems, in the order they are listed; for
    /// [`Command::CheckAll`], counted through rest, seams and motion in turn.
    pub problem: u32,
    /// Its top-left corner in the PNG, in pixels.
    pub x: u32,
    pub y: u32,
    pub size: [u32; 2],
    /// What it was drawn through.
    pub camera: Camera,
}
