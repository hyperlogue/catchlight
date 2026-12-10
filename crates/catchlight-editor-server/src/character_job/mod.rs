//! Character jobs: everything made for one character drawing, kept per user
//! until the person deletes it. A job's files are versioned and its paid
//! responses are written to disk the moment they arrive, so nothing paid
//! for is ever lost.
//!
//! A job is a directory: `job.json`, its record; `content/`, files named by
//! the SHA-256 of their bytes and never changed once written; `derived/`,
//! thumbnails that are safe to delete; and `lock`, which every change holds
//! across processes while it reads and rewrites the record. Content is
//! written before the record that names it, each flushed to disk.

mod record;
mod run;
mod source;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use catchlight_auto_rig::expressions::{decode, on_white, small_enough};
use catchlight_auto_rig::face_landmarks::FaceLandmarker;
use catchlight_auto_rig::ops::pil;
use catchlight_auto_rig::{Drawing, split};
use catchlight_auto_rig::{Override, RigError, Tuning, TuningKey};
use catchlight_core::Model;
use catchlight_editor_protocol::{ExpressionArtKind, ImageService};

use crate::editor::lock;
use crate::{EditorError, atomic};
pub use record::RigSettings;
use record::{Fingerprint, Origin, Record, Track, Version};
pub use run::{
    Cost, Hired, ImageServices, PlannedUnit, RunOutcome, RunPlan, UnitEnd, UnitEvent, UnitFailure,
};

pub const DRAWING: &str = "drawing";
/// See-through's head cut-out, which only the person gives.
pub const HEAD: &str = "head";
pub const MOUTH_SHEET: &str = "mouth_sheet";
pub const CLOSED_EYES: &str = "closed_eyes";
pub const HEAD_GRAPH: &str = "head_graph";
pub const LAYER_INFO: &str = "layers/info";
/// The prefix of a layer's key, `layers/<tag>`.
pub const LAYERS: &str = "layers/";

const RECORD: &str = "job.json";
const CONTENT: &str = "content";
const DERIVED: &str = "derived";
const LOCK: &str = "lock";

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

/// A job's directory name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(String);

impl JobId {
    /// `None` for text no job is named by.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let safe = !text.is_empty()
            && text.len() <= 64
            && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
        safe.then(|| Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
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

/// A job as the list shows it, read without any image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSummary {
    pub id: JobId,
    pub name: String,
    pub created: SystemTime,
    pub changed: SystemTime,
    pub has_drawing: bool,
    pub has_layers: bool,
    /// The pictures with a current version.
    pub pictures: Vec<ExpressionArtKind>,
    /// When it was last rigged.
    pub rigged: Option<SystemTime>,
    /// Some reply was paid for, so deleting the job throws money away.
    pub paid: bool,
    /// The current drawing's version, to ask for its thumbnail.
    pub drawing_version: Option<u32>,
    /// The current layer set's layers that hold a picture, and its canvas,
    /// width by height.
    pub layers: Option<(usize, (usize, usize))>,
}

/// One row of [`CharacterJobs::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEntry {
    Job(JobSummary),
    /// A job directory whose record cannot be read; it can only be
    /// deleted.
    Unreadable(UnreadableJob),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableJob {
    /// The directory's name.
    pub id: JobId,
    /// Why, as one plain sentence.
    pub reason: String,
    /// The technical cause, for whoever looks into the folder.
    pub detail: String,
    pub dir: PathBuf,
}

/// Why a record cannot be read.
enum Unreadable {
    Missing,
    Io(io::Error),
    Newer(u64),
    Older(u64),
    Damaged(String),
}

impl Unreadable {
    /// A plain sentence, then the technical cause.
    fn words(&self) -> (&'static str, String) {
        match self {
            Self::Missing => ("Its record is missing.", format!("there is no {RECORD}")),
            Self::Io(e) => ("Its record cannot be opened.", e.to_string()),
            Self::Newer(format) => (
                "It was made by a newer Catchlight.",
                format!(
                    "record format {format}; this Catchlight reads {}",
                    record::FORMAT
                ),
            ),
            Self::Older(format) => (
                "It was made by an older Catchlight.",
                format!(
                    "record format {format}; this Catchlight reads {}",
                    record::FORMAT
                ),
            ),
            Self::Damaged(why) => ("Its record is damaged.", why.clone()),
        }
    }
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

/// A rigged job's model, to open as a session.
#[derive(Debug)]
pub struct Rigged {
    pub model: Model,
    /// The job's name, the model's name.
    pub name: String,
    /// What did not stop the rig but went unused, such as a head graph that
    /// could not be read.
    pub warnings: Vec<String>,
}

/// Layers the person gives, named as
/// [`catchlight_auto_rig::see_through::attachments`] names them: `psd`, or
/// `info` and each `texture:<layer>`, then any of `drawing`, `head`,
/// `mouth_sheet`, `closed_eyes` and `head_graph`.
#[derive(Debug, Clone, Default)]
pub struct GivenLayers {
    /// The PSD's or the folder's name, which a new job is named after.
    pub title: String,
    /// The PSD's file name or the folder's, recorded as where the layers
    /// came from.
    pub file_name: String,
    pub files: Vec<(String, Vec<u8>)>,
}

/// A snapshot of one job's record, read from disk.
#[derive(Debug, Clone)]
pub struct CharacterJob {
    id: JobId,
    record: Record,
}

fn time(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// A new job's id, which sorts by when it was made, and that time.
fn mint() -> Result<(JobId, u64), EditorError> {
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).map_err(|e| bad(e.to_string()))?;
    let stamp = now();
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    Ok((JobId(format!("{stamp:013x}-{suffix}")), stamp))
}

/// A record read from `bytes`, refused when another Catchlight's format.
fn parse_record(bytes: &[u8]) -> Result<Record, Unreadable> {
    let format = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| value.get("format")?.as_u64());
    match format {
        Some(format) if format > u64::from(record::FORMAT) => Err(Unreadable::Newer(format)),
        Some(format) if format < u64::from(record::FORMAT) => Err(Unreadable::Older(format)),
        _ => serde_json::from_slice(bytes).map_err(|e| Unreadable::Damaged(e.to_string())),
    }
}

fn bad(message: impl Into<String>) -> EditorError {
    EditorError::BadRequest(message.into())
}

const PLAIN: [&str; 5] = [DRAWING, HEAD, MOUTH_SHEET, CLOSED_EYES, HEAD_GRAPH];

impl CharacterJob {
    #[must_use]
    pub const fn id(&self) -> &JobId {
        &self.id
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.record.name
    }

    #[must_use]
    pub fn created(&self) -> SystemTime {
        time(self.record.created)
    }

    #[must_use]
    pub fn changed(&self) -> SystemTime {
        time(self.record.changed)
    }

    #[must_use]
    pub fn rigged(&self) -> Option<SystemTime> {
        self.record.rigged.map(time)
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

    /// Raised by every change to the job, here or in another process.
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
        for key in [HEAD, MOUTH_SHEET, CLOSED_EYES, HEAD_GRAPH] {
            let optional = matches!(key, HEAD | HEAD_GRAPH);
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

    /// Whether the job can be rigged: a layer set, mouth shapes and closed
    /// eyes.
    pub fn can_rig(&self) -> Result<(), String> {
        let record = &self.record;
        let mut missing = Vec::new();
        if record.current_set.is_none() {
            missing.push("layers");
        }
        if record.mouth_sheet.current.is_none() {
            missing.push("mouth shapes");
        }
        if record.closed_eyes.current.is_none() {
            missing.push("closed eyes");
        }
        match missing.as_slice() {
            [] => Ok(()),
            [one] => Err(format!("Rigging needs {one}.")),
            [rest @ .., last] => Err(format!("Rigging needs {} and {last}.", rest.join(", "))),
        }
    }

    fn summary(&self) -> JobSummary {
        let record = &self.record;
        JobSummary {
            id: self.id.clone(),
            name: record.name.clone(),
            created: self.created(),
            changed: self.changed(),
            has_drawing: record.drawing.current.is_some(),
            has_layers: record.current_set.is_some(),
            pictures: [
                (ExpressionArtKind::MouthSheet, &record.mouth_sheet),
                (ExpressionArtKind::ClosedEyes, &record.closed_eyes),
                (ExpressionArtKind::HeadGraph, &record.head_graph),
            ]
            .into_iter()
            .filter(|(_, track)| track.current.is_some())
            .map(|(kind, _)| kind)
            .collect(),
            rigged: self.rigged(),
            paid: !record.responses.is_empty(),
            drawing_version: record.drawing.current,
            layers: record.current_set().map(|set| {
                let held = set.layers.iter().filter(|l| l.track.current.is_some());
                (held.count(), (set.frame[1], set.frame[0]))
            }),
        }
    }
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

/// How many results each of the store's caches holds.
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
type Composed = (JobId, Fingerprint, usize);

/// The character jobs kept in one directory, one directory each.
#[derive(Debug)]
pub struct CharacterJobs {
    root: PathBuf,
    /// Which pictures each set of layers can be drawn from, as building
    /// the character to find out takes a while.
    drawable: Mutex<Recent<(JobId, Fingerprint), Availability>>,
    composed: Mutex<Recent<Composed, Vec<u8>>>,
}

/// This user's jobs directory: `jobs` beside the directory
/// [`user_kept_dir`](crate::user_kept_dir) names, under
/// `CATCHLIGHT_STATE_DIR` when it is set.
#[must_use]
pub fn user_jobs_dir() -> Option<PathBuf> {
    Some(crate::kept_store::user_state_dir(|name| std::env::var_os(name))?.join("jobs"))
}

fn named(path: &Path, e: io::Error) -> EditorError {
    EditorError::Io(io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

impl CharacterJobs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            drawable: Mutex::new(Recent::new(RECENT)),
            composed: Mutex::new(Recent::new(RECENT)),
        }
    }

    /// This user's, or `None` when the environment names no directory.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        Some(Self::new(user_jobs_dir()?))
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self, id: &JobId) -> PathBuf {
        self.root.join(&id.0)
    }

    /// Holds `id`'s lock file until the returned file is dropped, against
    /// this and every other process; refused once the job is deleted.
    fn hold(&self, id: &JobId) -> Result<File, EditorError> {
        let path = self.dir(id).join(LOCK);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path);
        let file = match file {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(bad(format!("there is no character job {id}")));
            }
            Err(e) => return Err(named(&path, e)),
        };
        file.lock().map_err(|e| named(&path, e))?;
        if !self.dir(id).join(RECORD).is_file() {
            return Err(bad(format!("there is no character job {id}")));
        }
        Ok(file)
    }

    fn read_record(&self, id: &JobId) -> Result<Record, EditorError> {
        self.record_of(id).map_err(|why| match why {
            Unreadable::Missing => bad(format!("there is no character job {id}")),
            Unreadable::Io(e) => named(&self.dir(id).join(RECORD), e),
            why => {
                let (reason, detail) = why.words();
                bad(format!(
                    "the character job {id} cannot be used. {reason} ({detail})"
                ))
            }
        })
    }

    fn record_of(&self, id: &JobId) -> Result<Record, Unreadable> {
        let path = self.dir(id).join(RECORD);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Unreadable::Missing),
            Err(e) => return Err(Unreadable::Io(e)),
        };
        parse_record(&bytes)
    }

    fn write_record(&self, id: &JobId, record: &Record) -> Result<(), EditorError> {
        let dir = self.dir(id);
        let path = dir.join(RECORD);
        let bytes = serde_json::to_vec_pretty(record).map_err(|e| bad(e.to_string()))?;
        std::fs::create_dir_all(&dir)
            .and_then(|()| atomic::write_durably(&path, &bytes))
            .map_err(|e| named(&path, e))
    }

    /// Reads, changes and writes `id`'s record, holding its lock. Nothing is
    /// written when `change` fails, but the content it put stays, unnamed.
    fn update<R>(
        &self,
        id: &JobId,
        change: impl FnOnce(&mut Record) -> Result<R, EditorError>,
    ) -> Result<R, EditorError> {
        let _held = self.hold(id)?;
        let mut record = self.read_record(id)?;
        let changed = change(&mut record)?;
        record.changed = now().max(record.changed);
        record.revision += 1;
        self.write_record(id, &record)?;
        Ok(changed)
    }

    /// Writes `bytes` among `id`'s content, once, and returns their name.
    /// Only called holding the job's lock, so it never brings a deleted
    /// job's directory back.
    fn put(&self, id: &JobId, bytes: &[u8]) -> Result<String, EditorError> {
        let hash = crate::lifecycle::sha256(bytes);
        let dir = self.dir(id).join(CONTENT);
        let path = dir.join(&hash);
        if !path.is_file() {
            match std::fs::create_dir(&dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                    return Err(named(&dir, e));
                }
                _ => {}
            }
            atomic::write_durably(&path, bytes).map_err(|e| named(&path, e))?;
        }
        Ok(hash)
    }

    fn content(&self, id: &JobId, hash: &str) -> Result<Vec<u8>, EditorError> {
        let path = self.dir(id).join(CONTENT).join(hash);
        std::fs::read(&path).map_err(|e| named(&path, e))
    }

    /// Starts an empty job named `name`.
    pub fn create(&self, name: &str) -> Result<JobId, EditorError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(bad("a character job needs a name"));
        }
        let (id, stamp) = mint()?;
        self.write_record(&id, &Record::new(name.to_owned(), stamp))?;
        Ok(id)
    }

    /// A new job for `drawing`, named after `file_name`'s stem.
    pub fn create_from_drawing(
        &self,
        drawing: &[u8],
        file_name: &str,
    ) -> Result<JobId, EditorError> {
        check_drawing(drawing)?;
        let id = self.create(&stem(file_name))?;
        if let Err(error) = self.give(&id, DRAWING, drawing, file_name) {
            let _ = self.delete(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// A new job for `layers`, named after their title.
    pub fn create_from_layers(&self, layers: &GivenLayers) -> Result<JobId, EditorError> {
        let id = self.create(&layers.title)?;
        if let Err(error) = self.give_layers(&id, layers) {
            let _ = self.delete(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// Every job, the most recently changed first, without reading any
    /// image; then every job directory whose record cannot be read, which
    /// may still hold paid replies.
    #[must_use]
    pub fn list(&self) -> Vec<JobEntry> {
        let (mut jobs, mut unreadable): (Vec<_>, Vec<_>) = (Vec::new(), Vec::new());
        for job in self.all() {
            match job {
                Ok(job) => jobs.push(job.summary()),
                Err(job) => unreadable.push(job),
            }
        }
        jobs.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| b.id.cmp(&a.id)));
        unreadable.sort_by(|a, b| a.id.cmp(&b.id));
        let jobs = jobs.into_iter().map(JobEntry::Job);
        jobs.chain(unreadable.into_iter().map(JobEntry::Unreadable))
            .collect()
    }

    fn all(&self) -> Vec<Result<CharacterJob, UnreadableJob>> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(root = %self.root.display(), "cannot list character jobs: {e}");
                }
                return Vec::new();
            }
        };
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                let id = JobId::parse(entry.file_name().to_str()?)?;
                match self.record_of(&id) {
                    Ok(record) => Some(Ok(CharacterJob { id, record })),
                    // A folder with nothing in it holds nothing to lose.
                    Err(Unreadable::Missing)
                        if std::fs::read_dir(entry.path())
                            .is_ok_and(|mut inside| inside.next().is_none()) =>
                    {
                        None
                    }
                    Err(why) => {
                        let (reason, detail) = why.words();
                        tracing::warn!(job = %id, "a character job cannot be read: {reason} {detail}");
                        Some(Err(UnreadableJob {
                            dir: self.dir(&id),
                            id,
                            reason: reason.to_owned(),
                            detail,
                        }))
                    }
                }
            })
            .collect()
    }

    /// The most recently changed job whose current drawing is `drawing`.
    #[must_use]
    pub fn find_by_drawing(&self, drawing: &[u8]) -> Option<JobId> {
        let hash = crate::lifecycle::sha256(drawing);
        self.all()
            .into_iter()
            .flatten()
            .filter(|job| {
                job.record
                    .drawing
                    .current()
                    .is_some_and(|v| v.content == hash)
            })
            .max_by_key(|job| job.record.changed)
            .map(|job| job.id)
    }

    pub fn open(&self, id: &JobId) -> Result<CharacterJob, EditorError> {
        Ok(CharacterJob {
            id: id.clone(),
            record: self.read_record(id)?,
        })
    }

    /// Removes the job and everything made for it, or the directory of a
    /// job whose record cannot be read. Its record goes first, holding its
    /// lock, so a change that comes after finds no job and writes nothing.
    pub fn delete(&self, id: &JobId) -> Result<(), EditorError> {
        let dir = self.dir(id);
        if !dir.exists() {
            return Ok(());
        }
        {
            let _held = self.hold(id).ok();
            let record = dir.join(RECORD);
            match std::fs::remove_file(&record) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(named(&record, e)),
                _ => {}
            }
        }
        match std::fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(named(&dir, e)),
            _ => Ok(()),
        }
    }

    /// Writes the job's record and content to a zip file at `to`, under one
    /// folder named after the job, holding its lock so no change tears it.
    /// Thumbnails stay behind, as they are made again on demand.
    pub fn export_zip(&self, id: &JobId, to: &Path) -> Result<(), EditorError> {
        let bytes = {
            let _held = self.hold(id)?;
            self.zip(id)?
        };
        atomic::write(to, &bytes).map_err(|e| named(to, e))
    }

    fn zip(&self, id: &JobId) -> Result<Vec<u8>, EditorError> {
        use zip::write::SimpleFileOptions;
        let failed = |e: zip::result::ZipError| bad(format!("cannot write the zip file: {e}"));
        let dir = self.dir(id);
        let mut files = vec![(RECORD.to_owned(), dir.join(RECORD))];
        let content = dir.join(CONTENT);
        match std::fs::read_dir(&content) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|e| named(&content, e))?;
                    if let Some(name) = entry.file_name().to_str() {
                        files.push((format!("{CONTENT}/{name}"), entry.path()));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(named(&content, e)),
        }
        files[1..].sort();
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, path) in files {
            // Content is mostly PNG, which deflate would not shrink.
            let method = if name == RECORD {
                zip::CompressionMethod::Deflated
            } else {
                zip::CompressionMethod::Stored
            };
            let bytes = std::fs::read(&path).map_err(|e| named(&path, e))?;
            zip.start_file(
                format!("{id}/{name}"),
                SimpleFileOptions::default().compression_method(method),
            )
            .map_err(failed)?;
            io::Write::write_all(&mut zip, &bytes).map_err(|e| named(&path, e))?;
        }
        Ok(zip.finish().map_err(failed)?.into_inner())
    }

    /// Adds the job a zip file from [`Self::export_zip`] holds, as a new job
    /// under a new id, so importing a job already kept makes a copy. The
    /// zip file is refused unless it holds only that job's record and the
    /// content it names, each content file's bytes matching its name.
    pub fn import_zip(&self, from: &Path) -> Result<JobId, EditorError> {
        let (id, _) = mint()?;
        std::fs::create_dir_all(&self.root).map_err(|e| named(&self.root, e))?;
        // A leading dot is no job's id, so the folder is never listed.
        let staging = self.root.join(format!(".import-{id}"));
        let unpacked = std::fs::create_dir(&staging)
            .map_err(|e| named(&staging, e))
            .and_then(|()| unpack(from, &staging));
        let moved = unpacked.and_then(|()| {
            let dir = self.dir(&id);
            std::fs::rename(&staging, &dir).map_err(|e| named(&dir, e))
        });
        match moved {
            Ok(()) => Ok(id),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                Err(error)
            }
        }
    }

    pub fn rename(&self, id: &JobId, name: &str) -> Result<(), EditorError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(bad("a character job needs a name"));
        }
        self.update(id, |record| {
            name.clone_into(&mut record.name);
            Ok(())
        })
    }

    /// The current drawing's bytes, for a thumbnail.
    pub fn drawing(&self, id: &JobId) -> Result<Option<Vec<u8>>, EditorError> {
        let record = self.read_record(id)?;
        record
            .drawing
            .current()
            .map(|version| self.content(id, &version.content))
            .transpose()
    }

    /// The bytes of `key`'s version `version`, else its current one. A
    /// layer's are its own box's; see [`Self::full_canvas_layer`].
    pub fn file_bytes(
        &self,
        id: &JobId,
        key: &str,
        version: Option<u32>,
    ) -> Result<Vec<u8>, EditorError> {
        let record = self.read_record(id)?;
        let track = record
            .track(key)
            .ok_or_else(|| bad(format!("this job has no file {key}")))?;
        let found = match version {
            Some(version) => track.version(version),
            None => track.current(),
        };
        let found = found.ok_or_else(|| bad(format!("{key} has no such version")))?;
        self.content(id, &found.content)
    }

    /// Makes `version` of `key` current again; a layer's within the current
    /// layer set.
    pub fn make_current(&self, id: &JobId, key: &str, version: u32) -> Result<(), EditorError> {
        self.update(id, |record| {
            let track = record
                .track_mut(key)
                .ok_or_else(|| bad(format!("this job has no file {key}")))?;
            if track.version(version).is_none() {
                return Err(bad(format!("{key} has no version {version}")));
            }
            track.current = Some(version);
            if !PLAIN.contains(&key) {
                self.check_current_set(id, record)?;
            }
            Ok(())
        })
    }

    /// Refuses a current layer set the rig could not read.
    fn check_current_set(&self, id: &JobId, record: &Record) -> Result<(), EditorError> {
        match record.current_set() {
            Some(set) => self.effective(id, set).map(|_| ()),
            None => Ok(()),
        }
    }

    pub fn make_set_current(&self, id: &JobId, set: u32) -> Result<(), EditorError> {
        self.update(id, |record| {
            if record.set(set).is_none() {
                return Err(bad(format!("this job has no layer set {set}")));
            }
            record.current_set = Some(set);
            self.check_current_set(id, record)
        })
    }

    /// Takes the person's file as `key`'s current version: any of the plain
    /// files, `layers/info` or one layer of the current set. A layer must be
    /// as large as the canvas, when it is cut to what it draws and placed
    /// where it was, or as large as the layer's current box, when it stays
    /// in that box. Giving bytes a version already holds makes that version
    /// current. Returns the current version.
    pub fn give(
        &self,
        id: &JobId,
        key: &str,
        bytes: &[u8],
        file_name: &str,
    ) -> Result<u32, EditorError> {
        let origin = Origin::Given {
            file_name: file_name.to_owned(),
        };
        if PLAIN.contains(&key) {
            match key {
                DRAWING => check_drawing(bytes)?,
                _ => check_picture(bytes, key)?,
            }
            return self.update(id, |record| {
                let content = self.put(id, bytes)?;
                let version = record.take_id();
                let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
                Ok(track.add(Version {
                    id: version,
                    at: now(),
                    content,
                    origin,
                    xyxy: None,
                }))
            });
        }
        self.update(id, |record| {
            let set = record.current_set().ok_or_else(|| {
                bad("there are no layers yet: give a layer set or split the drawing")
            })?;
            let (content, xyxy) = if key == LAYER_INFO {
                source::check_info(bytes, set.frame)?;
                (self.put(id, bytes)?, None)
            } else {
                let tag = key
                    .strip_prefix(LAYERS)
                    .filter(|tag| set.layer(tag).is_some());
                let tag = tag.ok_or_else(|| bad(format!("this job has no file {key}")))?;
                let current = self.layer_box(id, set, tag)?;
                let (bytes, xyxy) = source::placed_layer(bytes, key, set.frame, current)?;
                (self.put(id, &bytes)?, Some(xyxy))
            };
            let version = record.take_id();
            let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
            let current = track.add(Version {
                id: version,
                at: now(),
                content,
                origin,
                xyxy,
            });
            self.check_current_set(id, record)?;
            Ok(current)
        })
    }

    /// Takes the person's layers as a new current layer set, and the
    /// pictures given with them as their files' current versions.
    pub fn give_layers(&self, id: &JobId, layers: &GivenLayers) -> Result<u32, EditorError> {
        let given = source::GivenSet::read(layers)?;
        for (key, bytes) in &given.pictures {
            if *key == DRAWING {
                check_drawing(bytes)?;
            } else {
                check_picture(bytes, key)?;
            }
        }
        let origin = Origin::Given {
            file_name: layers.file_name.clone(),
        };
        let at = now();
        self.update(id, |record| {
            let mut contents = Vec::new();
            for (key, bytes) in &given.pictures {
                contents.push((*key, self.put(id, bytes)?));
            }
            let info = self.put(id, &given.info)?;
            let mut images = Vec::new();
            for (tag, png) in &given.images {
                images.push((tag.clone(), self.put(id, png)?));
            }
            let picture = given
                .picture
                .as_deref()
                .map(|png| self.put(id, png))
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
            let layers = images
                .into_iter()
                .map(|(tag, content)| record::Layer {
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
            });
            record.current_set = Some(set);
            self.check_current_set(id, record)?;
            Ok(set)
        })
    }

    /// The layer `tag` of the current set, placed on a transparent canvas
    /// as large as the set's, as a PNG: a copy to edit and give back.
    pub fn full_canvas_layer(&self, id: &JobId, tag: &str) -> Result<Vec<u8>, EditorError> {
        let record = self.read_record(id)?;
        let set = record
            .current_set()
            .ok_or_else(|| bad("there are no layers yet"))?;
        let layer = set
            .layer(tag)
            .ok_or_else(|| bad(format!("this job has no layer {tag:?}")))?;
        let version = layer.track.current();
        let version = version.ok_or_else(|| bad(format!("the layer {tag:?} is empty")))?;
        let at = match version.xyxy {
            Some(xyxy) => xyxy,
            None => self.layer_box(id, set, tag)?.unwrap_or_default(),
        };
        source::on_canvas(&self.content(id, &version.content)?, at, set.frame)
    }

    /// The box the current version of `tag` sits in, if it has one.
    fn layer_box(
        &self,
        id: &JobId,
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
        source::info_box(&self.content(id, &info.content)?, tag)
    }

    /// The layer set `set` composed back to front on a transparent canvas,
    /// scaled down to fit `max_side`, as a PNG. Kept in memory per set of
    /// layer versions.
    pub fn layer_set_picture(
        &self,
        id: &JobId,
        set: u32,
        max_side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        let record = self.read_record(id)?;
        let set = record
            .set(set)
            .ok_or_else(|| bad(format!("this job has no layer set {set}")))?;
        let fingerprint = set
            .fingerprint()
            .ok_or_else(|| bad("the layers have no info"))?;
        let cached = (id.clone(), fingerprint, max_side);
        if let Some(png) = lock(&self.composed).get(&cached) {
            return Ok(png);
        }
        let composed = self.effective(id, set)?.composed(max_side)?;
        let png = pil::encode_png(&composed).map_err(|e| crate::see_through::refused(&e))?;
        lock(&self.composed).put(cached, png.clone());
        Ok(png)
    }

    /// Version `version` of the image file `key`, else its current one,
    /// scaled down to fit `max_side`, as a PNG. Kept in the job's
    /// `derived/`, which is safe to delete.
    pub fn thumbnail(
        &self,
        id: &JobId,
        key: &str,
        version: Option<u32>,
        max_side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        if key == LAYER_INFO {
            return Err(bad("the layers' info is not a picture"));
        }
        let record = self.read_record(id)?;
        let track = record
            .track(key)
            .ok_or_else(|| bad(format!("this job has no file {key}")))?;
        let found = match version {
            Some(version) => track.version(version),
            None => track.current(),
        };
        let found = found.ok_or_else(|| bad(format!("{key} has no such version")))?;
        let side = max_side.max(1);
        let path = self
            .dir(id)
            .join(DERIVED)
            .join(format!("{}-{side}.png", found.content));
        if let Ok(png) = std::fs::read(&path) {
            return Ok(png);
        }
        let image = pil::decode_rgba(&self.content(id, &found.content)?)
            .map_err(|e| crate::see_through::refused(&e))?;
        let small = pil::thumbnail(&image, (side, side), pil::Filter::Lanczos);
        let png = pil::encode_png(&small).map_err(|e| crate::see_through::refused(&e))?;
        let _held = self.hold(id)?;
        std::fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|()| atomic::write(&path, &png))
            .map_err(|e| named(&path, e))?;
        Ok(png)
    }

    /// Sends `unit` `prompt` from now on. `None`, a blank prompt or the
    /// default brings back the default.
    pub fn set_prompt(
        &self,
        id: &JobId,
        unit: Unit,
        prompt: Option<&str>,
    ) -> Result<(), EditorError> {
        let prompt = prompt.filter(|p| !p.trim().is_empty() && *p != unit.default_prompt());
        self.update(id, |record| {
            match prompt {
                Some(prompt) => record.prompts.insert(unit, prompt.to_owned()),
                None => record.prompts.remove(&unit),
            };
            Ok(())
        })
    }

    /// Remembers what the next rig is built with.
    pub fn set_rig_settings(&self, id: &JobId, settings: RigSettings) -> Result<(), EditorError> {
        tuning_overrides(&settings.tuning).map_err(bad)?;
        self.update(id, |record| {
            record.rig = settings;
            Ok(())
        })
    }

    /// Rigs the job's current files with its rig settings.
    pub fn rig(&self, id: &JobId) -> Result<Rigged, EditorError> {
        self.rig_with(id, crate::see_through::user_face_landmarker)
    }

    /// [`Self::rig`], reading a head graph with the landmarker `landmarker`
    /// makes; it is only made for a head graph that decodes.
    pub fn rig_with(
        &self,
        id: &JobId,
        landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
    ) -> Result<Rigged, EditorError> {
        let job = self.open(id)?;
        job.can_rig().map_err(bad)?;
        let record = &job.record;
        let source = self.source(id, record)?;
        let read = |track: &Track| {
            track
                .current()
                .map(|version| self.content(id, &version.content))
                .transpose()
        };
        let art = catchlight_auto_rig::ExpressionArt {
            mouth_sheet: read(&record.mouth_sheet)?,
            closed_eyes: read(&record.closed_eyes)?,
        };
        let graph = read(&record.head_graph)?;
        let tuning = tuning_overrides(&record.rig.tuning).map_err(bad)?;
        let options = crate::see_through::rig_options(record.rig.options);
        let (model, warnings) = crate::see_through::rig_source(
            &source,
            &art,
            graph.as_deref(),
            options,
            tuning,
            landmarker,
        )?;
        self.update(id, |record| {
            record.rigged = Some(now());
            Ok(())
        })?;
        Ok(Rigged {
            model,
            name: record.name.clone(),
            warnings,
        })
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
        let cached = (job.id.clone(), fingerprint);
        let drawable = lock(&self.drawable).get(&cached);
        let drawable = drawable.unwrap_or_else(|| {
            let found = self.drawable(job);
            lock(&self.drawable).put(cached, found.clone());
            found
        });
        for (unit, available) in &mut units {
            if let Some((_, drawable)) = drawable.iter().find(|(u, _)| u == unit) {
                available.clone_from(drawable);
            }
        }
        units
    }

    fn drawable(&self, job: &CharacterJob) -> Availability {
        let requests = self
            .source(&job.id, &job.record)
            .and_then(|source| crate::see_through::art_requests_of(&source));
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

/// The most a zip file may unpack to.
const MOST_UNPACKED: u64 = 4 << 30;

/// Writes the job the zip file at `from` holds into `to`, checking it as
/// [`CharacterJobs::import_zip`] says.
fn unpack(from: &Path, to: &Path) -> Result<(), EditorError> {
    let file = File::open(from).map_err(|e| named(from, e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| bad(format!("{} is not a zip file ({e})", from.display())))?;
    let content = to.join(CONTENT);
    std::fs::create_dir(&content).map_err(|e| named(&content, e))?;
    let mut top: Option<String> = None;
    let mut record = None;
    let mut written = std::collections::HashSet::new();
    let mut left = MOST_UNPACKED;
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| bad(format!("the zip file cannot be read ({e})")))?;
        let raw = entry
            .name()
            .map_or_else(|_| "?".to_owned(), std::borrow::Cow::into_owned);
        let stray = || {
            bad(format!(
                "the zip file holds {raw}, which is not part of a character job"
            ))
        };
        let parts: Option<Vec<String>> = entry.enclosed_name().and_then(|path| {
            path.components()
                .map(|part| match part {
                    std::path::Component::Normal(part) => part.to_str().map(str::to_owned),
                    _ => None,
                })
                .collect()
        });
        let Some(parts) = parts.filter(|parts| !parts.is_empty()) else {
            return Err(stray());
        };
        if entry.is_symlink() {
            return Err(stray());
        }
        match &top {
            Some(top) if *top != parts[0] => {
                return Err(bad("the zip file holds more than one folder"));
            }
            Some(_) => {}
            None => top = Some(parts[0].clone()),
        }
        let named_hash = match &parts[1..] {
            _ if entry.is_dir() => continue,
            [file] if file == RECORD => None,
            [folder, hash] if folder == CONTENT && is_hash(hash) => Some(hash.clone()),
            _ => return Err(stray()),
        };
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(&mut entry, left + 1), &mut bytes)
            .map_err(|e| bad(format!("the zip file's {raw} cannot be read ({e})")))?;
        left = left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| bad("the zip file unpacks to more than 4 GiB"))?;
        match named_hash {
            None if record.is_some() => {
                return Err(bad(format!("the zip file holds two {RECORD}")));
            }
            None => record = Some(bytes),
            Some(hash) => {
                if crate::lifecycle::sha256(&bytes) != hash {
                    return Err(bad(format!(
                        "the zip file's {raw} is damaged: its bytes do not match its name"
                    )));
                }
                let path = content.join(&hash);
                atomic::write(&path, &bytes).map_err(|e| named(&path, e))?;
                written.insert(hash);
            }
        }
    }
    let Some(bytes) = record else {
        return Err(bad(format!(
            "the zip file holds no {RECORD}, so no character job"
        )));
    };
    let record = parse_record(&bytes).map_err(|why| {
        let (reason, detail) = why.words();
        bad(format!(
            "the character job in the zip file cannot be used. {reason} ({detail})"
        ))
    })?;
    if let Some(hash) = record
        .contents()
        .into_iter()
        .find(|hash| !written.contains(*hash))
    {
        return Err(bad(format!(
            "the zip file lacks content the job's record names ({hash})"
        )));
    }
    let path = to.join(RECORD);
    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| bad(e.to_string()))?;
    atomic::write_durably(&path, &bytes).map_err(|e| named(&path, e))
}

/// A content file's name: a SHA-256 in lowercase hex.
fn is_hash(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn stem(file_name: &str) -> String {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    if stem.trim().is_empty() {
        "character".to_owned()
    } else {
        stem.to_owned()
    }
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
