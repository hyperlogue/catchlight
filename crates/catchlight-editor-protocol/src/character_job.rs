//! A session's character job: its files, its units and its runs, its rig
//! settings and what it has spent.

use serde::{Deserialize, Serialize};

use crate::*;

/// One paid request a character job can run.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum JobUnit {
    /// The drawing's body layers, from Gemini.
    Body,
    /// The face's layers, from Gemini, and the layer set made from both.
    Face,
    MouthSheet,
    ClosedEyes,
    HeadGraph,
}

/// The rig settings, prompts and unit choices a job keeps. Each absent
/// field is left as it is.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blush: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_shadow: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clothing_shadows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tune_hair: Option<bool>,
    /// Every tuning value goes back to the rig's own before `tuning`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tuning_reset: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tuning: Vec<JobTuningValue>,
    /// Which service draws each picture; the split is always Gemini's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<JobServiceChoice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<JobPromptChoice>,
    /// The units a run of the whole job asks for, when they still lack
    /// their files; all five until set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Vec<JobUnit>>,
}

/// A tuning value in place of the rig's own; `None` is the rig's own again.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobTuningValue {
    pub key: String,
    #[serde(default)]
    pub value: Option<f64>,
}

/// The service a picture is drawn by; `None` is the default again: Gemini,
/// unless only `OpenAI` has a key.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobServiceChoice {
    pub unit: JobUnit,
    #[serde(default)]
    pub service: Option<ImageService>,
}

/// The prompt a unit is sent with; `None`, a blank one or the default is
/// the default again.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobPromptChoice {
    pub unit: JobUnit,
    #[serde(default)]
    pub prompt: Option<String>,
}

/// A session's character job, as [`Command::CharacterJobGet`] reads it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CharacterJobInfo {
    /// The session's title.
    pub name: String,
    /// Raised by every change to the job.
    pub revision: u64,
    /// The drawing, the current layer set's info and layers back to front,
    /// the head and the pictures.
    pub files: Vec<JobFileInfo>,
    /// Oldest first.
    pub layer_sets: Vec<JobLayerSetInfo>,
    /// In run order.
    pub units: Vec<JobUnitInfo>,
    /// What a run of the whole job asks for now.
    pub whole: JobPlanInfo,
    /// The session's latest run, going or ended, since the editor started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<JobRunInfo>,
    pub rig: JobRigInfo,
    /// Each service's model and where its key comes from; never the key.
    pub providers: Vec<JobProviderInfo>,
    pub spent: JobSpentInfo,
    /// Every paid reply, oldest first.
    pub responses: Vec<JobResponseInfo>,
    /// Who set each setting the job holds, as their requests said: the
    /// person or an agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_by: Vec<JobSettingBy>,
}

/// Who set one of a job's settings, while it holds other than the default.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobSettingBy {
    /// `blush`, `hair_shadow`, `clothing_shadows`, `tune_hair`, `units`,
    /// `service:<unit>`, `prompt:<unit>` or `tuning:<key>`.
    pub setting: String,
    pub by: ReviewAuthor,
}

/// Whether a file holds a version, and where its current one came from.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum JobFileState {
    /// Empty, and nothing can make it yet: it waits for a file.
    AwaitingFile,
    /// Empty, and a run can make it now.
    ReadyToGenerate,
    /// Its current version came from an image model.
    Generated,
    /// Its current version is a file the person or an agent gave.
    Given,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobFileInfo {
    /// `drawing`, `layers/info`, `layers/<tag>`, `head`, `mouth_sheet`,
    /// `closed_eyes` or `head_graph`.
    pub key: String,
    pub state: JobFileState,
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<u32>,
    /// The current version was made from what is no longer current.
    pub outdated: bool,
    /// Oldest first.
    pub versions: Vec<JobFileVersionInfo>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobFileVersionInfo {
    pub version: u32,
    /// Milliseconds since the Unix epoch.
    pub time: u64,
    pub origin: JobOrigin,
    pub outdated: bool,
}

/// Where a version or a layer set came from.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum JobOrigin {
    /// Made from these paid replies.
    Generated {
        service: ImageService,
        model: String,
        responses: Vec<u32>,
    },
    Given {
        file_name: String,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobLayerSetInfo {
    pub set: u32,
    /// Milliseconds since the Unix epoch.
    pub time: u64,
    pub origin: JobOrigin,
    /// Made from a drawing version that is no longer current.
    pub outdated: bool,
    pub current: bool,
    /// The canvas's width and height.
    pub size: [u32; 2],
}

/// How a unit goes in the session's latest run.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum JobUnitState {
    /// No run since the editor started asked for it.
    Idle,
    /// In the run, after the units it needs.
    Waiting,
    /// Asked for at `since`, milliseconds since the Unix epoch, `seconds`
    /// ago; one usually takes `expected` seconds.
    Running {
        since: u64,
        seconds: u64,
        expected: u64,
    },
    /// Its reply is kept, and so is whatever was made from it.
    Done { seconds: u64 },
    Failed {
        code: ErrorCode,
        message: String,
        /// The paid reply that is kept but could not be used.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept: Option<u32>,
    },
    /// Stopped before it started.
    Stopped,
    /// Not started, because a unit it needed failed.
    Skipped,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobUnitInfo {
    pub unit: JobUnit,
    /// The service it asks: the job's choice, else the default.
    pub service: ImageService,
    /// A run of the whole job asks for it, when its files are missing.
    pub included: bool,
    /// Why it cannot run now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// The files it makes.
    pub files: Vec<String>,
    pub state: JobUnitState,
    /// One request's rough price in US dollars, where it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
    /// How long one request usually takes.
    pub seconds: u64,
    /// The job's own prompt rather than the default.
    pub prompt_edited: bool,
    pub prompt: String,
    /// Its latest paid reply is kept but could not be used, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobPlannedUnit {
    pub unit: JobUnit,
    pub service: ImageService,
    /// One paid request; a face reply already paid for is only put
    /// together.
    pub paid: bool,
}

/// What a run asks for, in run order, and roughly what it costs.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobPlanInfo {
    pub units: Vec<JobPlannedUnit>,
    /// The paid requests.
    pub requests: u32,
    /// The rough price in US dollars of the requests whose price is known.
    pub usd: f64,
    /// Paid requests to a service whose price is not known.
    pub unpriced: u32,
    /// About how long it takes.
    pub seconds: u64,
    /// Why it cannot run now; `units` is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobRunUnitInfo {
    pub unit: JobUnit,
    pub service: ImageService,
    pub state: JobUnitState,
}

/// A run of a job's units, which goes on in the editor.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobRunInfo {
    /// Unique within the editor.
    pub run: u64,
    pub going: bool,
    /// Asked to stop: it stops before its next request.
    pub stopping: bool,
    /// When it started, in milliseconds since the Unix epoch.
    pub time: u64,
    /// In run order.
    pub units: Vec<JobRunUnitInfo>,
    /// Roughly how many seconds are left while it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds_left: Option<u64>,
    /// Why the run as a whole stopped, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobTuningInfo {
    pub key: String,
    /// In place of the rig's own, when the job sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    pub default: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    pub doc: String,
}

/// What the next rig is built with, and how the model stands to it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobRigInfo {
    pub options: RigOptions,
    /// Every tuning key, with the job's value where it sets one.
    pub tuning: Vec<JobTuningInfo>,
    /// What rigging still needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// When the model was last rigged, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rigged: Option<u64>,
    /// The model was rigged from files or settings no longer current.
    pub outdated: bool,
    /// The model holds changes the last rig did not make, which a rig now
    /// replaces; see [`ErrorCode::HandEdited`].
    pub hand_edited: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobProviderInfo {
    pub service: ImageService,
    pub model: String,
    pub key: ApiKeySource,
}

/// The paid requests the job has made, and roughly what they cost.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobSpentInfo {
    pub requests: u32,
    /// The rough price in US dollars of those whose price is known.
    pub usd: f64,
    /// Requests to a service whose price is not known.
    pub unpriced: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct JobResponseInfo {
    pub response: u32,
    /// Milliseconds since the Unix epoch.
    pub time: u64,
    pub unit: JobUnit,
    pub service: ImageService,
    pub model: String,
    /// How many images the reply holds.
    pub images: u32,
    /// Why it could not be used; it stays kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
    /// Sent with the job's own prompt rather than the default.
    pub prompt_edited: bool,
}

/// What a hand edit a re-rig met changed.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum HandEditKind {
    /// A node added by hand, with its subtree, bindings and masks.
    NodeAdded,
    NodeDeleted,
    DrawOrder,
    Tint,
    Opacity,
    Visibility,
    Masks,
    MotionResponse,
    /// Any other field `node set` takes, or the node's parent.
    NodeField,
    ParamDefault,
    ParamRange,
    BindingAdded,
    BindingRemoved,
    /// Its key positions, interpolation or scalar values.
    BindingRekeyed,
    DeformOffsets,
    Mesh,
    Animation,
    Control,
    Zone,
    Landmark,
    Expression,
    Viseme,
    Tuning,
    Texture,
    /// What no other kind names, such as a weld.
    Other,
}

impl HandEditKind {
    /// What one, and several, are called in a sentence.
    #[must_use]
    pub const fn nouns(self) -> (&'static str, &'static str) {
        match self {
            Self::NodeAdded => ("added node", "added nodes"),
            Self::NodeDeleted => ("deleted node", "deleted nodes"),
            Self::DrawOrder => ("draw order", "draw orders"),
            Self::Tint => ("tint", "tints"),
            Self::Opacity => ("opacity", "opacities"),
            Self::Visibility => ("visibility", "visibilities"),
            Self::Masks => ("mask list", "mask lists"),
            Self::MotionResponse => ("motion response", "motion responses"),
            Self::NodeField => ("other node field", "other node fields"),
            Self::ParamDefault => ("param default", "param defaults"),
            Self::ParamRange => ("param range", "param ranges"),
            Self::BindingAdded => ("added binding", "added bindings"),
            Self::BindingRemoved => ("removed binding", "removed bindings"),
            Self::BindingRekeyed => ("re-keyed binding", "re-keyed bindings"),
            Self::DeformOffsets => ("binding of deform offsets", "bindings of deform offsets"),
            Self::Mesh => ("mesh", "meshes"),
            Self::Animation => ("animation", "animations"),
            Self::Control => ("control mapping", "control mappings"),
            Self::Zone => ("zone", "zones"),
            Self::Landmark => ("landmark", "landmarks"),
            Self::Expression => ("expression", "expressions"),
            Self::Viseme => ("viseme", "visemes"),
            Self::Tuning => ("tuning selection", "tuning selections"),
            Self::Texture => ("texture", "textures"),
            Self::Other => ("other change", "other changes"),
        }
    }
}

/// One edit made by hand since the last rig, as a re-rig kept it or not.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HandEdit {
    pub kind: HandEditKind,
    /// The node, param, binding, clip or name it is on.
    pub target: String,
    /// The batch that redoes it, as `edit` takes it; empty where no batch
    /// op says it, such as a zone or a tuning selection.
    pub edit: Vec<EditOp>,
    /// Kept where the new rig had changed the same field: the hand edit won.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_rig: bool,
    /// Why it was not kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}
