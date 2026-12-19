//! Character jobs: everything made for one character drawing, kept with
//! the model it makes as that model's files in its Project. A job's files
//! are versioned, and its paid responses are committed to the Project the
//! moment they arrive, so nothing paid for is ever lost.
//!
//! A job is `job/job.json`, its record, and `job/content/<sha256>`, its
//! files, each named by the SHA-256 of its bytes and never changed once
//! written. Pictures made from them for showing are kept in memory only.

mod carry;
mod commands;
mod estimate;
mod info;
mod merge;
mod record;
mod repaint;
mod run;
#[cfg(not(target_arch = "wasm32"))]
mod running;
#[cfg(not(target_arch = "wasm32"))]
mod runs;
mod settings;
mod source;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::split;
use catchlight_auto_rig::Drawing;
use catchlight_auto_rig::expressions::{decode, on_white, small_enough};
use catchlight_auto_rig::face_landmarks::FaceLandmarker;
use catchlight_auto_rig::ops::pil;
use catchlight_auto_rig::{Override, RigError, Tuning, TuningKey};
use catchlight_core::Model;
use catchlight_editor_protocol::{
    EditStamp, Event, ExpressionArtKind, HandEdit, HandEditKind, ImageService, JobUnit,
    ReviewAuthor, SessionId, VersionInfo,
};

use crate::editor::lock;
use crate::kept::KeptFiles;
use crate::project::Placed;
use crate::{Editor, EditorError};
pub use estimate::{
    PICTURE_PRICE, Progress, SPLIT_REQUEST_PRICE, expected, seconds_left, usd as unit_usd,
};
pub use record::RigSettings;
use record::{Fingerprint, Origin, Record, Rigging, Track, Version};
pub use run::{
    Cost, Hired, ImageServices, PlannedUnit, RunOutcome, RunPlan, UnitEnd, UnitEvent, UnitFailure,
};
#[cfg(not(target_arch = "wasm32"))]
pub use runs::{RunRecord, RunState, UnitState};
pub use settings::{PROMPT_WHILE_GENERATING, check_service, tuning_value};

pub const DRAWING: &str = "drawing";
/// See-through's head cut-out, which only the person gives.
pub const HEAD: &str = "head";
pub const MOUTH_SHEET: &str = "mouth_sheet";
pub const CLOSED_EYES: &str = "closed_eyes";
pub const HEAD_GRAPH: &str = "head_graph";
pub const LAYER_INFO: &str = "layers/info";
/// The prefix of a layer's key, `layers/<tag>`.
pub const LAYERS: &str = "layers/";

/// The model's file holding the job's record.
pub(crate) const RECORD: &str = "job/job.json";
/// The prefix of the model's files holding the job's content.
const CONTENT: &str = "job/content/";

/// The label of the version a rig saves before it replaces a model.
pub const BEFORE_RERIG: &str = "Before re-rig";

/// Why a paid run is refused on a model kept in no Project.
pub const SAVE_FIRST: &str = "Save the project first: what a run pays for is kept in its \
                              .clp file as it arrives.";

/// The key of the layer `tag`.
#[must_use]
pub fn layer_key(tag: &str) -> String {
    format!("{LAYERS}{tag}")
}

/// What one tick box asks for: one paid request.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// The drawing's body layers, from Gemini.
    Body,
    /// The face's layers from the body's head layer, from Gemini, and the
    /// layer set assembled from both.
    Face,
    MouthSheet,
    ClosedEyes,
    HeadGraph,
}

impl Unit {
    /// In the order a run goes through them.
    pub const ALL: [Self; 5] = [
        Self::Body,
        Self::Face,
        Self::MouthSheet,
        Self::ClosedEyes,
        Self::HeadGraph,
    ];

    #[must_use]
    pub const fn picture(self) -> Option<ExpressionArtKind> {
        match self {
            Self::Body | Self::Face => None,
            Self::MouthSheet => Some(ExpressionArtKind::MouthSheet),
            Self::ClosedEyes => Some(ExpressionArtKind::ClosedEyes),
            Self::HeadGraph => Some(ExpressionArtKind::HeadGraph),
        }
    }

    #[must_use]
    pub const fn of_picture(kind: ExpressionArtKind) -> Self {
        match kind {
            ExpressionArtKind::MouthSheet => Self::MouthSheet,
            ExpressionArtKind::ClosedEyes => Self::ClosedEyes,
            ExpressionArtKind::HeadGraph => Self::HeadGraph,
        }
    }

    /// The key of the picture this unit draws.
    #[must_use]
    pub const fn picture_key(self) -> Option<&'static str> {
        match self {
            Self::Body | Self::Face => None,
            Self::MouthSheet => Some(MOUTH_SHEET),
            Self::ClosedEyes => Some(CLOSED_EYES),
            Self::HeadGraph => Some(HEAD_GRAPH),
        }
    }

    /// The prompt this unit's request is sent with unless the job has its
    /// own.
    #[must_use]
    pub const fn default_prompt(self) -> &'static str {
        match self {
            Self::Body => split::BODY_PROMPT,
            Self::Face => split::FACE_PROMPT,
            Self::MouthSheet => Drawing::MouthSheet.prompt(),
            Self::ClosedEyes => Drawing::ClosedEyes.prompt(),
            Self::HeadGraph => Drawing::HeadGraph.prompt(),
        }
    }

    /// The units whose runs make the file `key`.
    #[must_use]
    pub fn making(key: &str) -> Vec<Self> {
        if key.starts_with(LAYERS) {
            return vec![Self::Body, Self::Face];
        }
        Self::ALL
            .into_iter()
            .filter(|unit| unit.picture_key() == Some(key))
            .collect()
    }
}

impl From<JobUnit> for Unit {
    fn from(unit: JobUnit) -> Self {
        match unit {
            JobUnit::Body => Self::Body,
            JobUnit::Face => Self::Face,
            JobUnit::MouthSheet => Self::MouthSheet,
            JobUnit::ClosedEyes => Self::ClosedEyes,
            JobUnit::HeadGraph => Self::HeadGraph,
        }
    }
}

impl From<Unit> for JobUnit {
    fn from(unit: Unit) -> Self {
        match unit {
            Unit::Body => Self::Body,
            Unit::Face => Self::Face,
            Unit::MouthSheet => Self::MouthSheet,
            Unit::ClosedEyes => Self::ClosedEyes,
            Unit::HeadGraph => Self::HeadGraph,
        }
    }
}

/// A file's state, derived from its versions and the job's other files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    /// Empty, and nothing can make it yet: it waits for a file.
    AwaitingFile,
    /// Empty, and a run can make it now.
    ReadyToGenerate,
    /// Its current version came from an image model.
    Generated,
    /// Its current version is a file the person gave.
    Given,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionOrigin {
    /// From paid responses: the picture's, or a layer set's body and face.
    Generated {
        service: ImageService,
        model: String,
        responses: Vec<u32>,
    },
    Given {
        file_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileVersion {
    pub id: u32,
    pub at: SystemTime,
    pub origin: VersionOrigin,
    /// Made from inputs that are no longer the current ones.
    pub outdated: bool,
}

/// One of a job's files, with its versions, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFile {
    pub key: String,
    pub state: FileState,
    pub optional: bool,
    pub versions: Vec<FileVersion>,
    pub current: Option<u32>,
}

impl JobFile {
    /// The current version is outdated.
    #[must_use]
    pub fn outdated(&self) -> bool {
        self.versions
            .iter()
            .any(|version| Some(version.id) == self.current && version.outdated)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSetInfo {
    pub id: u32,
    pub at: SystemTime,
    pub origin: VersionOrigin,
    /// Made from a drawing version that is no longer current.
    pub outdated: bool,
    pub current: bool,
    /// The canvas's width and height.
    pub size: (usize, usize),
}

/// A paid reply the job keeps, usable or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseInfo {
    pub id: u32,
    pub at: SystemTime,
    pub unit: Unit,
    pub service: ImageService,
    pub model: String,
    /// How many images the reply holds.
    pub images: usize,
    /// Why the reply could not be used; it stays kept.
    pub unusable: Option<String>,
    /// The prompt the request was sent with, when it was not the default.
    pub prompt: Option<String>,
}

/// A rig, installed in its job's model.
#[derive(Debug)]
pub struct Rigged {
    /// The job's name, the model's name.
    pub name: String,
    /// What did not stop the rig but went unused, such as a head graph that
    /// could not be read.
    pub warnings: Vec<String>,
    /// What was edited by hand since the last rig and set again on this one.
    pub kept: Vec<HandEdit>,
    /// What was edited by hand since the last rig that this one could not
    /// keep, each with the batch that would redo it.
    pub not_kept: Vec<HandEdit>,
    /// What to know about the rig, from [`catchlight_auto_rig::notes`].
    pub notes: Vec<String>,
    /// The version saved of the model it replaced, when that held anything.
    pub saved: Option<VersionInfo>,
    /// The session's revision with the model installed.
    pub rev: Option<u64>,
}

/// Layers the person gives, named as
/// [`crate::split::folder_attachments`] names them: `psd`, `info` and each
/// `texture:<layer>`, or a layer folder's `layers` and each
/// `texture:<file>`, then any of `drawing`, `head`, `mouth_sheet`,
/// `closed_eyes` and `head_graph`.
#[derive(Debug, Clone, Default)]
pub struct GivenLayers {
    /// The PSD's file name or the folder's, recorded as where the layers
    /// came from.
    pub file_name: String,
    pub files: Vec<(String, Vec<u8>)>,
}

/// A snapshot of one job's record, read from its model's files.
#[derive(Debug, Clone)]
pub struct CharacterJob {
    session: SessionId,
    name: String,
    record: Record,
}

fn time(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

/// Why a record cannot be read.
enum Unreadable {
    Newer(u64),
    Older(u64),
    Damaged(String),
}

/// A record read from `bytes`, refused when another Catchlight's format.
/// One of an older format this editor reads is raised to its own.
fn parse_record(bytes: &[u8]) -> Result<Record, Unreadable> {
    let format = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| value.get("format")?.as_u64());
    match format {
        Some(format) if format > u64::from(record::FORMAT) => Err(Unreadable::Newer(format)),
        Some(format) if format < u64::from(record::OLDEST) => Err(Unreadable::Older(format)),
        _ => {
            let mut record: Record =
                serde_json::from_slice(bytes).map_err(|e| Unreadable::Damaged(e.to_string()))?;
            record.format = record::FORMAT;
            Ok(record)
        }
    }
}

fn bad(message: impl Into<String>) -> EditorError {
    EditorError::BadRequest(message.into())
}

fn no_job(session: SessionId) -> EditorError {
    bad(format!("session {} holds no character job", session.0))
}

fn content_name(hash: &str) -> String {
    format!("{CONTENT}{hash}")
}

/// The job `files` hold, if they hold one.
fn read_record(files: &KeptFiles) -> Result<Option<Record>, EditorError> {
    let Some(bytes) = files.read(RECORD)? else {
        return Ok(None);
    };
    parse_record(&bytes).map(Some).map_err(|why| {
        let (reason, detail) = match why {
            Unreadable::Newer(format) => (
                "It was made by a newer Catchlight.",
                format!(
                    "record format {format}; this Catchlight reads {}",
                    record::FORMAT
                ),
            ),
            Unreadable::Older(format) => (
                "It was made by an older Catchlight.",
                format!(
                    "record format {format}; this Catchlight reads {}",
                    record::FORMAT
                ),
            ),
            Unreadable::Damaged(why) => ("Its record is damaged.", why),
        };
        bad(format!(
            "this model's character job cannot be used. {reason} ({detail})"
        ))
    })
}

fn write_record(files: &mut KeptFiles, record: &Record) -> Result<(), EditorError> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| bad(e.to_string()))?;
    files.write(RECORD, bytes)?;
    Ok(())
}

/// The bytes of the content file `hash`.
fn content(files: &KeptFiles, hash: &str) -> Result<Vec<u8>, EditorError> {
    let bytes = files.read(&content_name(hash))?;
    let bytes = bytes.ok_or_else(|| bad(format!("the job's content {hash} is missing")))?;
    Ok(bytes.to_vec())
}

/// The job's files while a change to its record is made: content put now
/// is taken out again when the change fails, so no file is left unnamed.
struct Writer<'a> {
    files: &'a mut KeptFiles,
    put: Vec<String>,
}

impl Writer<'_> {
    const fn files(&self) -> &KeptFiles {
        self.files
    }

    /// Writes `bytes` among the job's content, once, and returns their name.
    fn put(&mut self, bytes: &[u8]) -> Result<String, EditorError> {
        let hash = crate::lifecycle::sha256(bytes);
        let name = content_name(&hash);
        if self.files.files().get(&name).is_none() {
            self.files.write(&name, bytes.to_vec())?;
            self.put.push(name);
        }
        Ok(hash)
    }

    fn undo(self) {
        for name in self.put {
            self.files.delete(&name);
        }
    }
}

/// Restores the record of a saved version, raised past the one it
/// replaces so no snapshot of either is mistaken for the other.
pub(crate) fn restore_record(files: &mut KeptFiles, bytes: &[u8]) -> Result<(), EditorError> {
    let revision = read_record(files)
        .ok()
        .flatten()
        .map_or(0, |held| held.revision);
    match parse_record(bytes) {
        Ok(mut restored) => {
            restored.revision = restored.revision.max(revision) + 1;
            write_record(files, &restored)
        }
        Err(_) => Ok(files.write(RECORD, bytes.to_vec())?),
    }
}

const PLAIN: [&str; 5] = [DRAWING, HEAD, MOUTH_SHEET, CLOSED_EYES, HEAD_GRAPH];

/// The job's drawing version or layer set `version` names under `key`,
/// `drawing` or `layers/`, else its current one, with the name it was
/// given as; `None` while the job has none.
pub(crate) fn art(
    files: &KeptFiles,
    key: &str,
    version: Option<u32>,
) -> Result<Option<(u32, Option<String>)>, EditorError> {
    let Some(record) = read_record(files)? else {
        return Err(bad("this model has no character job to take the art from"));
    };
    let given = |origin: &Origin| match origin {
        Origin::Given { file_name } => Some(file_name.clone()),
        Origin::Generated { .. } => None,
    };
    if key == DRAWING {
        let found = match version {
            Some(id) => record.drawing.version(id),
            None => record.drawing.current(),
        };
        return Ok(found.map(|v| (v.id, given(&v.origin))));
    }
    if key == LAYERS || key == "layers" {
        let found = match version {
            Some(id) => record.set(id),
            None => record.current_set(),
        };
        return Ok(found.map(|set| (set.id, given(&set.origin))));
    }
    Err(bad(format!(
        "a brief's art is the job's `{DRAWING}` or `{LAYERS}`, not `{key}`"
    )))
}

impl CharacterJob {
    /// The session whose model the job makes.
    #[must_use]
    pub const fn id(&self) -> &SessionId {
        &self.session
    }

    /// The session's title.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn rigged(&self) -> Option<SystemTime> {
        self.record.rigged.as_ref().map(|rigged| time(rigged.at))
    }

    /// The model was rigged from files or settings that are no longer the
    /// current ones.
    #[must_use]
    pub fn model_outdated(&self) -> bool {
        self.record.model_outdated()
    }

    /// The hash of every content file the record names.
    #[must_use]
    pub fn contents(&self) -> Vec<String> {
        self.record
            .contents()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// The prompt `unit` is sent with: the job's own, or the default.
    #[must_use]
    pub fn prompt(&self, unit: Unit) -> &str {
        self.record.prompt(unit)
    }

    /// Whether the job sends `unit` a prompt of its own.
    #[must_use]
    pub fn prompt_edited(&self, unit: Unit) -> bool {
        self.record.prompts.contains_key(&unit)
    }

    #[must_use]
    pub const fn rig_settings(&self) -> &RigSettings {
        &self.record.rig
    }

    /// Who set each setting the job holds other than the default.
    #[must_use]
    pub const fn set_by(&self) -> &BTreeMap<String, ReviewAuthor> {
        &self.record.set_by
    }

    fn origin(&self, origin: &Origin) -> VersionOrigin {
        match origin {
            Origin::Given { file_name } => VersionOrigin::Given {
                file_name: file_name.clone(),
            },
            Origin::Generated { responses } => {
                let last = responses.last().and_then(|&id| self.record.response(id));
                VersionOrigin::Generated {
                    service: last.map_or(ImageService::Gemini, |r| r.service),
                    model: last.map_or_else(String::new, |r| r.model.clone()),
                    responses: responses.clone(),
                }
            }
        }
    }

    /// Raised by every change to the job.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.record.revision
    }

    /// Every paid reply, oldest first.
    #[must_use]
    pub fn responses(&self) -> Vec<ResponseInfo> {
        self.record
            .responses
            .iter()
            .map(|r| ResponseInfo {
                id: r.id,
                at: time(r.at),
                unit: r.unit,
                service: r.service,
                model: r.model.clone(),
                images: r.content.len(),
                unusable: r.unusable.clone(),
                prompt: r.prompt.clone(),
            })
            .collect()
    }

    fn file(&self, key: &str, track: Option<&Track>, optional: bool, outdated: bool) -> JobFile {
        let empty = Track::default();
        let track = track.unwrap_or(&empty);
        let versions = track
            .versions
            .iter()
            .map(|version| FileVersion {
                id: version.id,
                at: time(version.at),
                origin: self.origin(&version.origin),
                outdated: outdated || self.record.picture_outdated(version),
            })
            .collect();
        let state = match track.current().map(|version| &version.origin) {
            Some(Origin::Given { .. }) => FileState::Given,
            Some(Origin::Generated { .. }) => FileState::Generated,
            None => {
                let makers = Unit::making(key);
                if makers
                    .iter()
                    .any(|&unit| self.record.availability(unit).is_ok())
                {
                    FileState::ReadyToGenerate
                } else {
                    FileState::AwaitingFile
                }
            }
        };
        JobFile {
            key: key.to_owned(),
            state,
            optional,
            versions,
            current: track.current,
        }
    }

    /// Every file: the drawing, the current set's layers back to front, the
    /// head and the pictures. Without a layer set, `layers/info` stands for
    /// the layers to come. The drawing is optional once the person gave the
    /// layers themselves.
    #[must_use]
    pub fn files(&self) -> Vec<JobFile> {
        let record = &self.record;
        let given = record
            .current_set()
            .is_some_and(|set| matches!(set.origin, Origin::Given { .. }));
        let mut files = vec![self.file(DRAWING, Some(&record.drawing), given, false)];
        match record.current_set() {
            Some(set) => {
                let outdated = record.set_outdated(set);
                files.push(self.file(LAYER_INFO, Some(&set.info), false, outdated));
                for layer in &set.layers {
                    let key = layer_key(&layer.tag);
                    files.push(self.file(&key, Some(&layer.track), layer.optional, outdated));
                }
            }
            None => files.push(self.file(LAYER_INFO, None, false, false)),
        }
        let supplied = |unit| record.current_set().is_some_and(|set| set.supplies(unit));
        for key in [HEAD, MOUTH_SHEET, CLOSED_EYES, HEAD_GRAPH] {
            let optional = match key {
                MOUTH_SHEET => supplied(Unit::MouthSheet),
                CLOSED_EYES => supplied(Unit::ClosedEyes),
                _ => true,
            };
            files.push(self.file(key, record.track(key), optional, false));
        }
        files
    }

    #[must_use]
    pub fn file_of(&self, key: &str) -> Option<JobFile> {
        self.files().into_iter().find(|file| file.key == key)
    }

    /// Every layer set, oldest first.
    #[must_use]
    pub fn layer_sets(&self) -> Vec<LayerSetInfo> {
        let record = &self.record;
        record
            .sets
            .iter()
            .map(|set| LayerSetInfo {
                id: set.id,
                at: time(set.at),
                origin: self.origin(&set.origin),
                outdated: record.set_outdated(set),
                current: record.current_set == Some(set.id),
                size: (set.frame[1], set.frame[0]),
            })
            .collect()
    }

    /// Each unit, and why it cannot run now when it cannot. A picture is
    /// only checked against what the files hold: whether the character has
    /// what it is drawn from is [`CharacterJobs::units`]'s to say.
    #[must_use]
    pub fn units(&self) -> Vec<(Unit, Result<(), String>)> {
        Unit::ALL
            .into_iter()
            .map(|unit| (unit, self.record.availability(unit)))
            .collect()
    }

    /// `units` with the units a run of them needs too: a face without a
    /// usable body response brings the body; a body brings the face, whose
    /// old response it makes unusable; a picture without a layer set brings
    /// the split.
    #[must_use]
    pub fn closure(&self, units: &[Unit]) -> Vec<Unit> {
        self.record.closure(units)
    }

    /// A body response is paid for that a face request can be framed on, so
    /// a split now costs only the face.
    #[must_use]
    pub fn has_usable_body(&self) -> bool {
        self.record.usable_body().is_some()
    }

    /// A face response is paid for that no layer set was assembled from, so
    /// a run of [`Unit::Face`] makes the set without a request. Asking for
    /// the face again once a set is made pays again.
    #[must_use]
    pub fn face_awaits_assembling(&self) -> bool {
        self.record.face_to_assemble().is_some()
    }

    /// The files `unit` makes in this job.
    #[must_use]
    pub fn files_of(&self, unit: Unit) -> Vec<String> {
        if let Some(key) = unit.picture_key() {
            return vec![key.to_owned()];
        }
        let mut keys = vec![LAYER_INFO.to_owned()];
        match self.record.current_set() {
            Some(set) => keys.extend(set.layers.iter().map(|layer| layer_key(&layer.tag))),
            None => keys.extend(split::parts().into_iter().map(|(tag, _)| layer_key(&tag))),
        }
        keys
    }

    /// No file `unit` makes is held yet.
    #[must_use]
    pub fn missing(&self, unit: Unit) -> bool {
        match unit.picture_key() {
            Some(key) => self
                .record
                .track(key)
                .is_none_or(|track| track.current.is_none()),
            None => self.record.current_set.is_none(),
        }
    }

    /// Whether a run of the whole job asks for `unit` when its files are
    /// missing.
    #[must_use]
    pub fn included(&self, unit: Unit) -> bool {
        self.record
            .units
            .as_ref()
            .is_none_or(|units| units.contains(&unit))
    }

    /// The service the job chose to draw `unit`, if it chose one.
    #[must_use]
    pub fn chosen_service(&self, unit: Unit) -> Option<ImageService> {
        self.record.services.get(&unit).copied()
    }

    /// What a run of the whole job asks for, as `available` says the units
    /// can run: every unit it includes that can run and whose files are
    /// still missing, the body only when no paid body is kept to frame the
    /// face on, as the face brings it then anyway.
    #[must_use]
    pub fn whole(&self, available: &[(Unit, Result<(), String>)]) -> Vec<Unit> {
        let body_kept = self.has_usable_body();
        let can = |unit: Unit| {
            available
                .iter()
                .find(|(u, _)| *u == unit)
                .is_none_or(|(_, can)| can.is_ok())
        };
        Unit::ALL
            .into_iter()
            .filter(|&unit| self.included(unit) && can(unit) && self.missing(unit))
            .filter(|&unit| unit != Unit::Body || !body_kept)
            .collect()
    }

    /// Whether the job can be rigged: it needs only a layer set. Without
    /// mouth shapes the rig opens the drawn mouth, and without closed eyes
    /// it closes the drawn lids.
    pub fn can_rig(&self) -> Result<(), String> {
        if self.record.current_set.is_none() {
            return Err("Rigging needs layers.".to_owned());
        }
        Ok(())
    }
}

/// Which rig a job record's model came from, to tell a re-rig apart from
/// edits: when it was made, from which layers and with which settings.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RigMark {
    pub at: u64,
    pub layers: String,
    pub settings: String,
}

/// The [`RigMark`] of the job record `bytes`; `None` before any rig.
pub(crate) fn rig_mark(bytes: &[u8]) -> Option<RigMark> {
    let rigged = parse_record(bytes).ok()?.rigged?;
    Some(RigMark {
        at: rigged.at,
        layers: serde_json::to_string(&rigged.set).ok()?,
        settings: serde_json::to_string(&rigged.settings).ok()?,
    })
}

/// The version a rig saved first, and what it carried by hand.
type Installed = (Option<VersionInfo>, carry::Carried);

/// What a rig does with what was set by hand since the last rig.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandEdits {
    Carry,
    /// Start clean.
    Replace,
}

/// The model the last rig made, from its kept chunks, else from a version
/// that holds it unchanged.
fn last_made(s: &crate::session::Session, rigging: &Rigging) -> Option<Model> {
    let bytes = match &rigging.made {
        Some(made) => crate::versions::Versions::kept_bytes(&s.files, &made.chunks, &made.sha256)
            .ok()
            .flatten(),
        None => s.versions.bytes_of(&s.files, &rigging.model),
    }?;
    Model::from_clm_bytes(&bytes).ok()
}

/// The SHA-256 of each part's texture, by node Id.
/// Parts often share one atlas, which is hashed once.
fn part_textures(model: &Model) -> BTreeMap<String, String> {
    let mut hashed: std::collections::HashMap<&catchlight_core::TexId, String> =
        std::collections::HashMap::new();
    model
        .node_ids()
        .filter_map(|id| {
            let texture = albedo(model.node(id)?)?;
            let hash = match hashed.get(texture) {
                Some(hash) => hash.clone(),
                None => {
                    let hash = crate::lifecycle::sha256(&model.texture(texture)?.data);
                    hashed.insert(texture, hash.clone());
                    hash
                }
            };
            Some((id.to_string(), hash))
        })
        .collect()
}

const fn albedo(node: &catchlight_core::ModelNode) -> Option<&catchlight_core::TexId> {
    match &node.kind {
        catchlight_core::ModelNodeKind::Part(part) => part.albedo(),
        _ => None,
    }
}

/// Gives each part of `rigged` the texture `before` held for it by hand,
/// where the rig draws that part as it did last time, and rebuilds from it
/// each texture the rig derives from that part's: a part drawn in the same
/// paint under its own alpha, such as an arm's reach or front copy.
fn carry_hand_textures(
    before: &Model,
    rigged: &mut Model,
    last: Option<&Rigging>,
    out: &mut carry::Carried,
) -> Result<(), EditorError> {
    let Some(last) = last else {
        return Ok(());
    };
    let now = part_textures(rigged);
    let held = part_textures(before);
    let by_hand: BTreeMap<&String, &String> = last
        .textures
        .iter()
        .filter(|(id, was)| held.get(*id).is_some_and(|hash| hash != *was))
        .collect();
    let mut hex = catchlight_core::SeededHex::new(0);
    for (id, was) in &by_hand {
        let Ok(node) = catchlight_core::NodeId::new(id.as_str()) else {
            continue;
        };
        let Some(part) = before.node(&node) else {
            continue;
        };
        let Some(texture) = albedo(part).and_then(|t| before.texture(t)) else {
            continue;
        };
        let name = &part.properties.name;
        if now.get(*id) != Some(*was) {
            out.lost(
                HandEditKind::Texture,
                id,
                format!("the rig draws {name} anew, over the texture given to it by hand"),
            );
            continue;
        }
        let drawn = albedo_of(rigged, &node);
        let drawn_id = rigged.node(&node).and_then(albedo).cloned();
        rigged
            .add_texture(&node, texture.clone(), &mut hex)
            .map_err(|e| bad(e.to_string()))?;
        out.kept(HandEditKind::Texture, id);
        let Some(drawn) = drawn else {
            continue;
        };
        let derived: Vec<catchlight_core::NodeId> = rigged
            .node_ids()
            .filter(|other| *other != &node && !by_hand.contains_key(&other.to_string()))
            .cloned()
            .collect();
        for other in derived {
            let shared = rigged.node(&other).and_then(albedo) == drawn_id.as_ref();
            let Some(theirs) = albedo_of(rigged, &other).filter(|_| !shared) else {
                continue;
            };
            let Some(rebuilt) = derived_from(&drawn, &theirs, texture) else {
                continue;
            };
            let other_name = rigged
                .node(&other)
                .map_or_else(|| other.to_string(), |n| n.properties.name.to_string());
            match rebuilt {
                Ok(rebuilt) => {
                    rigged
                        .add_texture(&other, rebuilt, &mut hex)
                        .map_err(|e| bad(e.to_string()))?;
                    out.kept(HandEditKind::Texture, other.as_str());
                }
                Err(()) => out.lost(
                    HandEditKind::Texture,
                    other.as_str(),
                    format!(
                        "{other_name} draws the rig's copy of {name}'s old texture, which the \
                         texture given by hand cannot replace at its size: give {other_name} one too"
                    ),
                ),
            }
        }
    }
    Ok(())
}

fn albedo_of(
    model: &Model,
    node: &catchlight_core::NodeId,
) -> Option<catchlight_core::ModelTexture> {
    let id = albedo(model.node(node)?)?;
    model.texture(id).cloned()
}

fn rgba(texture: &catchlight_core::ModelTexture) -> Option<image::RgbaImage> {
    image::load_from_memory(&texture.data)
        .ok()
        .map(image::DynamicImage::into_rgba8)
}

fn size(texture: &catchlight_core::ModelTexture) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(&*texture.data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// When `copy` is `drawn`'s paint under some of its alpha, `given` under
/// the same alpha; `Err` when `given` is another size. `None` when `copy`
/// is no such copy.
fn derived_from(
    drawn: &catchlight_core::ModelTexture,
    copy: &catchlight_core::ModelTexture,
    given: &catchlight_core::ModelTexture,
) -> Option<Result<catchlight_core::ModelTexture, ()>> {
    if size(copy)? != size(drawn)? {
        return None;
    }
    let (whole, cut) = (rgba(drawn)?, rgba(copy)?);
    let is_cut = cut
        .pixels()
        .zip(whole.pixels())
        .all(|(c, w)| c.0[3] == 0 || (c.0[..3] == w.0[..3] && c.0[3] <= w.0[3]));
    if !is_cut {
        return None;
    }
    let Some(mut out) = rgba(given).filter(|g| g.dimensions() == whole.dimensions()) else {
        return Some(Err(()));
    };
    for (pixel, c) in out.pixels_mut().zip(cut.pixels()) {
        pixel[3] = pixel[3].min(c[3]);
    }
    let mut png = Vec::new();
    out.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(Ok(catchlight_core::ModelTexture {
        encoding: catchlight_core::formats::clm::TextureEncoding::Png,
        alpha: copy.alpha,
        data: png.into(),
    }))
}

/// Every tuning key with its default, range and meaning.
#[must_use]
pub fn tuning_keys() -> Vec<TuningKey> {
    Tuning::described()
}

/// Tuning overrides as the rig takes them; why not for one it refuses.
pub fn tuning_overrides(tuning: &[(String, f64)]) -> Result<Vec<Override>, String> {
    tuning
        .iter()
        .map(|(key, value)| Override::of(key, *value))
        .collect()
}

type Availability = Vec<(Unit, Result<(), String>)>;

/// How many results each of the caches holds.
const RECENT: usize = 8;

/// The few results used most recently.
#[derive(Debug)]
struct Recent<K, V> {
    most: usize,
    /// The most recently used last.
    entries: VecDeque<(K, V)>,
}

impl<K: PartialEq, V: Clone> Recent<K, V> {
    const fn new(most: usize) -> Self {
        Self {
            most,
            entries: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let at = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(at)?;
        let value = entry.1.clone();
        self.entries.push_back(entry);
        Some(value)
    }

    fn put(&mut self, key: K, value: V) {
        self.entries.retain(|(k, _)| *k != key);
        self.entries.push_back((key, value));
        while self.entries.len() > self.most {
            self.entries.pop_front();
        }
    }
}

/// A set's picture: the job, the set's layers and the largest side.
type Composed = (SessionId, Fingerprint, usize);

/// How many thumbnails are kept: a file's versions and a few layer sets.
const THUMBNAILS: usize = 64;

/// What the editor keeps of its jobs in memory, which is slow to make.
#[derive(Debug)]
pub(crate) struct Caches {
    /// Which pictures each set of layers can be drawn from, as building
    /// the character to find out takes a while.
    drawable: Mutex<Recent<(SessionId, Fingerprint), Availability>>,
    composed: Mutex<Recent<Composed, Vec<u8>>>,
    /// Thumbnails by content and largest side.
    thumbnails: Mutex<Recent<(String, usize), Vec<u8>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) runs: runs::Runs,
}

impl Default for Caches {
    fn default() -> Self {
        Self {
            drawable: Mutex::new(Recent::new(RECENT)),
            composed: Mutex::new(Recent::new(RECENT)),
            thumbnails: Mutex::new(Recent::new(THUMBNAILS)),
            #[cfg(not(target_arch = "wasm32"))]
            runs: runs::Runs::default(),
        }
    }
}

/// The character jobs of an editor's sessions, at most one per session,
/// each kept in its session's model's files.
#[derive(Debug, Clone, Copy)]
pub struct CharacterJobs<'a> {
    editor: &'a Editor,
    /// Kept in history with a rig's model.
    stamp: &'a EditStamp,
}

static NOBODY: EditStamp = EditStamp::NONE;

impl Editor {
    /// Rigs it does are recorded as nobody's; see [`CharacterJobs::stamped`].
    #[must_use]
    pub const fn character_jobs(&self) -> CharacterJobs<'_> {
        CharacterJobs {
            editor: self,
            stamp: &NOBODY,
        }
    }
}

/// A job as it was read, with its model's files to read its content from.
struct Held {
    job: CharacterJob,
    files: KeptFiles,
}

impl<'a> CharacterJobs<'a> {
    /// Its rigs are recorded in history as `stamp`'s.
    #[must_use]
    pub const fn stamped(self, stamp: &'a EditStamp) -> Self {
        Self { stamp, ..self }
    }

    fn now(&self) -> u64 {
        (self.editor.clock)()
    }

    const fn caches(&self) -> &'a Caches {
        &self.editor.job_caches
    }

    /// Reads the job under the session's lock; its content is read after.
    fn held(&self, session: SessionId) -> Result<Held, EditorError> {
        self.editor.with_session(session, |s| {
            let record = read_record(&s.files)?.ok_or_else(|| no_job(session))?;
            Ok(Held {
                job: CharacterJob {
                    session,
                    name: s.title.clone(),
                    record,
                },
                files: s.files.snapshot(),
            })
        })
    }

    /// Reads, changes and writes the job's record under the session's
    /// lock, then hands its files to the Project, which it returns. Nothing
    /// is written when `change` fails. With `create`, the job is made, and
    /// refused when the session has one.
    fn change<R>(
        &self,
        session: SessionId,
        create: bool,
        change: impl FnOnce(&mut Record, &mut Writer<'_>) -> Result<R, EditorError>,
    ) -> Result<(R, Option<Arc<Placed>>), EditorError> {
        let now = self.now();
        let changed = self.editor.with_session(session, |s| {
            s.writable()?;
            let held = read_record(&s.files)?;
            let mut record = match (held, create) {
                (Some(_), true) => return Err(bad("this model has a character job already")),
                (Some(record), false) => record,
                (None, true) => Record::new(now),
                (None, false) => return Err(no_job(session)),
            };
            let mut writer = Writer {
                files: &mut s.files,
                put: Vec::new(),
            };
            let changed = match change(&mut record, &mut writer) {
                Ok(changed) => changed,
                Err(error) => {
                    writer.undo();
                    return Err(error);
                }
            };
            drop(writer);
            if !create {
                record.changed = now.max(record.changed);
                record.revision += 1;
            }
            write_record(&mut s.files, &record)?;
            s.hand_files_to_project();
            Ok((changed, s.placed.as_ref().map(|(placed, _)| placed.clone())))
        })?;
        self.editor.notify(Event::CharacterJobChanged { session });
        Ok(changed)
    }

    fn update<R>(
        &self,
        session: SessionId,
        change: impl FnOnce(&mut Record, &mut Writer<'_>) -> Result<R, EditorError>,
    ) -> Result<R, EditorError> {
        self.change(session, false, change)
            .map(|(changed, _)| changed)
    }

    /// Starts an empty job in the session, which takes its name from the
    /// session's title. Refused for a session that has one.
    pub fn create(&self, session: SessionId) -> Result<(), EditorError> {
        self.change(session, true, |_, _| Ok(())).map(drop)
    }

    /// Starts a job in the session for `drawing`, given as `file_name`.
    pub fn create_from_drawing(
        &self,
        session: SessionId,
        drawing: &[u8],
        file_name: &str,
    ) -> Result<(), EditorError> {
        check_drawing(drawing)?;
        let now = self.now();
        self.change(session, true, |record, writer| {
            give_plain(record, writer, DRAWING, drawing, file_name, now).map(drop)
        })
        .map(drop)
    }

    /// Starts a job in the session for `layers`.
    pub fn create_from_layers(
        &self,
        session: SessionId,
        layers: &GivenLayers,
    ) -> Result<(), EditorError> {
        let given = source::GivenSet::read(layers)?;
        check_given(&given)?;
        let now = self.now();
        self.change(session, true, |record, writer| {
            take_layers(record, writer, &given, &layers.file_name, now).map(drop)
        })
        .map(drop)
    }

    /// Whether the session's model has a job.
    pub fn has(&self, session: SessionId) -> Result<bool, EditorError> {
        self.editor
            .with_session(session, |s| Ok(s.files.files().get(RECORD).is_some()))
    }

    pub fn open(&self, session: SessionId) -> Result<CharacterJob, EditorError> {
        Ok(self.held(session)?.job)
    }

    /// The current drawing's bytes, for a thumbnail.
    pub fn drawing(&self, session: SessionId) -> Result<Option<Vec<u8>>, EditorError> {
        let held = self.held(session)?;
        held.job
            .record
            .drawing
            .current()
            .map(|version| content(&held.files, &version.content))
            .transpose()
    }

    /// The bytes of the content file `hash`, one of
    /// [`CharacterJob::contents`].
    pub fn content(&self, session: SessionId, hash: &str) -> Result<Vec<u8>, EditorError> {
        content(&self.held(session)?.files, hash)
    }

    /// The bytes of `key`'s version `version`, else its current one. A
    /// layer's are its own box's; see [`Self::full_canvas_layer`].
    pub fn file_bytes(
        &self,
        session: SessionId,
        key: &str,
        version: Option<u32>,
    ) -> Result<Vec<u8>, EditorError> {
        let held = self.held(session)?;
        let found = version_of(&held.job.record, key, version)?;
        content(&held.files, &found.content)
    }

    /// Makes `version` of `key` current again; a layer's within the current
    /// layer set.
    pub fn make_current(
        &self,
        session: SessionId,
        key: &str,
        version: u32,
    ) -> Result<(), EditorError> {
        self.update(session, |record, writer| {
            let track = record
                .track_mut(key)
                .ok_or_else(|| bad(format!("this job has no file {key}")))?;
            if track.version(version).is_none() {
                return Err(bad(format!("{key} has no version {version}")));
            }
            track.current = Some(version);
            if !PLAIN.contains(&key) {
                check_current_set(writer.files(), record)?;
            }
            Ok(())
        })
    }

    pub fn make_set_current(&self, session: SessionId, set: u32) -> Result<(), EditorError> {
        self.update(session, |record, writer| {
            if record.set(set).is_none() {
                return Err(bad(format!("this job has no layer set {set}")));
            }
            record.current_set = Some(set);
            check_current_set(writer.files(), record)
        })
    }

    /// Takes the person's file as `key`'s current version: any of the plain
    /// files, `layers/info` or one layer of the current set. A layer must be
    /// as large as the canvas, when it is cut to what it draws and placed
    /// where it was, or as large as the layer's current picture, when it
    /// stays in that picture's box. Giving bytes a version already holds
    /// makes that version current. Returns the current version.
    pub fn give(
        &self,
        session: SessionId,
        key: &str,
        bytes: &[u8],
        file_name: &str,
    ) -> Result<u32, EditorError> {
        let now = self.now();
        if PLAIN.contains(&key) {
            match key {
                DRAWING => check_drawing(bytes)?,
                _ => check_picture(bytes, key)?,
            }
            return self.update(session, |record, writer| {
                give_plain(record, writer, key, bytes, file_name, now)
            });
        }
        let origin = Origin::Given {
            file_name: file_name.to_owned(),
        };
        self.update(session, |record, writer| {
            let set = record.current_set().ok_or_else(|| {
                bad("there are no layers yet: give a layer set or split the drawing")
            })?;
            let (content, xyxy) = if key == LAYER_INFO {
                if set.stack.is_some() {
                    return Err(bad(
                        "a layer folder's layers are placed by its layers.json: give the \
                         folder again, or a layer",
                    ));
                }
                source::check_info(bytes, set.frame)?;
                (writer.put(bytes)?, None)
            } else {
                let tag = key
                    .strip_prefix(LAYERS)
                    .filter(|tag| set.layer(tag).is_some());
                let tag = tag.ok_or_else(|| bad(format!("this job has no file {key}")))?;
                let version = set.layer(tag).and_then(|layer| layer.track.current());
                let current = match (layer_box(writer.files(), set, tag)?, version) {
                    (Some(at), Some(version)) => {
                        let png = content(writer.files(), &version.content)?;
                        let shape =
                            pil::shape(&png).map_err(|e| crate::see_through::refused(&e))?;
                        Some((at, shape))
                    }
                    _ => None,
                };
                let (bytes, xyxy) = source::placed_layer(bytes, key, set.frame, current)?;
                (writer.put(&bytes)?, Some(xyxy))
            };
            let version = record.take_id();
            let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
            let current = track.add(Version {
                id: version,
                at: now,
                content,
                origin,
                xyxy,
            });
            check_current_set(writer.files(), record)?;
            Ok(current)
        })
    }

    /// Takes the person's layers as a new current layer set, and the
    /// pictures given with them as their files' current versions.
    pub fn give_layers(
        &self,
        session: SessionId,
        layers: &GivenLayers,
    ) -> Result<u32, EditorError> {
        let given = source::GivenSet::read(layers)?;
        check_given(&given)?;
        let now = self.now();
        self.update(session, |record, writer| {
            take_layers(record, writer, &given, &layers.file_name, now)
        })
    }

    /// The layer `tag` of the current set, placed on a transparent canvas
    /// as large as the set's, as a PNG: a copy to edit and give back.
    pub fn full_canvas_layer(&self, session: SessionId, tag: &str) -> Result<Vec<u8>, EditorError> {
        let held = self.held(session)?;
        let set = held
            .job
            .record
            .current_set()
            .ok_or_else(|| bad("there are no layers yet"))?;
        let layer = set
            .layer(tag)
            .ok_or_else(|| bad(format!("this job has no layer {tag:?}")))?;
        let version = layer.track.current();
        let version = version.ok_or_else(|| bad(format!("the layer {tag:?} is empty")))?;
        let at = match version.xyxy {
            Some(xyxy) => xyxy,
            None => layer_box(&held.files, set, tag)?.unwrap_or_default(),
        };
        source::on_canvas(&content(&held.files, &version.content)?, at, set.frame)
    }

    /// The layer set `set` composed back to front on a transparent canvas,
    /// scaled down to fit `max_side`, as a PNG. Kept in memory per set of
    /// layer versions.
    pub fn layer_set_picture(
        &self,
        session: SessionId,
        set: u32,
        max_side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        let held = self.held(session)?;
        let set = held
            .job
            .record
            .set(set)
            .ok_or_else(|| bad(format!("this job has no layer set {set}")))?;
        let fingerprint = set
            .fingerprint()
            .ok_or_else(|| bad("the layers have no info"))?;
        let cached = (session, fingerprint, max_side);
        if let Some(png) = lock(&self.caches().composed).get(&cached) {
            return Ok(png);
        }
        let composed = source::composed(&held.files, set, max_side)?;
        let png = pil::encode_png(&composed).map_err(|e| crate::see_through::refused(&e))?;
        lock(&self.caches().composed).put(cached, png.clone());
        Ok(png)
    }

    /// Version `version` of the image file `key`, else its current one,
    /// scaled down to fit `max_side`, as a PNG. Kept in memory.
    pub fn thumbnail(
        &self,
        session: SessionId,
        key: &str,
        version: Option<u32>,
        max_side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        if key == LAYER_INFO {
            return Err(bad("the layers' info is not a picture"));
        }
        let held = self.held(session)?;
        let found = version_of(&held.job.record, key, version)?;
        let side = max_side.max(1);
        let cached = (found.content.clone(), side);
        if let Some(png) = lock(&self.caches().thumbnails).get(&cached) {
            return Ok(png);
        }
        let image = pil::decode_rgba(&content(&held.files, &found.content)?)
            .map_err(|e| crate::see_through::refused(&e))?;
        let small = pil::thumbnail(&image, (side, side), pil::Filter::Lanczos);
        let png = pil::encode_png(&small).map_err(|e| crate::see_through::refused(&e))?;
        lock(&self.caches().thumbnails).put(cached, png.clone());
        Ok(png)
    }

    /// Sends `unit` `prompt` from now on. `None`, a blank prompt or the
    /// default brings back the default.
    pub fn set_prompt(
        &self,
        session: SessionId,
        unit: Unit,
        prompt: Option<&str>,
    ) -> Result<(), EditorError> {
        self.set_settings(
            session,
            &catchlight_editor_protocol::JobSettings {
                prompts: vec![catchlight_editor_protocol::JobPromptChoice {
                    unit: unit.into(),
                    prompt: prompt.map(str::to_owned),
                }],
                ..Default::default()
            },
        )
    }

    /// Remembers what the next rig is built with.
    pub fn set_rig_settings(
        &self,
        session: SessionId,
        settings: RigSettings,
    ) -> Result<(), EditorError> {
        tuning_overrides(&settings.tuning).map_err(bad)?;
        self.update(session, |record, _| {
            record.rig = settings;
            Ok(())
        })
    }

    /// Whether the session's model holds anything the last rig did not
    /// make, which a rig now would replace: any model at all before the
    /// first rig.
    pub fn hand_edited(&self, session: SessionId) -> Result<bool, EditorError> {
        self.editor.with_session(session, |s| {
            if s.model.authored_eq(&Model::new())? {
                return Ok(false);
            }
            let record = read_record(&s.files)?.ok_or_else(|| no_job(session))?;
            let Some(rigged) = record.rigged else {
                return Ok(true);
            };
            Ok(crate::lifecycle::sha256(&s.model.to_clm_bytes()?) != rigged.model)
        })
    }

    /// Rigs the job's current files with its rig settings and installs the
    /// model in the job's session, carrying what was set by hand; see
    /// [`Self::rig_from`].
    pub fn rig(&self, session: SessionId) -> Result<Rigged, EditorError> {
        self.rig_with(session, || self.editor.user_face_landmarker())
    }

    /// [`Self::rig`], starting clean when `replace_hand_edits`: nothing set
    /// by hand since the last rig is carried.
    pub fn rig_as_asked(
        &self,
        session: SessionId,
        replace_hand_edits: bool,
    ) -> Result<Rigged, EditorError> {
        let hand = if replace_hand_edits {
            HandEdits::Replace
        } else {
            HandEdits::Carry
        };
        self.rig_from(session, || self.editor.user_face_landmarker(), hand)
    }

    /// [`Self::rig_from`], carrying what was set by hand.
    pub fn rig_with(
        &self,
        session: SessionId,
        landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
    ) -> Result<Rigged, EditorError> {
        self.rig_from(session, landmarker, HandEdits::Carry)
    }

    /// Rigs the job's current files, reading a head graph with the
    /// landmarker `landmarker` makes; it is only made for a head graph that
    /// decodes. The session's model is replaced as restoring a version
    /// replaces it, after it is saved as an automatic version named
    /// [`BEFORE_RERIG`], by whoever asked for the rig, unless it is empty,
    /// the last rig's model unchanged, or a version already. With
    /// [`HandEdits::Carry`], what was set by hand since the last rig is set
    /// again on the new one where it still has what it names. The session
    /// is not locked while the rig is built.
    pub fn rig_from(
        &self,
        session: SessionId,
        landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
        hand: HandEdits,
    ) -> Result<Rigged, EditorError> {
        let tracker = self
            .editor
            .progress
            .track(session, "rig", self.editor.clock);
        tracker.stage("reading the layers");
        let Held { job, files } = self.held(session)?;
        job.can_rig().map_err(bad)?;
        let record = &job.record;
        let set = record.current_set().and_then(record::Set::fingerprint);
        let set = set.ok_or_else(|| bad("the layers have no info"))?;
        let source = source::source(&files, record)?;
        let read = |track: &Track| {
            track
                .current()
                .map(|version| content(&files, &version.content))
                .transpose()
        };
        let art = catchlight_auto_rig::ExpressionArt {
            mouth_sheet: read(&record.mouth_sheet)?,
            closed_eyes: read(&record.closed_eyes)?,
        };
        let graph = read(&record.head_graph)?;
        let tuning = tuning_overrides(&record.rig.tuning).map_err(bad)?;
        let options = crate::see_through::rig_options(record.rig.options);
        tracker.stage("rigging the layers");
        let character = source.character(options)?;
        let mut notes = character.notes();
        let (model, warnings) =
            crate::see_through::rig_source(character, &art, graph.as_deref(), tuning, landmarker)?;
        let rigging = Rigging {
            at: self.now(),
            set,
            settings: record.rig.clone(),
            files: record.rig_files(),
            model: String::new(),
            textures: part_textures(&model.model),
            made: None,
        };
        notes.extend(catchlight_auto_rig::notes(&model.model));
        tracker.stage("installing the model and carrying the hand edits");
        let installed = self.install(session, &model, rigging, hand)?;
        let (saved, carried) = installed.value;
        self.editor.notify(Event::CharacterJobChanged { session });
        Ok(Rigged {
            name: job.name,
            warnings,
            kept: carried.kept,
            not_kept: carried.not_kept,
            notes,
            saved,
            rev: installed.rev,
        })
    }

    fn install(
        &self,
        session: SessionId,
        model: &catchlight_project::ProjectModel,
        mut rigging: Rigging,
        hand: HandEdits,
    ) -> Result<crate::session::Captured<Installed>, EditorError> {
        let editor = self.editor;
        let now = self.now();
        let author = self.stamp.author.clone();
        let saved = editor.edit_session_captured(session, self.stamp, |s| {
            let mut record = read_record(&s.files)?.ok_or_else(|| no_job(session))?;
            let held = crate::lifecycle::sha256(&s.model.to_clm_bytes()?);
            let empty = s.model.authored_eq(&Model::new())?;
            let unchanged = record.rigged.as_ref().is_some_and(|r| r.model == held);
            // Only what nothing else keeps: not an empty model, not the last
            // rig's model as it left it, not a version already saved.
            let saved = if empty || unchanged || s.versions.holds(&held) {
                None
            } else {
                let draft = crate::versions::Draft {
                    label: Some(BEFORE_RERIG.to_owned()),
                    summary: None,
                    author: author.unwrap_or(ReviewAuthor::Human {
                        id: None,
                        name: None,
                    }),
                    key: None,
                    automatic: true,
                };
                Some(editor.save_version_in(s, draft, now)?)
            };
            let made_bytes = model.model.to_clm_bytes()?;
            let store = s.files.store();
            let before = catchlight_project::ProjectModel {
                name: s.title.clone(),
                model: s.model.clone(),
                files: s.files.files().clone(),
            };
            let mut rigged = model.clone();
            let mut carried = carry::Carried::default();
            let carry = hand == HandEdits::Carry && !empty;
            let made = if carry {
                carry_hand_textures(
                    &before.model,
                    &mut rigged.model,
                    record.rigged.as_ref(),
                    &mut carried,
                )?;
                let made = record.rigged.as_ref().and_then(|r| last_made(s, r));
                if made.is_none() && !unchanged {
                    carried.lost(
                        HandEditKind::Other,
                        "model",
                        "the last rig kept no copy of what it made, so nothing edited by hand \
                         since could be told apart from it"
                            .to_owned(),
                    );
                }
                made
            } else {
                None
            };
            let selections = carry.then(|| carry::Selections::of(&before, &*store));
            s.files.install_tuning(&rigged.files)?;
            s.model.replace_from(&rigged.model);
            if let Some(selections) = selections {
                let mut held = catchlight_project::ProjectModel {
                    name: s.title.clone(),
                    model: s.model.clone(),
                    files: s.files.files().clone(),
                };
                match selections.select(&mut held, &*store, &mut carried) {
                    Ok(()) => {
                        s.model.replace_from(&held.model);
                        s.files.replace(held.files);
                    }
                    Err(why) => carried.lost(
                        HandEditKind::Tuning,
                        "selections",
                        format!("the tuning selections could not be set again: {why}"),
                    ),
                }
            }
            if let Some(made) = &made {
                let base = carry::tuned(made, &before, &*store);
                let mut ours = s.model.clone();
                // A rig that made what the last one did leaves the model as
                // it was: the merge where one side is unchanged is the other.
                let same = record
                    .rigged
                    .as_ref()
                    .and_then(|r| r.made.as_ref())
                    .is_some_and(|m| m.sha256 == crate::lifecycle::sha256(&made_bytes))
                    && ours.authored_eq(&base)?;
                let mut merged = merge::merge(&base, &before.model, &mut ours);
                carry::extensions(made, &before.model, &mut ours, &mut carried);
                merge::uncarried(&base, &before.model, &ours, &mut merged);
                carried
                    .kept
                    .extend(merged.kept.into_iter().map(|found| found.edit));
                carried
                    .not_kept
                    .extend(merged.not_kept.into_iter().map(|found| found.edit));
                if same {
                    for mut edit in std::mem::take(&mut carried.not_kept) {
                        edit.why = None;
                        carried.kept.push(edit);
                    }
                    s.model.replace_from(&before.model);
                    s.files.replace(before.files.clone());
                } else {
                    s.model.replace_from(&ours);
                }
            }
            rigging.made = s
                .versions
                .keep_bytes(&mut s.files, &made_bytes)?
                .map(|chunks| record::Made {
                    sha256: crate::lifecycle::sha256(&made_bytes),
                    chunks,
                });
            rigging.model = crate::lifecycle::sha256(&s.model.to_clm_bytes()?);
            record.rigged = Some(rigging);
            record.changed = now.max(record.changed);
            record.revision += 1;
            write_record(&mut s.files, &record)?;
            Ok((saved, carried))
        })?;
        if saved.value.0.is_some() {
            editor.notify(Event::VersionsChanged { session });
        }
        Ok(saved)
    }

    /// [`CharacterJob::units`], with each picture checked against the
    /// character the current layers make: whether it has the mouth, the
    /// open eyes and the head the picture is drawn from. The first check of
    /// a set of layers builds the character, which takes a moment.
    pub fn units(&self, job: &CharacterJob) -> Availability {
        let mut units = job.units();
        let Some(fingerprint) = job.record.current_set().and_then(record::Set::fingerprint) else {
            return units;
        };
        let cached = (job.session, fingerprint);
        let drawable = lock(&self.caches().drawable).get(&cached);
        let drawable = drawable.unwrap_or_else(|| {
            let found = self.drawable(job);
            lock(&self.caches().drawable).put(cached, found.clone());
            found
        });
        for (unit, available) in &mut units {
            if available.is_ok()
                && let Some((_, drawable)) = drawable.iter().find(|(u, _)| u == unit)
            {
                available.clone_from(drawable);
            }
        }
        units
    }

    fn drawable(&self, job: &CharacterJob) -> Availability {
        let requests = self
            .editor
            .with_session(job.session, |s| Ok(s.files.snapshot()))
            .and_then(|files| source::source(&files, &job.record))
            .and_then(|source| source.character(catchlight_auto_rig::Options::default()))
            .map(|character| crate::see_through::art_requests_of(&character));
        let pictures = Unit::ALL
            .into_iter()
            .filter(|unit| unit.picture().is_some());
        match requests {
            Ok(requests) => requests
                .into_iter()
                .map(|(kind, request)| {
                    let unit = Unit::of_picture(kind);
                    (unit, request.map(|_| ()).map_err(|e| e.to_string()))
                })
                .collect(),
            Err(error) => pictures
                .map(|unit| (unit, Err(error.to_string())))
                .collect(),
        }
    }
}

/// `key`'s version `version`, else its current one.
fn version_of<'r>(
    record: &'r Record,
    key: &str,
    version: Option<u32>,
) -> Result<&'r Version, EditorError> {
    let track = record
        .track(key)
        .ok_or_else(|| bad(format!("this job has no file {key}")))?;
    let found = match version {
        Some(version) => track.version(version),
        None => track.current(),
    };
    found.ok_or_else(|| bad(format!("{key} has no such version")))
}

/// Refuses a current layer set the rig could not read.
fn check_current_set(files: &KeptFiles, record: &Record) -> Result<(), EditorError> {
    match record.current_set() {
        Some(set) => source::effective(files, set).map(|_| ()),
        None => Ok(()),
    }
}

/// The box the current version of `tag` sits in, if it has one.
fn layer_box(
    files: &KeptFiles,
    set: &record::Set,
    tag: &str,
) -> Result<Option<[i64; 4]>, EditorError> {
    let Some(version) = set.layer(tag).and_then(|layer| layer.track.current()) else {
        return Ok(None);
    };
    if version.xyxy.is_some() {
        return Ok(version.xyxy);
    }
    let info = set
        .info
        .current()
        .ok_or_else(|| bad("the layers have no info"))?;
    source::info_box(&content(files, &info.content)?, tag)
}

/// Takes a plain file the person gave, checked, as its current version.
fn give_plain(
    record: &mut Record,
    writer: &mut Writer<'_>,
    key: &str,
    bytes: &[u8],
    file_name: &str,
    now: u64,
) -> Result<u32, EditorError> {
    let content = writer.put(bytes)?;
    let version = record.take_id();
    let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
    Ok(track.add(Version {
        id: version,
        at: now,
        content,
        origin: Origin::Given {
            file_name: file_name.to_owned(),
        },
        xyxy: None,
    }))
}

fn check_given(given: &source::GivenSet) -> Result<(), EditorError> {
    for (key, bytes) in &given.pictures {
        if *key == DRAWING {
            check_drawing(bytes)?;
        } else {
            check_picture(bytes, key)?;
        }
    }
    Ok(())
}

/// Takes `given` as a new current layer set.
fn take_layers(
    record: &mut Record,
    writer: &mut Writer<'_>,
    given: &source::GivenSet,
    file_name: &str,
    at: u64,
) -> Result<u32, EditorError> {
    let origin = Origin::Given {
        file_name: file_name.to_owned(),
    };
    let mut contents = Vec::new();
    for (key, bytes) in &given.pictures {
        contents.push((*key, writer.put(bytes)?));
    }
    let info = writer.put(&given.info)?;
    let stack = match &given.stack {
        Some(stack) => {
            let mut files = BTreeMap::new();
            for (key, bytes) in &stack.files {
                files.insert(key.clone(), writer.put(bytes)?);
            }
            Some(record::StackFiles {
                manifest: writer.put(&stack.manifest)?,
                files,
                supplies: stack.supplies.clone(),
            })
        }
        None => None,
    };
    let mut images = Vec::new();
    for (tag, png) in &given.images {
        images.push((tag.clone(), writer.put(png)?));
    }
    let picture = given
        .picture
        .as_deref()
        .map(|png| writer.put(png))
        .transpose()?;
    let mut drawing = None;
    for (key, content) in contents {
        let version = record.take_id();
        let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
        let current = track.add(Version {
            id: version,
            at,
            content,
            origin: origin.clone(),
            xyxy: None,
        });
        if key == DRAWING {
            drawing = Some(current);
        }
    }
    let set = record.take_id();
    let version = |record: &mut Record, content: String| {
        let mut track = Track::default();
        track.add(Version {
            id: record.take_id(),
            at,
            content,
            origin: origin.clone(),
            xyxy: None,
        });
        track
    };
    let info = version(record, info);
    let layers = given
        .images
        .iter()
        .zip(images)
        .map(|(_, (tag, content))| record::Layer {
            tag,
            track: version(record, content),
            optional: false,
        })
        .collect();
    record.sets.push(record::Set {
        id: set,
        at,
        origin: origin.clone(),
        drawing,
        picture,
        frame: given.frame,
        info,
        layers,
        stack,
    });
    record.current_set = Some(set);
    check_current_set(writer.files(), record)?;
    Ok(set)
}

fn check_drawing(bytes: &[u8]) -> Result<(), EditorError> {
    decode(bytes, "drawing", small_enough, on_white)
        .map(|_| ())
        .map_err(|e| crate::see_through::refused(&e))
}

fn check_picture(bytes: &[u8], key: &str) -> Result<(), EditorError> {
    let name = key.replace('_', " ");
    decode(bytes, &name, small_enough, pil::decode_rgba)
        .map(|_| ())
        .map_err(|e| crate::see_through::refused(&e))
}

#[cfg(target_arch = "wasm32")]
impl CharacterJobs<'_> {
    /// Runs are native.
    #[expect(clippy::unused_self, reason = "as the native one")]
    pub(crate) const fn generating(&self, _: SessionId) -> bool {
        false
    }

    #[expect(clippy::unused_self, reason = "as the native one")]
    pub(crate) const fn run_info(
        &self,
        _: SessionId,
    ) -> Option<catchlight_editor_protocol::JobRunInfo> {
        None
    }
}
