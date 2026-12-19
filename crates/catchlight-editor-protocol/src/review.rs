//! Review threads, saved versions and shared presence.

use serde::{Deserialize, Serialize};

use crate::*;

/// Ephemeral shared view state, kept off the model path: never an edit, never
/// saved.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Presence {
    #[serde(default)]
    pub pose: Vec<ParamPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<Camera>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<NodeId>,
    /// The agent that published it; absent when a person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<ReviewIdentity>,
}

/// What a review thread is about. Anything with an Id can be one; `model` is
/// a remark on the whole character.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ReviewTarget {
    Model,
    Node { node: NodeId },
    Param { param: ParamId },
    Texture { texture: TexId },
    Slot { node: NodeId, slot: SlotId },
}

/// Who wrote a comment. Declared by the client, not verified: every client of
/// a local editor is already trusted with the model.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "role", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ReviewAuthor {
    /// Both as the host knows the person, if it does.
    Human {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Agent {
        id: String,
        name: String,
    },
}

/// An agent: `id` is stable for as long as it works (one harness session),
/// and is what claims, presence and retry keys go by; `name` is only shown.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewIdentity {
    pub id: String,
    pub name: String,
}

/// A thread another agent holds.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewHeld {
    pub thread: ThreadId,
    pub holder: ReviewIdentity,
}

/// How far a human comment has travelled toward the agent. An agent's own
/// comment is always `delivered`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ReviewDelivery {
    /// Written, and held until the human sends the review.
    Unsent,
    /// Handed over; no agent has taken it yet.
    Sent,
    Delivered,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ThreadStatus {
    Open,
    Resolved,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewComment {
    /// Unique within the session, across threads.
    pub comment: u64,
    pub author: ReviewAuthor,
    pub body: String,
    pub delivery: ReviewDelivery,
    /// The session revision the author was looking at.
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ReviewImage>,
    /// The saved version the comment points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// Where in a review clip, through which camera and at what spot the
    /// author was looking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<ReviewPlace>,
    /// Versions an agent offers to pick from, which make the comment a
    /// question. The person picks with a reply pointing at one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<u64>,
}

/// Where a comment was made, beyond the pose its thread opened at. Each part
/// is optional.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moment: Option<ClipMoment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<Camera>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<ReviewSpot>,
    /// Parts the comment is about, front to back, when no spot names what
    /// lies under it: on a span, say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<NodeId>,
    /// A saved version to show beside the comment's own: "Show" compares
    /// it, as A, with the comment's version, or with Live when it has none,
    /// as B.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<u64>,
    /// The shape the person dragged the art into there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nudge: Option<ReviewNudge>,
}

/// "Like this": the shape the person dragged the art into at a comment's
/// moment, or at its thread's pose with no moment, held as scratch and
/// never committed. Each node is moved from where that frame of the
/// comment's version, or its revision, drew it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewNudge {
    /// In the order the person first moved each.
    pub nodes: Vec<NudgedNode>,
}

/// One node of a [`ReviewNudge`]: its vertices moved, its transform
/// changed, or both.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct NudgedNode {
    pub node: NodeId,
    /// One `[x, y]` per vertex of the part's mesh, in the part's own frame
    /// (its mesh's units and axes, as a deform binding's offsets are),
    /// added to where the frame drew each vertex. Empty when only the
    /// transform changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offsets: Vec<[f32; 2]>,
    /// Added to the node's posed translation, in its parent's frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate: Option<[f32; 2]>,
    /// Radians, counter-clockwise, added to its posed rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<f32>,
    /// Multiplies its posed scale on each axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 2]>,
    /// The nearest mesh group above the node, set by the editor when the
    /// comment is kept. The group warps the node after the nudge, so
    /// `offsets` and `translate` redraw the nudge exactly as the node's own
    /// deform and transform at that moment, but are approximate as
    /// distances on screen, in the group's frame, or at another pose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_under: Option<NodeId>,
}

/// The PNG a [`Command::ReviewNudgeRender`] answers with: the frame without
/// the nudge at the left and with it at the right, side by side.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct NudgeRenderInfo {
    pub width: u32,
    pub height: u32,
    /// Each frame's size in pixels; the nudged frame starts `cell[0]`
    /// pixels and a gap to the right.
    pub cell: [u32; 2],
    /// What both were drawn through.
    pub camera: Camera,
    /// The comment whose nudge it drew.
    pub comment: u64,
    /// Nodes the nudge names that the drawn model lacks, or whose mesh no
    /// longer has as many vertices as its offsets; they are drawn unmoved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<NodeId>,
}

/// A moment of a review clip, or with `to` the span from it to a later one.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClipMoment {
    pub clip: u64,
    /// The clip's revision the author watched.
    pub revision: u64,
    /// Seconds from the clip's start.
    pub from: f32,
    /// Seconds from the clip's start, after `from`; set for a span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f32>,
}

/// A point or a box on the frame, in world units with Y up; a point has
/// `min` equal to `max`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewSpot {
    pub min: [f32; 2],
    pub max: [f32; 2],
    /// The parts under it, front to back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<NodeId>,
}

/// An image on a review comment; its bytes come from
/// [`Command::ReviewImageGet`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewImage {
    /// Unique within the session.
    pub image: u64,
    /// `image/png`, `image/jpeg` or `image/webp`, read from the bytes.
    pub media_type: String,
    pub byte_length: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewThread {
    pub thread: ThreadId,
    pub target: ReviewTarget,
    /// The model no longer holds what the thread is about.
    pub target_missing: bool,
    pub status: ThreadStatus,
    /// The pose the thread was opened at.
    pub pose: Vec<ParamPose>,
    /// Never empty; the first is the opening comment.
    pub comments: Vec<ReviewComment>,
    /// The agent whose claim on the thread is live: it is working on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<ReviewIdentity>,
}

/// An agent recently heard from on this session's review.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewAgent {
    pub id: String,
    pub name: String,
    /// It polled recently enough to be waiting for comments now.
    pub listening: bool,
    /// One line on what it is doing, as it last said; gone once it stops
    /// listening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
}

/// A session's review threads: shared, kept off the model path like
/// [`Presence`] — never an edit, never undone, never in the model file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Review {
    /// Oldest first.
    pub threads: Vec<ReviewThread>,
    /// Every agent recently heard from, most recent last.
    #[serde(default)]
    pub agents: Vec<ReviewAgent>,
    #[serde(default)]
    pub kept: Kept,
    /// Why, when `kept` is `unreadable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_problem: Option<String>,
}

/// How long what the editor keeps with a model, its review or its
/// versions, outlives the session. Both are kept in the model's project.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Kept {
    /// Kept in the project with the model: it is there when the project is
    /// next opened.
    Stored,
    /// The session is in no project it can write; it is kept once the
    /// session is saved to one, and until then lasts until it closes.
    #[default]
    Unsaved,
    /// What was kept earlier could not be read. It is left as it was and
    /// what is written now lasts until the session closes.
    Unreadable,
}

/// A snapshot of a session's model, kept beside it. Not a revision: a
/// revision counts the session's edits and is gone when it closes, while a
/// version is numbered per model and outlives the session as its review does.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VersionInfo {
    /// 1, 2, 3… within the model; never reused.
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub author: ReviewAuthor,
    /// Milliseconds since the Unix epoch; 0 where the editor has no clock.
    pub time: u64,
    /// The session revision it was saved at.
    pub rev: u64,
    pub byte_length: u64,
    /// Lowercase hex of the `.clm` bytes' SHA-256.
    pub sha256: String,
    /// Saved by the editor on its own rather than by someone, such as the
    /// model as it was before a re-rig: not a round, so the round strip and
    /// `version list` leave it out unless asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
}

/// One of a session's models, for [`Command::ModelDiff`].
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(tag = "at", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ModelAt {
    /// The model as it is now.
    Live,
    /// A saved version.
    Version { version: u64 },
    /// A history entry the session still keeps, by any revision it went
    /// live at.
    Revision { revision: u64 },
}

/// What sort of item a [`ModelChange`] is about.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ModelItemKind {
    Node,
    /// A meshed node's mesh, under the node's Id.
    Mesh,
    /// A motion response node.
    MotionResponse,
    Param,
    Texture,
    /// Keyed by its params, its node and its target.
    Binding,
    /// Keyed by the two parts it joins.
    Weld,
    /// A clip the model carries.
    Animation,
    Expression,
    Viseme,
    /// Any extension's value, those read as animations or expressions too.
    Extension,
    /// A tuning control of the session's Project.
    Tuning,
    /// The models differ in a way no item names.
    Model,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ModelChangeKind {
    Added,
    Removed,
    Changed,
    /// The items of this kind both models hold are in another order.
    Reordered,
}

/// One item that differs between two models.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelChange {
    pub kind: ModelItemKind,
    /// Its Id or key, or a clip's, expression's or viseme's name;
    /// absent for a reorder and for `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub change: ModelChangeKind,
    /// Every field of an added or removed item; the fields that differ of
    /// a changed one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldChange>,
}

/// A field's value as text, before and after. Large arrays and bytes read
/// as a count and a digest for display only.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FieldChange {
    pub field: String,
    /// Absent where the `from` model has no such field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Absent where the `to` model has no such field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// What a read-only session opened by [`Command::VersionOpen`] shows.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VersionViewing {
    /// The session whose version it is.
    pub session: SessionId,
    pub version: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Camera {
    pub center: [f32; 2],
    pub height: f32,
}

/// A short performance an agent writes to show its work: an animation's
/// lanes played once from start to end on the character, with an optional
/// sound, heard through lip sync, and an optional moving camera. Kept with
/// the review like its threads: never an edit, never in the model file, and
/// not carried into a fork.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewClip {
    /// Unique within the session; never reused.
    pub clip: u64,
    pub title: String,
    /// 1 when written, and one more for each put that replaces it.
    pub revision: u64,
    /// Seconds per frame.
    pub timestep: f32,
    /// In frames.
    pub length: u32,
    pub lanes: Vec<ClipLane>,
    /// In frame order. Empty leaves the camera to whoever plays the clip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<CameraKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<ReviewSound>,
    pub author: ReviewAuthor,
    /// The version it was written for: a round's clips share it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// What to look at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The clip it plays again, for its own version, as a replay wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replays: Option<ClipReplay>,
    /// What the clip library calls it, such as `head` or `use`, kept by
    /// its replays and by a put that replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The clip and revision a replay plays again. Comments made at its moments
/// still name it, so the two show side by side.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClipReplay {
    pub clip: u64,
    pub revision: u64,
}

/// A review clip as [`Command::ReviewClipList`] lists it: what each lane
/// drives, not its keyframes.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewClipInfo {
    pub clip: u64,
    pub title: String,
    pub revision: u64,
    pub timestep: f32,
    pub length: u32,
    pub lanes: Vec<LaneInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<CameraKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<ReviewSound>,
    pub author: ReviewAuthor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replays: Option<ClipReplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Which clips of the clip library a [`Command::ReviewClipMake`] writes.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ClipRecipe {
    /// The standard clips, or those of them named, in their order. Each
    /// plays only the controls, expressions and visemes the model has, to
    /// the extremes its control mappings move, through a camera framed on
    /// the model's zones and landmarks.
    Standard {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        only: Vec<StandardClip>,
    },
    /// Talking to the attachment `sound`, a WAV file: its visemes are read
    /// from the sound by lip sync and written as lanes, the clip carries the
    /// sound, and the face blinks and breathes. `text` is what is said.
    Talk {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expressions: Vec<ExpressionCue>,
    },
    /// A template of the character at its use, for the agent to edit:
    /// talking (to the attachment `sound` when there is one), idling,
    /// glancing and an expression or two, waist up. One template for every
    /// character; the agent edits it to the brief.
    Use {
        /// The length; without a sound, the use's own, and with one, the
        /// sound's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seconds: Option<f32>,
    },
    /// A person's motion in the attachment `video`, a short reference video:
    /// each frame's face is tracked as Stage tracks a camera, and written
    /// as lanes on the controls the model has, the face's and head's with
    /// `face`, the body's with `body`. With `sound`, the clip carries the
    /// video's sound, and the visemes lip sync hears in it are written over
    /// the tracked mouth.
    Video {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Seconds into the video the clip starts at; its start when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<f32>,
        /// Seconds into the video the clip ends at; its end when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<f32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        face: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        body: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sound: bool,
    },
    /// Each clip in `clips`, with `commented` each clip the person
    /// commented on in an open thread, and with `all` every clip written
    /// for the newest version before this one, put again for the version
    /// naming the clip it replays, its camera framed again on the same
    /// subject of the new version's model. A clip already written for the
    /// version, or already replayed for it, is skipped.
    Replay {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        clips: Vec<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        commented: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
}

/// One clip of the standard set, written once on the standard controls so
/// it plays on any mapped character.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum StandardClip {
    /// The rest pose held, the full body and then the face.
    Rest,
    /// Head turn, nod and tilt, each to both extremes.
    Head,
    /// Looking around, blinks, winks, wide and squinting eyes, brow travel.
    Eyes,
    /// A spoken sentence, then each viseme held.
    Visemes,
    /// Each expression in turn.
    Expressions,
    /// Torso, arms and legs to their extremes, arms raised and crossed.
    Body,
    /// Hair and clothes: quick steps that set the motion responses going,
    /// each left to settle.
    Motion,
    /// The model's `idle` animation, or a breathing, blinking idle.
    Idle,
}

impl StandardClip {
    pub const ALL: [Self; 8] = [
        Self::Rest,
        Self::Head,
        Self::Eyes,
        Self::Visemes,
        Self::Expressions,
        Self::Body,
        Self::Motion,
        Self::Idle,
    ];

    /// The name it is asked for by.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Head => "head",
            Self::Eyes => "eyes",
            Self::Visemes => "visemes",
            Self::Expressions => "expressions",
            Self::Body => "body",
            Self::Motion => "motion",
            Self::Idle => "idle",
        }
    }
}

/// An expression faded in at `from` and out at `to`, in seconds from the
/// clip's start; to the clip's end without `to`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ExpressionCue {
    pub name: String,
    pub from: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f32>,
    /// 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f32>,
}

/// A clip a [`Command::ReviewClipMake`] wrote, found it had written, or
/// with `dry_run` would write.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MadeClip {
    /// What the recipe calls it: a standard clip's name, `talk`, the use,
    /// `video` or `replay`.
    pub name: String,
    /// Absent when only listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// False when the same clip was already written for the version.
    pub wrote: bool,
    pub title: String,
    pub timestep: f32,
    /// In frames.
    pub length: u32,
    pub lanes: Vec<LaneInfo>,
    pub camera: Vec<CameraKey>,
    /// The size in pixels of a review sheet's cell its camera fills: as
    /// tall as what it frames and as wide, never wider than square.
    pub cell: [u32; 2],
    pub sound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The moments worth a frame of a review sheet, such as each extreme
    /// held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<ClipMark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replays: Option<ClipReplay>,
    /// The open threads whose person's comments name the replayed clip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadId>,
    /// For a clip made from a video, the share of its frames, 0 to 1, a
    /// face was tracked in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked: Option<f32>,
}

/// A moment of a made clip and what it holds there, such as
/// `shoulder_left_swing -1`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClipMark {
    /// Seconds from the clip's start.
    pub time: f32,
    pub label: String,
}

/// A clip a recipe names that was not written, and why: the model lacks
/// what it plays, or it was already replayed.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SkippedClip {
    pub name: String,
    pub why: String,
}

/// Where a review clip's camera looks at `frame`. Between keys the centre
/// and height move linearly; before the first and after the last they hold.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CameraKey {
    pub frame: u32,
    pub center: [f32; 2],
    pub height: f32,
}

/// Where `keys`, in frame order, put the camera at the fractional `frame`;
/// `None` with no keys.
#[must_use]
pub fn camera_at(keys: &[CameraKey], frame: f32) -> Option<Camera> {
    let last = keys.len().checked_sub(1)?;
    let after = keys.partition_point(|k| k.frame as f32 <= frame);
    let a = &keys[after.saturating_sub(1).min(last)];
    let b = &keys[after.min(last)];
    let t = if b.frame > a.frame {
        (frame - a.frame as f32) / (b.frame - a.frame) as f32
    } else {
        0.0
    };
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Some(Camera {
        center: [mix(a.center[0], b.center[0]), mix(a.center[1], b.center[1])],
        height: mix(a.height, b.height),
    })
}

/// A review clip's sound: a WAV file kept with the review, read from
/// [`Command::ReviewClipSoundGet`].
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewSound {
    pub byte_length: u32,
    pub sample_rate: u32,
    pub channels: u16,
    /// Seconds.
    pub duration: f32,
}

/// The frames a [`Command::ClipRender`] draws: one, or several as a review
/// sheet. Times are seconds from the clip's start, each drawn at the frame
/// nearest it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ClipFrames {
    At {
        time: f32,
    },
    /// In reading order.
    Times {
        times: Vec<f32>,
    },
    /// `count` frames spread evenly over the span, both ends included; the
    /// whole clip when an end is absent.
    Span {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<f32>,
        count: u32,
    },
}

/// The PNG a [`Command::ClipRender`] answers with: its frames in a grid,
/// left to right and then down, with nothing written on them unless
/// `labels` was asked for.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClipRenderInfo {
    pub width: u32,
    pub height: u32,
    pub columns: u32,
    /// Each frame's size in pixels.
    pub cell: [u32; 2],
    /// The review clip's revision drawn; absent for an animation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The zone every frame was framed on: the one asked for, or `head`
    /// for a clip that moves only the face through a wider camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    /// In reading order: with `beside`, the first row's and then the
    /// other version's.
    pub cells: Vec<SheetCell>,
    /// The version drawn in the second row, beside the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<u64>,
    /// The saved version drawn, or in the first row beside another;
    /// absent for the live model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
}

/// One frame of a review sheet.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SheetCell {
    /// Seconds from the clip's start: the frame's own time.
    pub time: f32,
    pub frame: u32,
    /// What it was drawn through: a spot on it is in these world units,
    /// and a closer camera can be passed back to look again.
    pub camera: Camera,
    /// Its top-left corner in the PNG, in pixels.
    pub x: u32,
    pub y: u32,
    /// The saved version it draws, on a sheet beside another version;
    /// absent for the model the render was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
}

/// What a [`Command::Preview`] poses and how it draws it, as
/// `catchlight-cli render` takes the same.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PreviewOptions {
    #[serde(default)]
    pub pose: Vec<ParamPose>,
    /// Humanoid controls the model maps, each in its control's range,
    /// applied over `pose` through the mappings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<LiveInput>,
    /// Weights, 0..1, of the model's expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expressions: Vec<LiveInput>,
    /// Weights, 0..1, of the model's visemes, which apply over the
    /// expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visemes: Vec<LiveInput>,
    /// Draw only these parts; masks still clip them. Without `camera` or
    /// `focus`, the frame fits what they draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<Vec<NodeId>>,
    /// Opaque white when absent, or transparent with `keep`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<PreviewBackground>,
    /// In pixels; 512 by 512 when absent.
    #[serde(default)]
    pub size: Option<[u32; 2]>,
    #[serde(default)]
    pub camera: Option<Camera>,
    /// Draw this saved version's model rather than the live one. Not for a
    /// tuning preview, which draws the live model tuned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// Frame on what this humanoid zone (`head`, `full_body` or an
    /// author's own key) draws in the pose asked for; not with `camera`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    /// Multiplies the pixels per world unit, and the picture's size with
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    /// Draw three labelled panels left to right: this, the model, and
    /// where the two differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<Beside>,
    /// With `beside`: draw one tile of the framed area cut into a grid, at
    /// a scale where one drawing pixel is at least one output pixel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile: Option<PreviewTile>,
    /// One labelled sheet, a cell per pose, each set over the options' own
    /// pose; not with `beside`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poses: Vec<PreviewPose>,
    /// Cells per row of a pose sheet; about square when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u32>,
}

/// What a beside preview holds the model against.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Beside {
    /// The character job's drawing, placed as `check_rest` places it.
    Drawing,
    /// A saved version of the model, drawn the same way.
    Version { version: u64 },
}

/// One tile of a beside preview's framed area.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PreviewTile {
    /// Columns and rows the framed area is cut into.
    pub grid: [u32; 2],
    /// Its column and row, from the top left, counted from 0.
    pub at: [u32; 2],
}

/// One cell of a pose sheet: inputs set over the preview's own, in the
/// order given, which its label keeps.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PreviewPose {
    pub inputs: Vec<PoseInput>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PoseInput {
    pub kind: PoseInputKind,
    pub name: String,
    pub value: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum PoseInputKind {
    Param,
    Control,
    Expression,
    Viseme,
}

impl PoseInputKind {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Param => "param",
            Self::Control => "control",
            Self::Expression => "expression",
            Self::Viseme => "viseme",
        }
    }
}

impl PreviewPose {
    /// `kind:name=value,…`, as the CLI's `--pose` takes it.
    #[must_use]
    pub fn label(&self) -> String {
        self.inputs
            .iter()
            .map(|i| format!("{}:{}={}", i.kind.word(), i.name, i.value))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// A live input by name: a control's value, or an expression's or viseme's
/// weight.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LiveInput {
    pub name: String,
    pub value: f32,
}

/// A straight-alpha colour, each component sRGB in 0..1.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PreviewBackground {
    pub srgb: [f32; 3],
    pub alpha: f32,
}
