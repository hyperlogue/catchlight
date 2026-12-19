//! Creating characters as character jobs: every character started from a
//! drawing or from layers is kept, with each file it holds, every version
//! of it and every paid response, in the `.clp` Project of the model it
//! makes, which the person names before anything is made. The panel shows
//! the job of the shown tab's model: its files as a tree, previews and
//! replaces them, generates what is missing and rigs the job into that
//! model.
//!
//! The jobs are only touched on jobs: the panel keeps a snapshot of the
//! recent projects, of the selected job and of the previewed file's bytes,
//! and reads them again after every change it makes and whenever a
//! running unit ends.

mod drop;
mod layers;
mod view;
pub(crate) mod words;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    ApiKeySource, Command, ErrorCode, ExpressionArtKind, ImageService, JobServiceChoice,
    JobSettings, JobTuningValue, Reply, ResponseBody, RigOptions, SessionId,
};
use catchlight_editor_server::character_job::{
    self as host_job, CharacterJob, CharacterJobs, Cost, DRAWING, GivenLayers, ImageServices,
    LAYER_INFO, LAYERS, RigSettings, Rigged, RunPlan, RunRecord, RunState,
};
use catchlight_editor_server::recent::{RecentProject, RecentProjects};
use catchlight_editor_server::{Attachments, Editor, EditorError, Unit};

use crate::jobs::{JobId, JobKind};
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench, with_extension};
use drop::has_extension;
pub use drop::{DRAWING_EXTENSIONS, Dropped, opens_drawing, opens_layers, opens_model};
pub use view::*;
pub use words::Problem;

/// A character job is its model's: the session the model is open in.
pub type CharacterJobId = SessionId;

/// How often a run's times move.
const TICK: Duration = Duration::from_secs(1);

const NOT_A_SOURCE: &str = "Choose a drawing (PNG, JPG or WebP), a See-through PSD or a folder of layers with \
     info.json or layers.json.";

/// Why Generate waits while the job is read again or checked.
const CHECKING: &str = "Checking what can be generated…";

/// Why a run was refused before it asked for anything.
const JOB_CHANGED: &str = "This character changed since Generate was shown, so nothing was \
                           asked for. Check what Generate will do now and press it again.";

/// What a character not kept in a project yet is called.
const NEW_NAME: &str = "New character";
/// What a new character lacks for rigging, as the store says it of a job.
const DRAFT_RIG: &str = "Rigging needs layers.";

/// What is selected in the files tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    /// A file by its key: `drawing`, `layers/info`, `layers/<tag>`, `head`,
    /// `mouth_sheet`, `closed_eyes` or `head_graph`.
    File(String),
    /// The `layers` folder: the layer sets.
    Layers,
}

impl Target {
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::File(key) => key,
            Self::Layers => LAYERS,
        }
    }

    fn file(key: &str) -> Self {
        Self::File(key.to_owned())
    }
}

/// The panel's two steps: giving and generating the files, then rigging
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JobStep {
    #[default]
    Assets,
    Rig,
}

/// One of the rig's optional steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RigStep {
    Blush,
    HairShadow,
    ClothingShadows,
    TuneHair,
}

impl RigStep {
    pub const ALL: [Self; 4] = [
        Self::Blush,
        Self::HairShadow,
        Self::ClothingShadows,
        Self::TuneHair,
    ];

    const fn on(self, options: &mut RigOptions) -> &mut bool {
        match self {
            Self::Blush => &mut options.blush,
            Self::HairShadow => &mut options.hair_shadow,
            Self::ClothingShadows => &mut options.clothing_shadows,
            Self::TuneHair => &mut options.tune_hair,
        }
    }
}

/// The longest side a picture is decoded to for showing: a well on a
/// large display, at twice its size in points.
const SHOWN_SIDE: u32 = 1600;

/// A picture decoded for showing, no larger than 1600 pixels across.
#[derive(Clone)]
pub struct Picture {
    /// Which version of which file of which job: the same id is the same
    /// picture, so a view decodes it for drawing once.
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl Picture {
    /// Decodes `bytes` and makes it small enough to show; `None` for bytes
    /// that are no picture.
    #[must_use]
    pub fn decode(id: String, bytes: &[u8]) -> Option<Self> {
        let mut decoded = image::load_from_memory(bytes).ok()?;
        if decoded.width().max(decoded.height()) > SHOWN_SIDE {
            decoded = decoded.resize(
                SHOWN_SIDE,
                SHOWN_SIDE,
                image::imageops::FilterType::Triangle,
            );
        }
        let rgba = decoded.into_rgba8();
        Some(Self {
            id,
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw().into(),
        })
    }
}

impl Picture {
    /// The largest square from the top centre, at most `side` across: a
    /// tall figure's head rather than a speck of all of it.
    #[must_use]
    pub fn top_square(self, side: u32) -> Self {
        let square = self.width.min(self.height);
        if square == 0 {
            return self;
        }
        let Some(image) = image::RgbaImage::from_raw(self.width, self.height, self.rgba.to_vec())
        else {
            return self;
        };
        let left = (self.width - square) / 2;
        let mut cut = image::imageops::crop_imm(&image, left, 0, square, square).to_image();
        if square > side {
            cut = image::imageops::resize(&cut, side, side, image::imageops::FilterType::Triangle);
        }
        Self {
            id: self.id,
            width: cut.width(),
            height: cut.height(),
            rgba: cut.into_raw().into(),
        }
    }
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.width == other.width && self.height == other.height
    }
}

impl Eq for Picture {}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The previewed file's shown version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Image {
        picture: Picture,
        /// The extensions a saved copy takes, from what the bytes are.
        save_as: &'static [&'static str],
    },
    /// A file that is no picture the editor reads.
    Unreadable,
    /// `layers/info`.
    Text(String),
}

/// How a unit of a run is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitState {
    Waiting,
    Running {
        since: Instant,
    },
    Done {
        took: Duration,
    },
    Failed(Problem),
    /// Stopped before it started.
    Stopped,
    /// Not started, because a unit it needed failed.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selected {
    /// A new character not kept yet: giving it its first file asks where
    /// its project goes.
    Draft,
    Job(CharacterJobId),
}

/// What a new character starts from, kept while the person is asked where
/// its project goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// Files given as the selected file, or as layers; with the brief
    /// that hands them over, when one does.
    Files {
        target: Target,
        paths: Vec<PathBuf>,
        brief: Option<crate::panels::brief::NewBrief>,
    },
}

impl Start {
    /// The name the project is offered under.
    #[must_use]
    pub fn title(&self) -> String {
        let Self::Files { target, paths, .. } = self;
        let named = match target {
            Target::File(key) if key == DRAWING => paths.first().map(|p| file_stem(p)),
            Target::File(_) => None,
            Target::Layers => Some(file_stem(Path::new(&source_name(paths)))),
        };
        named
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| NEW_NAME.to_owned())
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
}

type Availability = Vec<(Unit, Result<(), String>)>;

/// The selected job as last read, and which units it can run.
#[derive(Debug, Clone)]
struct Loaded {
    job: CharacterJob,
    /// What the job's files alone say, read with it.
    recorded: Availability,
    /// What the store says once it has looked at the layers a picture is
    /// drawn from, which takes a while the first time; `None` until then.
    checked: Option<Availability>,
}

impl Loaded {
    fn available(&self, unit: Unit) -> Result<(), String> {
        self.checked
            .as_ref()
            .unwrap_or(&self.recorded)
            .iter()
            .find(|(u, _)| *u == unit)
            .map_or(Ok(()), |(_, available)| available.clone())
    }

    const fn checking(&self) -> bool {
        self.checked.is_none()
    }

    fn availability(&self) -> &Availability {
        self.checked.as_ref().unwrap_or(&self.recorded)
    }

    /// `target` holds a current version.
    fn holds(&self, target: &Target) -> bool {
        match target {
            Target::Layers => !self.job.missing(Unit::Face),
            Target::File(key) => self
                .job
                .file_of(key)
                .is_some_and(|file| file.current.is_some()),
        }
    }
}

/// What a read of the jobs found.
#[derive(Debug)]
struct Snapshot {
    list: Vec<RecentProject>,
    job: Option<Loaded>,
    target: Option<Target>,
    content: Option<Content>,
}

/// The longest side of a project's thumbnail in the list and of a
/// version's.
const THUMBNAIL_SIDE: usize = 96;
/// A list thumbnail is read this large so that the square cut from the top
/// of a tall figure still has [`THUMBNAIL_SIDE`] pixels across.
const LIST_READ_SIDE: usize = 4 * THUMBNAIL_SIDE;
/// The longest side of the layers' composite in the Rig tab's summary.
const SUMMARY_SIDE: usize = 160;

/// The pictures read after a snapshot, which may take a while: a layer set
/// is composed the first time it is shown.
#[derive(Debug, Default, Clone)]
struct Pictures {
    /// The job whose pictures these are, besides the list's thumbnails.
    job: Option<CharacterJobId>,
    /// Each recent project's drawing.
    thumbnails: Vec<(PathBuf, Picture)>,
    /// The picture last kept for the recent projects, by project.
    kept: Option<(PathBuf, String)>,
    /// Each layer set, small, while the layers folder shows.
    sets: Vec<(u32, Picture)>,
    /// The versions of the selected file.
    versions: Vec<(u32, Picture)>,
    /// The shown layer set, put together.
    composite: Option<(u32, Picture)>,
    /// The current layer set, small.
    summary: Option<Picture>,
}

impl Pictures {
    fn held(&self, id: &str) -> Option<Picture> {
        self.thumbnails
            .iter()
            .map(|(_, p)| p)
            .chain(self.versions.iter().map(|(_, p)| p))
            .chain(self.sets.iter().map(|(_, p)| p))
            .chain(self.composite.iter().map(|(_, p)| p))
            .chain(self.summary.iter())
            .find(|p| p.id == id)
            .cloned()
    }
}

/// What the job gives as `id`, decoded; `held` when it was read before.
fn picture_of(
    held: &Pictures,
    id: String,
    read: impl FnOnce() -> Result<Vec<u8>, EditorError>,
) -> Option<Picture> {
    if let Some(picture) = held.held(&id) {
        return Some(picture);
    }
    match read() {
        Ok(bytes) => Picture::decode(id, &bytes),
        Err(error) => {
            tracing::debug!("a job's picture cannot be shown: {error}");
            None
        }
    }
}

/// [`picture_of`], shaped by `shape` when it is read anew.
fn list_picture_of(
    held: &Pictures,
    id: String,
    shape: impl FnOnce(Picture) -> Picture,
    read: impl FnOnce() -> Result<Vec<u8>, EditorError>,
) -> Option<Picture> {
    if let Some(picture) = held.held(&id) {
        return Some(picture);
    }
    picture_of(held, id, read).map(shape)
}

/// A layer set's picture's id: a set's layers can change under the same
/// set id, and every change raises the job's revision.
fn set_id(job: &CharacterJob, set: u32) -> String {
    format!("{}/set/{set}/{}", job.id().0, job.revision())
}

fn current_set(job: &CharacterJob) -> Option<u32> {
    job.layer_sets()
        .iter()
        .find(|set| set.current)
        .map(|set| set.id)
}

/// Where the pictures are read from: the jobs, and the recent projects
/// with the project the loaded job is kept in.
struct Sources<'a> {
    jobs: CharacterJobs<'a>,
    recent: Option<&'a RecentProjects>,
    project: Option<PathBuf>,
}

/// Reads the pictures for the list and for `loaded`'s `target`, and keeps
/// the loaded job's drawing as its project's picture among the recent ones.
fn pictures_of(
    sources: &Sources<'_>,
    list: &[RecentProject],
    loaded: Option<&CharacterJob>,
    target: Option<&Target>,
    shown_set: Option<u32>,
    held: &Pictures,
) -> Pictures {
    let store = sources.jobs;
    let thumbnails = list
        .iter()
        .filter_map(|project| {
            let bytes = sources.recent?.picture(&project.path)?;
            let id = format!("recent/{}/{}", project.path.display(), stamp(&bytes));
            let square = |picture: Picture| picture.top_square(THUMBNAIL_SIDE as u32);
            let picture = list_picture_of(held, id, square, || Ok(bytes))?;
            Some((project.path.clone(), picture))
        })
        .collect();
    let kept = keep_recent_picture(sources, loaded, held);
    let Some(job) = loaded else {
        return Pictures {
            thumbnails,
            kept,
            ..Pictures::default()
        };
    };
    let id = *job.id();
    let versions = match target {
        Some(Target::File(key)) if key != LAYER_INFO => {
            job.file_of(key).map_or_else(Vec::new, |file| {
                file.versions
                    .iter()
                    .filter_map(|version| {
                        let name = format!("{}/{key}/{}@{THUMBNAIL_SIDE}", id.0, version.id);
                        let picture = picture_of(held, name, || {
                            store.thumbnail(id, key, Some(version.id), THUMBNAIL_SIDE)
                        })?;
                        Some((version.id, picture))
                    })
                    .collect()
            })
        }
        _ => Vec::new(),
    };
    let sets = job.layer_sets();
    let current = current_set(job);
    let small_sets = match target {
        Some(Target::Layers) => sets
            .iter()
            .filter_map(|set| {
                let name = format!("{}@{THUMBNAIL_SIDE}", set_id(job, set.id));
                let picture = picture_of(held, name, || {
                    store.layer_set_picture(id, set.id, THUMBNAIL_SIDE)
                })?;
                Some((set.id, picture))
            })
            .collect(),
        _ => Vec::new(),
    };
    let composite = match target {
        Some(Target::Layers) => shown_set
            .filter(|set| sets.iter().any(|s| s.id == *set))
            .or(current)
            .and_then(|set| {
                let name = format!("{}@{SHOWN_SIDE}", set_id(job, set));
                let picture = picture_of(held, name, || {
                    store.layer_set_picture(id, set, SHOWN_SIDE as usize)
                })?;
                Some((set, picture))
            }),
        _ => None,
    };
    let summary = current.and_then(|set| {
        let name = format!("{}@{SUMMARY_SIDE}", set_id(job, set));
        picture_of(held, name, || {
            store.layer_set_picture(id, set, SUMMARY_SIDE)
        })
    });
    Pictures {
        job: Some(id),
        thumbnails,
        kept,
        versions,
        sets: small_sets,
        composite,
        summary,
    }
}

/// A cheap fingerprint of `bytes`, so a picture read again is decoded
/// again only when it changed.
fn stamp(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Keeps the loaded job's drawing, small, as the picture of the project it
/// is kept in among the recent ones, once per drawing.
fn keep_recent_picture(
    sources: &Sources<'_>,
    loaded: Option<&CharacterJob>,
    held: &Pictures,
) -> Option<(PathBuf, String)> {
    let (Some(recent), Some(project), Some(job)) = (sources.recent, &sources.project, loaded)
    else {
        return held.kept.clone();
    };
    let Some(version) = job.file_of(DRAWING).and_then(|file| file.current) else {
        return held.kept.clone();
    };
    let id = format!("{}/{DRAWING}/{version}", job.id().0);
    if held.kept.as_ref() == Some(&(project.clone(), id.clone())) {
        return held.kept.clone();
    }
    let png = sources
        .jobs
        .thumbnail(*job.id(), DRAWING, Some(version), LIST_READ_SIDE);
    match png.map(|png| recent.set_picture(project, &png)) {
        Ok(Ok(())) => Some((project.clone(), id)),
        Ok(Err(error)) => {
            tracing::debug!("the recent project's picture cannot be kept: {error}");
            held.kept.clone()
        }
        Err(error) => {
            tracing::debug!("the drawing cannot be pictured: {error}");
            held.kept.clone()
        }
    }
}

/// Each unit of a run, the service it asks and how it goes.
type Units = Vec<(Unit, ImageService, UnitState)>;

/// The units of a run the host carries on, as the panel shows them.
fn units_of(state: &RunState) -> Units {
    state
        .units
        .iter()
        .map(|(unit, service, at)| {
            let shown = match at {
                host_job::UnitState::Waiting => UnitState::Waiting,
                host_job::UnitState::Running { since, .. } => UnitState::Running { since: *since },
                host_job::UnitState::Done { took } => UnitState::Done { took: *took },
                host_job::UnitState::Failed(failure) => {
                    UnitState::Failed(Problem::of(*unit, *service, failure.code, &failure.message))
                }
                host_job::UnitState::Stopped => UnitState::Stopped,
                host_job::UnitState::Skipped => UnitState::Skipped,
            };
            (*unit, *service, shown)
        })
        .collect()
}

fn records_of(record: &RunRecord) -> Units {
    units_of(&record.state())
}

/// A run going on one job, which the host carries on.
#[derive(Debug)]
struct Run {
    job: CharacterJobId,
    name: String,
    record: Arc<RunRecord>,
}

/// The latest run that ended, shown until dismissed or another starts.
#[derive(Debug, Clone)]
struct Ran {
    job: CharacterJobId,
    name: String,
    units: Units,
}

impl Ran {
    fn failed(&self) -> bool {
        self.units
            .iter()
            .any(|(_, _, state)| matches!(state, UnitState::Failed(_)))
    }
}

/// Which image model a service draws with, and where its key comes from;
/// never the key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ServiceKey {
    model: String,
    key: ApiKeySource,
}

#[derive(Clone, PartialEq, Eq)]
enum ModelChange {
    Model(String),
    Key(String),
    RemoveKey,
}

impl std::fmt::Debug for ModelChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model(model) => f.debug_tuple("Model").field(model).finish(),
            Self::Key(_) => f.write_str("Key(..)"),
            Self::RemoveKey => f.write_str("RemoveKey"),
        }
    }
}

const fn service_slot(service: ImageService) -> usize {
    match service {
        ImageService::OpenAi => 0,
        ImageService::Gemini => 1,
    }
}

pub const SERVICES: [ImageService; 2] = [ImageService::OpenAi, ImageService::Gemini];

#[derive(Debug, Default)]
struct Keys {
    /// Each service's settings, by [`SERVICES`].
    models: [Option<ServiceKey>; 2],
    /// A service refused its saved key, until another is saved.
    refused: [bool; 2],
    changes: Vec<(ImageService, ModelChange)>,
    changing: bool,
}

/// The Rig tab's fields, as the person edits them.
#[derive(Debug)]
struct RigForm {
    /// The job the form was filled from.
    job: Option<CharacterJobId>,
    options: RigOptions,
    /// Each tuning value as typed, by key.
    tuning: Vec<(String, String)>,
    show_tuning: bool,
    filter: String,
    rigging: bool,
    error: Option<String>,
    saving: bool,
    /// Settings changed while a write went: write again after it.
    again: bool,
}

impl Default for RigForm {
    fn default() -> Self {
        Self {
            job: None,
            options: RigSettings::default().options,
            tuning: Vec::new(),
            show_tuning: false,
            filter: String::new(),
            rigging: false,
            error: None,
            saving: false,
            again: false,
        }
    }
}

impl RigForm {
    fn fill(&mut self, job: &CharacterJob) {
        let settings = job.rig_settings();
        *self = Self {
            job: Some(*job.id()),
            options: settings.options,
            tuning: settings
                .tuning
                .iter()
                .map(|(key, value)| (key.clone(), value.to_string()))
                .collect(),
            show_tuning: self.show_tuning,
            filter: std::mem::take(&mut self.filter),
            ..Self::default()
        };
    }

    fn text(&self, key: &str) -> &str {
        self.tuning
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, text)| text.as_str())
    }

    /// The settings as typed, or the first tuning value that is not one.
    fn settings(&self) -> Result<RigSettings, String> {
        let mut tuning = Vec::new();
        for (key, text) in &self.tuning {
            if let Some(value) = tuning_value(key, text)? {
                tuning.push((key.clone(), value));
            }
        }
        Ok(RigSettings {
            options: self.options,
            tuning,
        })
    }
}

/// A tuning value as typed: `None` for blank or the default, which is no
/// override.
fn tuning_value(key: &str, text: &str) -> Result<Option<f64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value: f64 = text
        .parse()
        .map_err(|_| format!("{key}: “{text}” is not a number"))?;
    host_job::tuning_value(key, value)
}

/// The settings `settings` keeps, all of them, as the protocol sets them.
fn job_settings(settings: &RigSettings) -> JobSettings {
    let options = settings.options;
    JobSettings {
        blush: Some(options.blush),
        hair_shadow: Some(options.hair_shadow),
        clothing_shadows: Some(options.clothing_shadows),
        tune_hair: Some(options.tune_hair),
        tuning_reset: true,
        tuning: settings
            .tuning
            .iter()
            .map(|(key, value)| JobTuningValue {
                key: key.clone(),
                value: Some(*value),
            })
            .collect(),
        ..JobSettings::default()
    }
}

/// What the host answers `command` with, or why it refused.
fn ask(host: &Editor, command: Command) -> Result<ResponseBody, String> {
    ask_with(host, command, Attachments::none())
}

fn ask_with(
    host: &Editor,
    command: Command,
    attachments: Attachments,
) -> Result<ResponseBody, String> {
    match host
        .handle_with(crate::host::by_person(0, command), attachments)
        .0
    {
        Reply::Ok { body, .. } => Ok(body),
        Reply::Err { message, .. } => Err(message),
        other => Err(format!("the host answered {other:?}")),
    }
}

/// The layers `given` holds, as the protocol takes them.
fn layer_attachments(given: &GivenLayers) -> Attachments {
    given.files.iter().cloned().collect()
}

/// A unit's prompt as it is being edited, kept here until it is saved.
#[derive(Debug, Clone)]
struct PromptDraft {
    job: CharacterJobId,
    unit: Unit,
    text: String,
}

/// The character jobs panel's state: the job of one session's model,
/// which rigging fills.
#[derive(Debug)]
pub struct JobPanel {
    open: bool,
    /// Where the recent projects are listed; `None` lists none.
    recent: Option<Arc<RecentProjects>>,
    list: Vec<RecentProject>,
    listed: bool,
    selected: Option<Selected>,
    job: Option<Loaded>,
    target: Option<Target>,
    expanded: bool,
    step: JobStep,
    /// The recent projects' own dialog shows; never with the steps' one.
    recent_open: bool,
    content: Option<Content>,
    /// The version of the selected file shown, when it is not the current
    /// one.
    viewing: Option<u32>,
    /// The layer set picked out in the layers folder, when it is not the
    /// current one.
    viewing_set: Option<u32>,
    /// "Generate again…" was pressed on the held file.
    regenerate: bool,
    /// The units ticked by hand.
    chosen: BTreeSet<Unit>,
    /// The person ticked or unticked something since the ticks were last
    /// chosen for them.
    ticks_touched: bool,
    /// Files dropped before there was a file to give them to.
    dropped: Option<Vec<PathBuf>>,
    /// Thumbnails and composites, read after the snapshot.
    pictures: Pictures,
    /// The service the person chose for each picture, by [`Unit::ALL`]'s
    /// order; unchosen, [`JobPanel::default_service`].
    picture_services: [Option<ImageService>; 3],
    prompt: Option<PromptDraft>,
    run: Option<Run>,
    ran: Option<Ran>,
    form: RigForm,
    keys: Keys,
    /// Jobs reading or changing the jobs.
    busy: usize,
    /// Of those, the checks of what can be generated.
    checks: usize,
    /// The job and revision whose check goes now, and the last one checked:
    /// a snapshot of the same record is not checked twice.
    checking: Option<(CharacterJobId, u64)>,
    checked_for: Option<(CharacterJobId, u64)>,
    /// Counts reads of the jobs; only the latest one's snapshot is shown.
    loads: u64,
    error: Option<String>,
    /// Rigging again waits for the person to say the hand edits it
    /// replaces may go.
    confirm_rig: bool,
    /// When the views were last told a run's time moved.
    ticked: Option<Instant>,
    /// The host told the shown job changed, so the snapshot is read again.
    stale: bool,
    /// The image models were read since the panel first opened.
    keys_read: bool,
}

impl Default for JobPanel {
    fn default() -> Self {
        Self {
            open: false,
            recent: None,
            list: Vec::new(),
            listed: false,
            selected: None,
            job: None,
            target: None,
            expanded: true,
            step: JobStep::Assets,
            recent_open: false,
            content: None,
            viewing: None,
            viewing_set: None,
            regenerate: false,
            chosen: BTreeSet::new(),
            ticks_touched: false,
            dropped: None,
            pictures: Pictures::default(),
            picture_services: [None; 3],
            prompt: None,
            run: None,
            ran: None,
            form: RigForm::default(),
            keys: Keys::default(),
            busy: 0,
            checks: 0,
            checking: None,
            checked_for: None,
            loads: 0,
            error: None,
            confirm_rig: false,
            ticked: None,
            stale: false,
            keys_read: false,
        }
    }
}

const fn picture_slot(unit: Unit) -> Option<usize> {
    match unit {
        Unit::MouthSheet => Some(0),
        Unit::ClosedEyes => Some(1),
        Unit::HeadGraph => Some(2),
        Unit::Body | Unit::Face => None,
    }
}

/// The units pre-ticked when `target` is selected: for a held file, the
/// one that makes it again; else what a run of the whole job asks for, so
/// the common path is one click.
fn default_ticks(target: Option<&Target>, loaded: Option<&Loaded>) -> BTreeSet<Unit> {
    let (Some(target), Some(loaded)) = (target, loaded) else {
        return BTreeSet::new();
    };
    let target = match target {
        Target::File(key) if key.starts_with(LAYERS) => &Target::Layers,
        target => target,
    };
    if loaded.holds(target) {
        let makers = match target {
            Target::Layers => vec![Unit::Face],
            Target::File(key) => Unit::making(key),
        };
        return makers
            .into_iter()
            .filter(|unit| loaded.available(*unit).is_ok())
            .collect();
    }
    loaded
        .job
        .whole(loaded.availability())
        .into_iter()
        .collect()
}

/// The file selected when a job is first shown: the first one it still
/// needs, the drawing only while it has no layers, else its layers.
fn default_target(job: &CharacterJob) -> Target {
    let layered = job.layer_sets().iter().any(|set| set.current);
    job.files()
        .into_iter()
        .filter(|file| !(layered && file.key == DRAWING))
        .find(|file| file.current.is_none() && !file.optional)
        .map_or(Target::Layers, |file| {
            if file.key.starts_with(LAYERS) {
                Target::Layers
            } else {
                Target::File(file.key)
            }
        })
}

fn has_target(job: &CharacterJob, target: &Target) -> bool {
    match target {
        Target::Layers => true,
        Target::File(key) => job.file_of(key).is_some(),
    }
}

/// The bytes of `target`'s version `viewing` when it has one, else of its
/// current version.
fn content_of(
    store: CharacterJobs<'_>,
    job: &CharacterJob,
    target: &Target,
    viewing: Option<u32>,
) -> Option<Content> {
    let Target::File(key) = target else {
        return None;
    };
    let file = job.file_of(key)?;
    let version = viewing
        .filter(|v| file.versions.iter().any(|version| version.id == *v))
        .or(file.current)?;
    match store.file_bytes(*job.id(), key, Some(version)) {
        Ok(bytes) if key == LAYER_INFO => {
            Some(Content::Text(String::from_utf8_lossy(&bytes).into_owned()))
        }
        Ok(bytes) => Some(
            Picture::decode(format!("{}/{key}/{version}", job.id().0), &bytes).map_or(
                Content::Unreadable,
                |picture| Content::Image {
                    picture,
                    save_as: save_extensions(key, &bytes),
                },
            ),
        ),
        Err(error) => {
            tracing::warn!(job = job.id().0, key, "cannot read a job's file: {error}");
            None
        }
    }
}

/// Reads the recent projects and the job `id`, with `target`'s bytes,
/// else the job's first file it needs.
fn snapshot(
    store: CharacterJobs<'_>,
    recent: Option<&RecentProjects>,
    id: Option<&CharacterJobId>,
    target: Option<Target>,
    viewing: Option<u32>,
) -> Snapshot {
    let list = recent.map_or_else(Vec::new, RecentProjects::list);
    let empty = |list, target| Snapshot {
        list,
        job: None,
        target,
        content: None,
    };
    let Some(&id) = id else {
        return empty(list, target);
    };
    let job = match store.open(id) {
        Ok(job) => job,
        Err(error) => {
            tracing::debug!(job = id.0, "the selected job is gone: {error}");
            return empty(list, None);
        }
    };
    let recorded = job.units();
    let target = target
        .filter(|target| has_target(&job, target))
        .unwrap_or_else(|| default_target(&job));
    let content = content_of(store, &job, &target, viewing);
    Snapshot {
        list,
        job: Some(Loaded {
            job,
            recorded,
            checked: None,
        }),
        target: Some(target),
        content,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// The PSD's or the folder's name among `paths`, which layers given from
/// them are recorded as coming from.
pub(crate) fn source_name(paths: &[PathBuf]) -> String {
    if let Some(psd) = paths.iter().find(|p| has_extension(p, "psd")) {
        return file_name(psd);
    }
    if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
        return file_name(dir);
    }
    let info = paths
        .iter()
        .find(|p| file_name(p) == "info.json" || file_name(p) == "layers.json");
    if let Some(folder) = info.and_then(|info| info.parent()) {
        return file_name(folder);
    }
    paths.first().map_or_else(String::new, |p| file_name(p))
}

/// Reads See-through's layers among `paths`, with the pictures found
/// beside them, as a job takes them. Runs on a job.
fn read_layers(paths: &[PathBuf]) -> Result<GivenLayers, String> {
    let found = layers::read(paths)?;
    let mut files: Vec<(String, Vec<u8>)> = found
        .layers
        .artwork
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.to_vec()))
        .collect();
    for (kind, bytes, _) in &found.beside {
        let name = match kind {
            ExpressionArtKind::MouthSheet => "mouth_sheet",
            ExpressionArtKind::ClosedEyes => "closed_eyes",
            ExpressionArtKind::HeadGraph => "head_graph",
        };
        files.push((name.to_owned(), bytes.to_vec()));
    }
    Ok(GivenLayers {
        file_name: source_name(paths),
        files,
    })
}

/// What a change to the jobs does with the selection once it is done.
enum Then {
    Stay,
    /// A new character's session, kept in the project at the key, titled.
    Started(CharacterJobId, String, String),
}

impl JobPanel {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The recent projects' own dialog shows.
    #[must_use]
    pub const fn is_recent_open(&self) -> bool {
        self.recent_open
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// The selected job's id, once it is kept.
    #[must_use]
    pub const fn selected(&self) -> Option<&CharacterJobId> {
        match &self.selected {
            Some(Selected::Job(id)) => Some(id),
            _ => None,
        }
    }

    /// The selected file or folder.
    #[must_use]
    pub const fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// Jobs still reading or changing the jobs.
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.busy > 0
    }

    /// The person's choice here, else the job's own, else the default.
    fn service_of(&self, unit: Unit) -> ImageService {
        picture_slot(unit).map_or(ImageService::Gemini, |at| {
            self.picture_services[at]
                .or_else(|| self.loaded_job()?.job.chosen_service(unit))
                .unwrap_or_else(|| self.default_service())
        })
    }

    /// Gemini, which splits anyway, so one key does everything, unless
    /// only the other service has a key.
    fn default_service(&self) -> ImageService {
        let keyed = |service: ImageService| {
            let at = service_slot(service);
            !self.keys.refused[at]
                && self.keys.models[at].as_ref().is_some_and(|model| {
                    matches!(model.key, ApiKeySource::Saved | ApiKeySource::Environment)
                })
        };
        if keyed(ImageService::OpenAi) && !keyed(ImageService::Gemini) {
            ImageService::OpenAi
        } else {
            ImageService::Gemini
        }
    }

    fn loaded_job(&self) -> Option<&Loaded> {
        let id = self.selected()?;
        self.job.as_ref().filter(|loaded| loaded.job.id() == id)
    }

    /// The ticked units with those they bring into a run.
    fn closure(&self) -> Vec<Unit> {
        let chosen: Vec<Unit> = self.chosen.iter().copied().collect();
        self.loaded_job()
            .map_or_else(Vec::new, |loaded| loaded.job.closure(&chosen))
    }

    /// The ticked units, each with the service it is asked with.
    fn asked(&self) -> Vec<(Unit, ImageService)> {
        self.chosen
            .iter()
            .map(|&unit| (unit, self.service_of(unit)))
            .collect()
    }

    /// What Generate would run, as the job plans it; `None` while a
    /// ticked unit cannot run.
    fn plan(&self) -> Option<RunPlan> {
        self.loaded_job()?.job.plan(&self.asked()).ok()
    }

    /// The paid requests `unit` makes in `plan`; one when nothing is
    /// planned.
    fn requests(unit: Unit, plan: Option<&RunPlan>) -> usize {
        plan.and_then(|plan| plan.units.iter().find(|planned| planned.unit == unit))
            .map_or(1, |planned| usize::from(planned.cost == Cost::Paid))
    }

    /// The services `plan` pays.
    fn paid_services(plan: Option<&RunPlan>) -> Vec<ImageService> {
        let mut services = Vec::new();
        for planned in plan.map_or(&[][..], |plan| &plan.units) {
            if planned.cost == Cost::Paid && !services.contains(&planned.service) {
                services.push(planned.service);
            }
        }
        services
    }

    /// Why Generate cannot run now.
    fn generate_blocked(&self) -> Option<String> {
        if let Some(run) = &self.run {
            return Some(if self.selected() == Some(&run.job) {
                "Generating…".to_owned()
            } else {
                format!(
                    "{} is generating; one character generates at a time.",
                    run.name
                )
            });
        }
        let Some(loaded) = self.loaded_job() else {
            return Some("Choose a drawing first.".to_owned());
        };
        if self.busy() || loaded.checking() {
            return Some(CHECKING.to_owned());
        }
        let closure = self.closure();
        if closure.is_empty() {
            return Some("Tick what to generate.".to_owned());
        }
        for &unit in &closure {
            if let Err(why) = loaded.available(unit) {
                return Some(why);
            }
        }
        if self.keys.changing {
            return Some("Saving the key…".to_owned());
        }
        let plan = match loaded.job.plan(&self.asked()) {
            Ok(plan) => plan,
            Err(why) => return Some(why),
        };
        for service in Self::paid_services(Some(&plan)) {
            match self.key_state(service) {
                KeyState::Unknown => return Some("Reading the image model…".to_owned()),
                KeyState::Connect(_) => {
                    return Some(format!("Connect {} first.", words::service_name(service)));
                }
                _ => {}
            }
        }
        None
    }

    fn running_on(&self, id: &CharacterJobId) -> bool {
        self.run.as_ref().is_some_and(|run| &run.job == id)
    }

    /// The prompt open for editing on the selected job.
    fn open_prompt(&self) -> Option<&PromptDraft> {
        let selected = self.selected()?;
        self.prompt.as_ref().filter(|draft| &draft.job == selected)
    }

    /// Why the selected job's prompts cannot change now.
    fn prompt_blocked(&self) -> Option<String> {
        let selected = self.selected()?;
        self.running_on(selected)
            .then(|| words::PROMPT_WHILE_GENERATING.to_owned())
    }
}

impl Workbench {
    #[must_use]
    pub const fn job_panel(&self) -> &JobPanel {
        &self.character_jobs
    }

    fn panel(&mut self) -> &mut JobPanel {
        self.changes.bump();
        &mut self.character_jobs
    }

    /// Lists recent projects from `recent`, and keeps them there as they
    /// are opened and saved; `None`, the default, lists none. The Editor
    /// gives [`RecentProjects::for_user`]; tests a temporary folder.
    pub fn set_recent_projects(&mut self, recent: Option<RecentProjects>) {
        self.panel().recent = recent.map(Arc::new);
    }

    /// Puts something else in front of the paid image models; tests stand
    /// in for them here. Unset, runs ask the host's image model with the
    /// person's keys.
    pub fn set_image_services(&mut self, services: Arc<dyn ImageServices>) {
        self.host().set_image_services(services);
    }

    /// Puts the `.clp` at `key`, as `name`, first among the recent
    /// projects.
    pub(crate) fn remember_project(&mut self, key: &str, name: &str) {
        let Some(recent) = self.character_jobs.recent.clone() else {
            return;
        };
        let path = PathBuf::from(key);
        let at = std::time::SystemTime::now();
        if let Err(error) = recent.opened(&path, name, at) {
            tracing::warn!("the recent projects cannot be kept: {error}");
        }
    }

    /// The session whose job the panel shows when it opens: the one whose
    /// run goes, else the shown tab's if its model has a job.
    fn bound_job(&self) -> Option<CharacterJobId> {
        if let Some(run) = &self.character_jobs.run {
            return Some(run.job);
        }
        let active = self.active()?;
        self.host()
            .character_jobs()
            .has(active)
            .unwrap_or(false)
            .then_some(active)
    }

    /// Opens the panel on the shown tab's job, reading it again; on the job
    /// whose run goes, if one does. A tab whose model has no job offers to
    /// start a new character in a project of its own. The recent projects'
    /// dialog gives way to it.
    pub fn open_character_jobs(&mut self) {
        let bound = self.bound_job();
        let panel = self.panel();
        panel.open = true;
        panel.recent_open = false;
        panel.confirm_rig = false;
        match bound {
            Some(job) => {
                if panel.selected() != Some(&job) {
                    self.select_character_job(&job);
                }
            }
            None => {
                if panel.selected != Some(Selected::Draft) {
                    self.new_character_job();
                }
            }
        }
        if !self.character_jobs.keys_read {
            self.character_jobs.keys_read = true;
            self.refresh_job_image_models();
        }
        self.reload_jobs();
    }

    /// Opens the panel on a new character from the drawing or the layers
    /// among `paths`, as the window's entry points hand them over: first it
    /// asks where the character's project goes.
    pub fn open_character_jobs_with(&mut self, paths: Vec<PathBuf>) -> Result<(), Refusal> {
        self.open_character_jobs();
        let target = if opens_drawing(&paths).is_some() {
            Target::file(DRAWING)
        } else if opens_layers(&paths) {
            Target::Layers
        } else {
            let panel = self.panel();
            panel.error = Some(NOT_A_SOURCE.to_owned());
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_A_SOURCE));
        };
        let paths = match &target {
            Target::File(_) => opens_drawing(&paths)
                .map(Path::to_path_buf)
                .into_iter()
                .collect(),
            Target::Layers => paths,
        };
        self.new_character_job();
        self.panel().target = Some(target.clone());
        self.ask_character_location(Start::Files {
            target,
            paths,
            brief: None,
        });
        Ok(())
    }

    /// Asks where a new character's project goes; the answer starts it.
    pub(crate) fn ask_character_location(&mut self, start: Start) {
        self.changes.bump();
        self.prompts_mut().ask(
            crate::prompts::PromptKind::CharacterLocation {
                title: start.title(),
                start,
            },
            crate::prompts::Then::Nothing,
        );
    }

    /// Starts the character `start` gives in a new project at `path`: a
    /// session titled after the file, kept there, with its job made from
    /// what was given. Nothing is left behind when it cannot be made.
    pub(crate) fn start_character(&mut self, path: &Path, start: Start) -> Result<JobId, Refusal> {
        let placed = with_extension(path, "clp", |_| {
            "A character is kept in a .clp project; choose a name ending in .clp.".to_owned()
        })
        .and_then(|path| Ok((self.granted(&path)?, path)));
        let (key, path) = placed.inspect_err(|refusal| {
            self.panel().error = Some(refusal.message.clone());
            self.brief_failed(&refusal.message);
        })?;
        let title = file_stem(&path);
        Ok(self.change_jobs("Starting a character", true, move |host| {
            let made = start_in(host, &key, &title, &start)?;
            Ok(Then::Started(made, key, title))
        }))
    }

    /// Hides the panel; a run carries on, and the chip stands for it.
    pub fn close_character_jobs(&mut self) {
        let panel = self.panel();
        panel.open = false;
        panel.confirm_rig = false;
    }

    /// Runs `change` on the jobs on a job, then reads the snapshot again:
    /// of the job it selects, else of the one selected now. A snapshot
    /// overtaken by a later read is dropped and read again.
    fn change_jobs(
        &mut self,
        label: &str,
        mutates: bool,
        change: impl FnOnce(&Editor) -> Result<Then, String> + Send + 'static,
    ) -> JobId {
        let panel = self.panel();
        panel.busy += 1;
        panel.loads += 1;
        if mutates {
            panel.error = None;
        }
        let seq = panel.loads;
        let selected = panel.selected().cloned();
        let target = panel.target.clone();
        let viewing = panel.viewing;
        let recent = panel.recent.clone();
        self.spawn_job_or(
            JobKind::CharacterJob,
            label,
            None,
            move |host| match change(host) {
                Ok(then) => {
                    let (id, target, viewing) = match &then {
                        Then::Started(id, ..) => (Some(*id), None, None),
                        Then::Stay => (selected, target, viewing),
                    };
                    let jobs = host.character_jobs();
                    let snapshot = snapshot(jobs, recent.as_deref(), id.as_ref(), target, viewing);
                    (Ok(then), Some(snapshot))
                }
                Err(error) => (Err(error), None),
            },
            move |workbench, (changed, snapshot)| {
                workbench.jobs_changed(seq, mutates, changed, snapshot);
            },
            move |workbench, failure| workbench.jobs_changed(seq, mutates, Err(failure), None),
        )
    }

    fn jobs_changed(
        &mut self,
        seq: u64,
        mutates: bool,
        changed: Result<Then, String>,
        snapshot: Option<Snapshot>,
    ) {
        let panel = self.panel();
        panel.busy -= 1;
        let then = match changed {
            Ok(then) => then,
            Err(error) => {
                self.brief_failed(&error);
                let panel = self.panel();
                panel.error = Some(error);
                if mutates {
                    self.reload_jobs();
                }
                return;
            }
        };
        let Some(snapshot) = snapshot else {
            return;
        };
        if seq != panel.loads {
            // A later read is on its way; it may have read before this
            // change was written.
            if mutates {
                self.reload_jobs();
            }
            return;
        }
        match then {
            Then::Stay => {}
            Then::Started(id, key, title) => {
                panel.selected = Some(Selected::Job(id));
                panel.step = JobStep::Assets;
                panel.form = RigForm::default();
                self.remember_project(&key, &title);
                self.brief_started();
                if let Err(refusal) = self.show(id) {
                    self.notify(NoticeLevel::Error, Some(id), refusal.message);
                }
            }
        }
        self.apply_snapshot(snapshot);
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        let panel = self.panel();
        panel.list = snapshot.list;
        panel.listed = true;
        let Some(Selected::Job(id)) = panel.selected.clone() else {
            panel.job = None;
            // The recent projects' pictures, beside a new character.
            self.read_pictures();
            return;
        };
        let Some(loaded) = snapshot.job.filter(|loaded| loaded.job.id() == &id) else {
            panel.selected = None;
            panel.job = None;
            panel.target = None;
            panel.content = None;
            panel.viewing = None;
            panel.viewing_set = None;
            self.read_pictures();
            return;
        };
        let mut loaded = loaded;
        let same = panel.job.as_ref().filter(|was| was.job.id() == &id);
        // What was checked of the same job shows while it is checked again,
        // rather than blanking; Generate waits for the new check.
        loaded.checked = same.and_then(|was| was.checked.clone());
        let other_job = same.is_none();
        let moved = panel.target != snapshot.target || other_job;
        if panel.form.job.as_ref() != Some(&id) {
            panel.form.fill(&loaded.job);
        }
        panel.job = Some(loaded);
        panel.target = snapshot.target;
        panel.content = snapshot.content;
        if other_job {
            // A selection below a long layer list would show nothing that
            // is selected.
            panel.expanded = panel
                .target
                .as_ref()
                .is_none_or(|target| target.key().starts_with(LAYERS));
        }
        if moved {
            panel.chosen = default_ticks(panel.target.as_ref(), panel.job.as_ref());
            panel.ticks_touched = false;
            panel.viewing = None;
            panel.viewing_set = None;
        }
        // A file changed elsewhere can leave the job short of what rigging
        // needs; its steps go back to the files.
        if panel.step == JobStep::Rig
            && !panel.form.rigging
            && panel.loaded_job().is_some_and(|l| l.job.can_rig().is_err())
        {
            panel.step = JobStep::Assets;
        }
        self.check_units();
        self.read_pictures();
        self.give_dropped();
    }

    /// Reads the thumbnails and the composites the snapshot shows.
    fn read_pictures(&mut self) {
        let panel = &self.character_jobs;
        let recent = panel.recent.clone();
        let project = panel
            .loaded_job()
            .and_then(|loaded| self.tab(*loaded.job.id()).ok())
            .and_then(|tab| tab.file.clone())
            .filter(|file| has_extension(Path::new(file), "clp"))
            .map(PathBuf::from);
        let list = panel.list.clone();
        let job = panel.loaded_job().map(|loaded| loaded.job.clone());
        let target = panel.target.clone();
        let shown_set = panel.viewing_set;
        let held = panel.pictures.clone();
        let seq = panel.loads;
        self.spawn_job_or(
            JobKind::CharacterJob,
            "Reading pictures".to_owned(),
            None,
            move |host| {
                let sources = Sources {
                    jobs: host.character_jobs(),
                    recent: recent.as_deref(),
                    project,
                };
                pictures_of(
                    &sources,
                    &list,
                    job.as_ref(),
                    target.as_ref(),
                    shown_set,
                    &held,
                )
            },
            move |workbench, pictures| {
                let panel = workbench.panel();
                if seq == panel.loads {
                    panel.pictures = pictures;
                }
            },
            |_, failure| tracing::warn!("{failure}"),
        );
    }

    /// Asks the job which units it can run, which looks at the layers
    /// pictures are drawn from.
    fn check_units(&mut self) {
        let panel = self.panel();
        let Some(loaded) = panel.loaded_job() else {
            return;
        };
        let job = loaded.job.clone();
        let key = (*job.id(), job.revision());
        let done = loaded.checked.is_some() && panel.checked_for.as_ref() == Some(&key);
        if done || panel.checking.as_ref() == Some(&key) {
            return;
        }
        panel.checking = Some(key);
        panel.busy += 1;
        panel.checks += 1;
        let failed = key;
        self.spawn_job_or(
            JobKind::CharacterJob,
            "Checking what can be generated".to_owned(),
            None,
            move |host| host.character_jobs().units(&job),
            move |workbench, units| workbench.units_checked(key, units),
            move |workbench, failure| {
                let units = Unit::ALL
                    .into_iter()
                    .map(|unit| (unit, Err(failure.clone())))
                    .collect();
                workbench.units_checked(failed, units);
            },
        );
    }

    fn units_checked(&mut self, key: (CharacterJobId, u64), units: Availability) {
        let panel = self.panel();
        panel.busy -= 1;
        panel.checks -= 1;
        if panel.checking.as_ref() == Some(&key) {
            panel.checking = None;
        }
        let (id, revision) = &key;
        let Some(loaded) = panel
            .job
            .as_mut()
            .filter(|loaded| loaded.job.id() == id && loaded.job.revision() == *revision)
        else {
            return;
        };
        loaded.checked = Some(units);
        panel.checked_for = Some(key);
        let loaded = panel.job.as_ref();
        if panel.ticks_touched {
            panel
                .chosen
                .retain(|&unit| loaded.is_some_and(|l| l.available(unit).is_ok()));
        } else {
            panel.chosen = default_ticks(panel.target.as_ref(), loaded);
        }
    }

    /// Gives files dropped before there was a file to give them to.
    fn give_dropped(&mut self) {
        if self.character_jobs.target.is_none() {
            return;
        }
        if let Some(paths) = self.panel().dropped.take() {
            self.drop_on_job_panel(paths);
        }
    }

    /// Takes files dropped anywhere on the open panel: they go to the
    /// selected file, or wait until there is one.
    pub fn drop_on_job_panel(&mut self, paths: Vec<PathBuf>) {
        if self.character_jobs.recent_open {
            // Among recent projects nothing is selected to give it to: a
            // drawing or layers start a character on the steps. The refusal
            // is shown.
            let _ = self.open_character_jobs_with(paths);
            return;
        }
        if self.character_jobs.selected.is_none() {
            self.new_character_job();
        }
        match self.character_jobs.target.clone() {
            Some(target) => {
                // The refusal is shown in the panel.
                let _ = self.give_job_files(target, paths);
            }
            None => self.panel().dropped = Some(paths),
        }
    }

    /// Reads the recent projects and the selected job again.
    pub fn reload_jobs(&mut self) {
        self.change_jobs("Reading characters", false, move |_| Ok(Then::Stay));
    }

    /// Shows the job, with the first file it still needs selected.
    pub fn select_character_job(&mut self, id: &CharacterJobId) {
        let panel = self.panel();
        panel.confirm_rig = false;
        if panel.selected() == Some(id) {
            return;
        }
        panel.step = JobStep::Assets;
        panel.selected = Some(Selected::Job(*id));
        panel.job = None;
        panel.target = None;
        panel.content = None;
        panel.viewing = None;
        panel.viewing_set = None;
        panel.regenerate = false;
        panel.chosen.clear();
        panel.error = None;
        // A drop held for the job shown before is not this job's.
        panel.dropped = None;
        self.reload_jobs();
    }

    /// Opens the panel on a new character with `target` selected, as the
    /// File menu, the palette and the welcome card do.
    pub fn open_new_character(&mut self, target: Target) {
        self.open_character_jobs();
        self.new_character_job();
        self.panel().target = Some(target);
    }

    /// Starts a new character, which is kept, in a project the person
    /// names, once it is given a file.
    pub fn new_character_job(&mut self) {
        let panel = self.panel();
        panel.selected = Some(Selected::Draft);
        panel.dropped = None;
        panel.job = None;
        panel.target = Some(Target::file(DRAWING));
        panel.content = None;
        panel.viewing = None;
        panel.viewing_set = None;
        panel.regenerate = false;
        panel.chosen.clear();
        panel.step = JobStep::Assets;
        panel.form = RigForm::default();
    }

    /// Selects a file or the layers folder, its maker pre-ticked.
    pub fn select_job_file(&mut self, target: Target) {
        let panel = self.panel();
        panel.regenerate = false;
        panel.step = JobStep::Assets;
        if panel.target.as_ref() == Some(&target) {
            return;
        }
        panel.chosen = default_ticks(Some(&target), panel.loaded_job());
        panel.ticks_touched = false;
        panel.target = Some(target);
        panel.content = None;
        panel.error = None;
        panel.viewing = None;
        panel.viewing_set = None;
        if matches!(panel.selected, Some(Selected::Job(_))) {
            self.reload_jobs();
        }
    }

    /// Opens or closes the layers folder in the tree.
    pub fn toggle_job_folder(&mut self) {
        let panel = self.panel();
        panel.expanded = !panel.expanded;
    }

    /// Goes to `step`; the rig step is refused, with why, until the job
    /// holds what rigging needs.
    pub fn go_to_job_step(&mut self, step: JobStep) -> Result<(), Refusal> {
        if step == JobStep::Rig
            && let Some(why) = self.character_jobs.rig_blocker()
        {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        self.panel().step = step;
        Ok(())
    }

    /// From the files to rigging them.
    pub fn next_job_step(&mut self) -> Result<(), Refusal> {
        self.go_to_job_step(JobStep::Rig)
    }

    /// From rigging back to the files.
    pub fn back_job_step(&mut self) {
        self.panel().step = JobStep::Assets;
    }

    /// Opens the recent projects' own dialog, read again, in place of the
    /// steps' one; a run carries on.
    pub fn open_recent_projects(&mut self) {
        if !self.character_jobs.keys_read {
            self.character_jobs.keys_read = true;
            self.refresh_job_image_models();
        }
        let panel = self.panel();
        panel.open = false;
        panel.recent_open = true;
        panel.confirm_rig = false;
        panel.error = None;
        self.reload_jobs();
    }

    /// Closes the recent projects' dialog, back to the editor.
    pub fn close_recent_projects(&mut self) {
        self.panel().recent_open = false;
    }

    /// Opens the recent project at `path` as any project opens, then shows
    /// its character on the steps' dialog in place of this one. A mesh
    /// draft with unapplied changes in the active tab asks first.
    pub fn open_recent_project(&mut self, path: &Path) -> Result<Option<JobId>, Refusal> {
        self.close_recent_projects();
        if self.guard(crate::Guarded::OpenRecent(path.to_path_buf()))? {
            return self.open_recent_now(path);
        }
        Ok(None)
    }

    /// [`Self::open_recent_project`], unguarded.
    pub(crate) fn open_recent_now(&mut self, path: &Path) -> Result<Option<JobId>, Refusal> {
        self.open_now(path, |workbench, session| {
            let has = workbench.host().character_jobs().has(session);
            if has.unwrap_or(false) {
                workbench.panel().open = true;
                workbench.select_character_job(&session);
                workbench.panel().step = JobStep::Assets;
            }
        })
    }

    /// Takes the project at `path` off the recent projects; its file stays.
    pub fn remove_recent_project(&mut self, path: &Path) {
        if let Some(recent) = self.character_jobs.recent.clone()
            && let Err(error) = recent.remove(path)
        {
            self.panel().error = Some(format!("The list could not be changed: {error}"));
        }
        self.reload_jobs();
    }

    /// Gives the files the person chose or dropped as `target`: one file
    /// as that file, a PSD or a folder of layers as a new layer set. A new
    /// character asks first where its project goes, then starts there with
    /// them; `None` then, as nothing runs until it is answered.
    pub fn give_job_files(
        &mut self,
        target: Target,
        paths: Vec<PathBuf>,
    ) -> Result<Option<JobId>, Refusal> {
        let job = self.character_jobs.selected().copied();
        let one_file = match (&target, paths.as_slice()) {
            (Target::File(_), [path]) if path.is_file() && !has_extension(path, "psd") => {
                Some(path.clone())
            }
            _ => None,
        };
        let target = match (&target, &one_file) {
            (Target::File(_), Some(_)) => target,
            _ if opens_layers(&paths) => Target::Layers,
            _ => {
                let panel = self.panel();
                panel.error = Some(NOT_A_SOURCE.to_owned());
                return Err(Refusal::new(ErrorCode::BadRequest, NOT_A_SOURCE));
            }
        };
        let Some(id) = job else {
            self.panel().target = Some(target.clone());
            self.ask_character_location(Start::Files {
                target,
                paths,
                brief: None,
            });
            return Ok(None);
        };
        if let (Target::File(key), Some(path)) = (&target, one_file) {
            let key = key.clone();
            return Ok(Some(self.change_jobs(
                "Reading a file",
                true,
                move |host| {
                    let bytes =
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    let command = Command::CharacterJobFileGive {
                        session: id,
                        key,
                        file_name: Some(file_name(&path)),
                    };
                    let attached = std::iter::once(("file".to_owned(), bytes)).collect();
                    ask_with(host, command, attached)?;
                    Ok(Then::Stay)
                },
            )));
        }
        let panel = self.panel();
        panel.target = Some(Target::Layers);
        Ok(Some(self.change_jobs(
            "Reading layers",
            true,
            move |host| {
                let given = read_layers(&paths)?;
                let command = Command::CharacterJobFileGive {
                    session: id,
                    key: LAYERS.to_owned(),
                    file_name: Some(given.file_name.clone()),
                };
                ask_with(host, command, layer_attachments(&given))?;
                Ok(Then::Stay)
            },
        )))
    }

    /// Writes a copy of the file's current version to `path`: a layer as
    /// large as its canvas.
    pub fn save_job_file_copy(&mut self, key: &str, path: PathBuf) -> Result<JobId, Refusal> {
        let Some(id) = self.character_jobs.selected().copied() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let key = key.to_owned();
        Ok(self.spawn_job(
            JobKind::CharacterJob,
            "Saving a copy",
            None,
            move |host| {
                let jobs = host.character_jobs();
                let bytes = match key.strip_prefix(LAYERS) {
                    Some(tag) if key != LAYER_INFO => jobs.full_canvas_layer(id, tag),
                    _ => jobs.file_bytes(id, &key, None),
                };
                let bytes = bytes.map_err(|e| e.to_string())?;
                std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
            },
            |workbench, written| {
                if let Err(error) = written {
                    workbench.notify(
                        NoticeLevel::Error,
                        None,
                        format!("The copy could not be saved: {error}"),
                    );
                }
            },
        ))
    }

    /// Shows another version of the selected file, or its current one
    /// with `None`.
    pub fn view_job_version(&mut self, version: Option<u32>) {
        let panel = self.panel();
        let current = panel
            .target
            .as_ref()
            .and_then(|target| panel.loaded_job()?.job.file_of(target.key()))
            .and_then(|file| file.current);
        let version = version.filter(|v| Some(*v) != current);
        if panel.viewing == version {
            return;
        }
        panel.viewing = version;
        panel.content = None;
        self.reload_jobs();
    }

    /// Picks out another layer set in the layers folder, or the current one
    /// with `None`.
    pub fn view_job_layer_set(&mut self, set: Option<u32>) {
        let panel = self.panel();
        if panel.viewing_set != set {
            panel.viewing_set = set;
            self.read_pictures();
        }
    }

    /// Makes an older version of the selected job's file current again.
    pub fn use_job_version(&mut self, key: &str, version: u32) -> Result<JobId, Refusal> {
        let Some(id) = self.character_jobs.selected().copied() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let key = key.to_owned();
        self.panel().viewing = None;
        Ok(self.change_jobs("Changing a file", true, move |host| {
            let command = Command::CharacterJobFileSelect {
                session: id,
                key,
                version,
            };
            ask(host, command)?;
            Ok(Then::Stay)
        }))
    }

    /// Makes another layer set of the selected job current.
    pub fn use_job_layer_set(&mut self, set: u32) -> Result<JobId, Refusal> {
        let Some(id) = self.character_jobs.selected().copied() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        self.panel().viewing_set = None;
        Ok(self.change_jobs("Changing the layers", true, move |host| {
            let command = Command::CharacterJobFileSelect {
                session: id,
                key: LAYERS.to_owned(),
                version: set,
            };
            ask(host, command)?;
            Ok(Then::Stay)
        }))
    }

    /// Shows the generation list for the selected file, held or not, its
    /// maker ticked.
    pub fn generate_again(&mut self) {
        let panel = self.panel();
        panel.regenerate = true;
        panel.step = JobStep::Assets;
        panel.chosen = default_ticks(panel.target.as_ref(), panel.loaded_job());
        panel.ticks_touched = false;
    }

    /// Back from the generation list to the held file.
    pub fn back_from_generate(&mut self) {
        self.panel().regenerate = false;
    }

    /// Ticks a unit on or off. A unit another one brings stays ticked.
    pub fn tick_job_unit(&mut self, unit: Unit, on: bool) {
        let panel = self.panel();
        panel.ticks_touched = true;
        if on {
            panel.chosen.insert(unit);
        } else {
            panel.chosen.remove(&unit);
        }
    }

    /// Ticks every unit that can run; the body only when no paid body is
    /// kept to frame the face on, as the face brings it then anyway.
    pub fn tick_all_job_units(&mut self) {
        let panel = self.panel();
        let Some(loaded) = panel.loaded_job() else {
            return;
        };
        let body_kept = loaded.job.has_usable_body();
        let chosen = Unit::ALL
            .into_iter()
            .filter(|&unit| loaded.available(unit).is_ok())
            .filter(|&unit| unit != Unit::Body || !body_kept)
            .collect();
        panel.chosen = chosen;
        panel.ticks_touched = true;
    }

    /// Chooses which service draws a picture; the split is always
    /// Gemini's.
    pub fn set_job_unit_service(
        &mut self,
        unit: Unit,
        service: ImageService,
    ) -> Result<(), Refusal> {
        host_job::check_service(unit).map_err(|why| Refusal::new(ErrorCode::BadRequest, why))?;
        if let Some(at) = picture_slot(unit) {
            self.panel().picture_services[at] = Some(service);
        }
        Ok(())
    }

    /// Opens `unit`'s prompt to edit, starting from the one the job sends;
    /// closes it when it is open.
    pub fn toggle_job_prompt(&mut self, unit: Unit) -> Result<(), Refusal> {
        let panel = &self.character_jobs;
        if panel.open_prompt().is_some_and(|draft| draft.unit == unit) {
            self.panel().prompt = None;
            return Ok(());
        }
        if let Some(why) = panel.prompt_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let Some(loaded) = panel.loaded_job() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let draft = PromptDraft {
            job: *loaded.job.id(),
            unit,
            text: loaded.job.prompt(unit).to_owned(),
        };
        self.panel().prompt = Some(draft);
        Ok(())
    }

    /// Edits the open prompt; [`Self::save_job_prompt`] keeps it.
    pub fn set_job_prompt(&mut self, text: &str) {
        if let Some(draft) = &mut self.panel().prompt {
            text.clone_into(&mut draft.text);
        }
    }

    /// Keeps the open prompt with the job, sent by every later run of its
    /// unit; a blank one is the default again.
    pub fn save_job_prompt(&mut self) -> Result<(), Refusal> {
        self.commit_job_prompt(false)
    }

    /// Sends the open prompt's unit its default prompt again.
    pub fn reset_job_prompt(&mut self) -> Result<(), Refusal> {
        self.commit_job_prompt(true)
    }

    fn commit_job_prompt(&mut self, reset: bool) -> Result<(), Refusal> {
        let Some(draft) = self.character_jobs.open_prompt().cloned() else {
            return Ok(());
        };
        if let Some(why) = self.character_jobs.prompt_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        self.panel().prompt = None;
        let text = (!reset).then_some(draft.text);
        self.change_jobs("Keeping the prompt", true, move |host| {
            let command = Command::CharacterJobSettingsSet {
                session: draft.job,
                settings: JobSettings {
                    prompts: vec![catchlight_editor_protocol::JobPromptChoice {
                        unit: draft.unit.into(),
                        prompt: text,
                    }],
                    ..JobSettings::default()
                },
            };
            ask(host, command)?;
            Ok(Then::Stay)
        });
        Ok(())
    }

    /// Runs the ticked units, and those they bring, on the selected job:
    /// each paid response is committed to its project the moment it
    /// arrives, so a unit that fails, a stop or a quit loses nothing paid
    /// for. The host carries the run on; a job of the panel's waits for it.
    pub fn generate(&mut self) -> Result<JobId, Refusal> {
        if let Some(why) = self.character_jobs.generate_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let panel = &self.character_jobs;
        let Some(loaded) = panel.loaded_job() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let id = *loaded.job.id();
        let name = loaded.job.name().to_owned();
        let services = panel
            .asked()
            .into_iter()
            .filter(|(unit, _)| unit.picture().is_some())
            .map(|(unit, service)| JobServiceChoice {
                unit: unit.into(),
                service: Some(service),
            })
            .collect();
        let command = Command::CharacterJobRun {
            session: id,
            units: panel.chosen.iter().map(|&unit| unit.into()).collect(),
            services,
            if_revision: Some(loaded.job.revision()),
        };
        if let Reply::Err { code, message, .. } =
            self.host().handle(crate::host::by_person(0, command))
        {
            let message = if code == ErrorCode::RevisionConflict {
                JOB_CHANGED.to_owned()
            } else {
                message
            };
            self.panel().error = Some(message.clone());
            return Err(Refusal::new(code, message));
        }
        let record = self.host().character_jobs().run_of(id);
        let record = record.ok_or_else(|| {
            Refusal::new(ErrorCode::BadRequest, "the run went missing as it started")
        })?;
        Ok(self.watch_run(id, name, record))
    }

    /// Shows the host's run `record` on `job` until it ends.
    fn watch_run(&mut self, job: CharacterJobId, name: String, record: Arc<RunRecord>) -> JobId {
        let waited = record.clone();
        let spawned = self.spawn_job_or(
            JobKind::CharacterJob,
            format!("Generating {name}"),
            None,
            move |_| waited.wait(),
            |workbench, ended| workbench.run_ended(Ok(ended)),
            |workbench, failure| workbench.run_ended(Err(failure)),
        );
        let panel = self.panel();
        panel.error = None;
        panel.ran = None;
        panel.ticked = None;
        panel.regenerate = false;
        panel.run = Some(Run { job, name, record });
        spawned
    }

    fn run_ended(&mut self, ended: Result<RunState, String>) {
        let panel = self.panel();
        let Some(run) = panel.run.take() else {
            return;
        };
        panel.ticked = None;
        let state = match ended {
            Ok(state) => state,
            Err(error) => RunState {
                error: Some(error),
                ..run.record.state()
            },
        };
        if let Some(error) = state.error.clone() {
            panel.error = Some(error.clone());
            if !panel.open {
                let text = format!("Generating for {} stopped: {error}", run.name);
                self.notify(NoticeLevel::Error, None, text);
            }
            self.reload_jobs();
            return;
        }
        let units = units_of(&state);
        for (_, service, state) in &units {
            if let UnitState::Failed(problem) = state
                && problem.code == ErrorCode::ImageKey
            {
                panel.keys.refused[service_slot(*service)] = true;
            }
        }
        let ran = Ran {
            job: run.job,
            name: run.name,
            units,
        };
        if !panel.open {
            let problem = ran.units.iter().find_map(|(_, _, state)| match state {
                UnitState::Failed(problem) => Some(problem.title.clone()),
                _ => None,
            });
            let (level, text) = match problem {
                Some(title) => (
                    NoticeLevel::Error,
                    format!("Generating for {} stopped: {title}", ran.name),
                ),
                None => (
                    NoticeLevel::Info,
                    format!("Generating for {} is done.", ran.name),
                ),
            };
            self.notify(level, None, text);
        }
        self.panel().ran = Some(ran);
        self.reload_jobs();
    }

    /// The host told the session's job changed, or its run moved on: a run
    /// another client started shows here as the panel's own does, and the
    /// shown job is read again.
    pub(crate) fn character_job_changed(&mut self, session: SessionId) {
        self.changes.bump();
        if self.character_jobs.run.is_none()
            && let Some(record) = self.host().character_jobs().going()
        {
            let state = record.state();
            self.watch_run(state.session, state.name, record);
        }
        let panel = &self.character_jobs;
        let shown = panel.selected() == Some(&session)
            || panel.run.as_ref().is_some_and(|run| run.job == session);
        if shown {
            self.panel().stale = true;
        }
    }

    /// Lets go of the jobs of sessions no longer open: a run on a closed
    /// tab's model stops before its next request, as what it is paid for
    /// could no longer be kept; what it was paid for so far is in the
    /// project already.
    pub(crate) fn character_job_sessions_open(
        &mut self,
        open: &std::collections::HashSet<SessionId>,
    ) {
        let panel = &mut self.character_jobs;
        if let Some(run) = &panel.run
            && !open.contains(&run.job)
        {
            run.record.stop();
        }
        if panel.selected().is_some_and(|job| !open.contains(job)) {
            panel.selected = None;
            panel.job = None;
            panel.target = None;
            panel.content = None;
            panel.confirm_rig = false;
            if panel.open && panel.run.is_none() {
                self.new_character_job();
            }
        }
    }

    /// Stops the run before its next request; what was paid for is kept.
    pub fn stop_generating(&mut self) -> bool {
        let Some(run) = &self.character_jobs.run else {
            return false;
        };
        let session = run.job;
        let command = Command::CharacterJobCancel { session };
        if let Reply::Err { message, .. } = self.host().handle(crate::host::by_person(0, command)) {
            tracing::debug!(session = session.0, "the run was not stopped: {message}");
        }
        self.changes.bump();
        true
    }

    /// Lets go of the last run's results.
    pub fn dismiss_job_run(&mut self) {
        self.panel().ran = None;
    }

    /// When the run's times next move.
    pub(crate) fn job_panel_wake(&self) -> Option<Instant> {
        self.character_jobs.run.as_ref()?;
        Some(
            self.character_jobs
                .ticked
                .unwrap_or_else(|| self.clock.now())
                + TICK,
        )
    }

    /// Tells the views the time moved, once a second while a run goes, and
    /// reads the job again once a running unit ended.
    pub(crate) fn job_panel_tick(&mut self) {
        if std::mem::take(&mut self.character_jobs.stale) {
            self.reload_jobs();
        }
        if self.character_jobs.run.is_none() {
            return;
        }
        let now = self.clock.now();
        let due = self.character_jobs.ticked.is_none_or(|at| now >= at + TICK);
        if due {
            self.panel().ticked = Some(now);
        }
    }

    /// Reads which image model each service draws with, and whether its key
    /// is saved, on jobs.
    pub fn refresh_job_image_models(&mut self) {
        for service in SERVICES {
            self.spawn_job_or(
                JobKind::CharacterJob,
                "Reading the image model",
                None,
                move |host| {
                    host.handle(crate::host::by_person(
                        0,
                        Command::ImageModelGet {
                            service: Some(service),
                        },
                    ))
                },
                move |workbench, reply| workbench.job_image_model_read(service, reply, ""),
                |workbench, failure| workbench.panel().error = Some(failure),
            );
        }
    }

    fn job_image_model_read(&mut self, service: ImageService, reply: Reply, secret: &str) {
        let panel = self.panel();
        match reply {
            Reply::Ok {
                body: ResponseBody::ImageModel { model, key },
                ..
            } => panel.keys.models[service_slot(service)] = Some(ServiceKey { model, key }),
            Reply::Err { message, .. } => panel.error = Some(words::redact(&message, secret)),
            other => tracing::error!(?other, "the image model answered with something else"),
        }
    }

    /// Saves the person's API key for `service` in their user settings. The
    /// key goes to the host as bytes and appears in no notice, error or log.
    pub fn save_job_image_key(&mut self, service: ImageService, key: String) {
        self.panel().keys.refused[service_slot(service)] = false;
        self.change_job_image_model(service, ModelChange::Key(key));
    }

    pub fn remove_job_image_key(&mut self, service: ImageService) {
        self.change_job_image_model(service, ModelChange::RemoveKey);
    }

    /// Names `service`'s image model from now on; blank is its default.
    pub fn set_job_image_model(&mut self, service: ImageService, model: &str) {
        self.change_job_image_model(service, ModelChange::Model(model.to_owned()));
    }

    fn change_job_image_model(&mut self, service: ImageService, change: ModelChange) {
        let keys = &mut self.panel().keys;
        keys.changes.push((service, change));
        if !keys.changing {
            self.next_job_model_change();
        }
    }

    /// A key's save failed or panicked: what is shown never holds the key.
    fn key_save_failed(&mut self, failure: &str, typed: &str) {
        self.panel().error = Some(words::redact(failure, typed));
        self.next_job_model_change();
    }

    fn next_job_model_change(&mut self) {
        let panel = self.panel();
        if panel.keys.changes.is_empty() {
            panel.keys.changing = false;
            return;
        }
        let (service, change) = panel.keys.changes.remove(0);
        panel.keys.changing = true;
        panel.error = None;
        // A failure, even a panic, may quote what was typed.
        let typed = match &change {
            ModelChange::Key(key) => key.clone(),
            _ => String::new(),
        };
        self.spawn_job_or(
            JobKind::CharacterJob,
            "Saving the image model",
            None,
            move |host| {
                let mut attachments = Attachments::none();
                let (model, remove_key, secret) = match change {
                    ModelChange::Model(model) => (Some(model), false, String::new()),
                    ModelChange::RemoveKey => (None, true, String::new()),
                    ModelChange::Key(key) => {
                        attachments.insert(service.key_attachment(), key.as_bytes().to_vec());
                        (None, false, key)
                    }
                };
                let request = crate::host::by_person(
                    0,
                    Command::ImageModelSet {
                        service: Some(service),
                        model,
                        remove_key,
                    },
                );
                (host.handle_with(request, attachments).0, secret)
            },
            move |workbench, (reply, secret)| {
                workbench.job_image_model_read(service, reply, &secret);
                workbench.next_job_model_change();
            },
            move |workbench, failure| workbench.key_save_failed(&failure, &typed),
        );
    }

    pub fn set_job_rig_step(&mut self, step: RigStep, on: bool) {
        *step.on(&mut self.panel().form.options) = on;
        self.save_rig_settings();
    }

    pub fn show_job_tuning(&mut self, shown: bool) {
        self.panel().form.show_tuning = shown;
    }

    pub fn set_job_tuning_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.panel().form.filter);
    }

    /// Types a tuning value; blank is the rig's own. Kept with the job once
    /// every value typed is one the rig takes.
    pub fn set_job_tuning(&mut self, key: &str, text: &str) {
        let form = &mut self.panel().form;
        match form.tuning.iter_mut().find(|(k, _)| k == key) {
            Some((_, at)) => text.clone_into(at),
            None => form.tuning.push((key.to_owned(), text.to_owned())),
        }
        form.tuning.retain(|(_, text)| !text.trim().is_empty());
        self.save_rig_settings();
    }

    pub fn reset_job_tuning(&mut self, key: &str) {
        self.panel().form.tuning.retain(|(k, _)| k != key);
        self.save_rig_settings();
    }

    /// Keeps the Rig tab's settings with the job, one write at a time.
    fn save_rig_settings(&mut self) {
        let Some(id) = self.character_jobs.form.job else {
            return;
        };
        let Ok(settings) = self.character_jobs.form.settings() else {
            return;
        };
        let form = &mut self.panel().form;
        if form.saving {
            form.again = true;
            return;
        }
        form.saving = true;
        self.spawn_job_or(
            JobKind::CharacterJob,
            "Keeping the rig settings",
            None,
            move |host| {
                let command = Command::CharacterJobSettingsSet {
                    session: id,
                    settings: job_settings(&settings),
                };
                ask(host, command).map(drop)
            },
            Self::rig_settings_kept,
            |workbench, failure| workbench.rig_settings_kept(Err(failure)),
        );
    }

    fn rig_settings_kept(&mut self, saved: Result<(), String>) {
        let form = &mut self.panel().form;
        form.saving = false;
        if let Err(error) = saved {
            form.error = Some(error);
        }
        if std::mem::take(&mut form.again) {
            self.save_rig_settings();
        }
    }

    /// Rigs the selected job on a job with the Rig tab's settings into its
    /// own tab's model, then closes the panel. What was set by hand since
    /// the last rig is set again on the new one, and what could not be is
    /// told in a notice each.
    pub fn create_character(&mut self) -> Result<JobId, Refusal> {
        self.rig_character(false)
    }

    /// Rigs again from a clean start, carrying nothing set by hand; the
    /// model as it was is saved as a version first.
    pub fn confirm_character_rig(&mut self) -> Result<JobId, Refusal> {
        self.panel().confirm_rig = false;
        self.rig_character(true)
    }

    /// Leaves the model as it is.
    pub fn cancel_character_rig(&mut self) {
        self.panel().confirm_rig = false;
    }

    fn rig_character(&mut self, over_hand_edits: bool) -> Result<JobId, Refusal> {
        if let Some(why) = self.character_jobs.rig_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let panel = &self.character_jobs;
        let Some(loaded) = panel.loaded_job() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let id = *loaded.job.id();
        let settings = panel
            .form
            .settings()
            .map_err(|why| Refusal::new(ErrorCode::BadRequest, why))?;
        let form = &mut self.panel().form;
        form.rigging = true;
        form.error = None;
        let label = format!("Rigging {}", loaded_name(&self.character_jobs));
        Ok(self.start_rig(label, move |host| {
            let command = Command::CharacterJobSettingsSet {
                session: id,
                settings: job_settings(&settings),
            };
            ask(host, command)?;
            let command = Command::CharacterJobRig {
                session: id,
                replace_hand_edits: over_hand_edits,
            };
            match host.handle(crate::host::by_person(0, command)) {
                Reply::Ok {
                    body:
                        ResponseBody::CharacterJobRigged {
                            name,
                            warnings,
                            carried,
                            not_carried,
                            saved,
                        },
                    rev,
                    ..
                } => Ok(Rig::Done(
                    id,
                    Box::new(Rigged {
                        name,
                        warnings,
                        carried,
                        not_carried,
                        saved,
                        rev,
                    }),
                )),
                Reply::Err {
                    code: ErrorCode::HandEdited,
                    ..
                } => Ok(Rig::Ask),
                Reply::Err { message, .. } => Err(message),
                other => Err(format!("the host answered {other:?}")),
            }
        }))
    }

    /// Rigs on a job; the Rig tab lets go of rigging however it ends.
    fn start_rig(
        &mut self,
        label: String,
        rig: impl FnOnce(&Editor) -> Result<Rig, String> + Send + 'static,
    ) -> JobId {
        self.spawn_job_or(
            JobKind::CharacterJob,
            label,
            None,
            rig,
            Self::rigged,
            |workbench, failure| workbench.rigged(Err(failure)),
        )
    }

    fn rigged(&mut self, rigged: Result<Rig, String>) {
        self.panel().form.rigging = false;
        match rigged {
            Ok(Rig::Ask) => self.panel().confirm_rig = true,
            Ok(Rig::Done(session, rigged)) => {
                self.panel().open = false;
                self.character_rigged(session, *rigged);
            }
            Err(error) => {
                let panel = self.panel();
                if !panel.open {
                    self.notify(
                        NoticeLevel::Error,
                        None,
                        format!("The rig did not finish: {error}"),
                    );
                }
                self.panel().form.error = Some(error);
            }
        }
        self.reload_jobs();
    }

    fn character_rigged(&mut self, session: SessionId, rigged: Rigged) {
        for warning in rigged.warnings {
            let text = if words::about_head(&warning) {
                words::HEAD_UNREAD.to_owned()
            } else {
                warning
            };
            self.notify(NoticeLevel::Warning, Some(session), text);
        }
        for lost in rigged.not_carried {
            self.notify(
                NoticeLevel::Warning,
                Some(session),
                format!("Not carried to the new rig: {lost}"),
            );
        }
        if let Some(saved) = rigged.saved {
            self.notify(
                NoticeLevel::Info,
                Some(session),
                words::saved_before_rig(saved.version),
            );
        }
        if self.active() != Some(session) {
            let drafting = self
                .active_replica()
                .and_then(crate::Replica::mesh)
                .is_some_and(crate::MeshMode::dirty);
            if drafting {
                self.notify(NoticeLevel::Info, Some(session), words::READY_IN_ITS_TAB);
            } else if let Err(refusal) = self.show(session) {
                self.notify(NoticeLevel::Error, Some(session), refusal.message);
            }
        }
        self.notify(
            NoticeLevel::Info,
            Some(session),
            words::ready(&rigged.name, true),
        );
    }
}

/// How a rig ended.
#[derive(Debug)]
enum Rig {
    /// The model holds hand edits; the person is asked first.
    Ask,
    Done(SessionId, Box<Rigged>),
}

/// Starts the character `start` gives in a new session titled `title`,
/// kept in a new project at `key`; on a job. Everything given is read
/// first, and a session or file made before the job fails is let go of.
fn start_in(host: &Editor, key: &str, title: &str, start: &Start) -> Result<SessionId, String> {
    enum Given {
        Drawing(Vec<u8>, String),
        Layers(GivenLayers),
        File(String, Vec<u8>, String),
    }
    let Start::Files {
        target,
        paths,
        brief,
    } = start;
    let given = match target {
        Target::Layers => Given::Layers(read_layers(paths)?),
        Target::File(key) => {
            let path = paths.first().ok_or("no file was given")?;
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if key == DRAWING {
                Given::Drawing(bytes, file_name(path))
            } else {
                Given::File(key.clone(), bytes, file_name(path))
            }
        }
    };
    let ask = |command| ask(host, command);
    let named = ask(Command::SessionNew {
        name: Some(title.to_owned()),
        source: None,
    });
    let named = match named {
        Ok(named) => named,
        // A file name the session's title cannot take.
        Err(_) => ask(Command::SessionNew {
            name: None,
            source: None,
        })?,
    };
    let ResponseBody::Session { session, .. } = named else {
        return Err("the host did not answer with a session".to_owned());
    };
    let close = || {
        let _ = ask(Command::SessionClose {
            session,
            force: true,
        });
    };
    if let Err(error) = ask(Command::Save {
        session,
        path: Some(key.to_owned()),
    }) {
        close();
        return Err(error);
    }
    let create = |file_name: Option<&String>, attached| {
        let command = Command::CharacterJobCreate {
            session,
            file_name: file_name.cloned(),
        };
        ask_with(host, command, attached).map(drop)
    };
    let made = match given {
        Given::Drawing(bytes, name) => create(
            Some(&name),
            std::iter::once((DRAWING.to_owned(), bytes)).collect(),
        ),
        Given::Layers(layers) => create(Some(&layers.file_name), layer_attachments(&layers)),
        Given::File(file, bytes, name) => create(None, Attachments::none()).and_then(|()| {
            let command = Command::CharacterJobFileGive {
                session,
                key: file,
                file_name: Some(name),
            };
            let attached = std::iter::once(("file".to_owned(), bytes)).collect();
            ask_with(host, command, attached).map(drop)
        }),
    };
    let briefed = made.and_then(|()| match brief {
        Some(brief) => ask(brief.command(session, target)).map(drop),
        None => Ok(()),
    });
    if let Err(error) = briefed {
        close();
        // The project was made for this character, and holds nothing else.
        let _ = std::fs::remove_file(key);
        return Err(error);
    }
    Ok(session)
}

fn loaded_name(panel: &JobPanel) -> String {
    panel
        .loaded_job()
        .map_or_else(String::new, |loaded| loaded.job.name().to_owned())
}

impl JobPanel {
    /// Why the job cannot go on to rigging yet: what it still lacks.
    fn rig_blocker(&self) -> Option<String> {
        match &self.selected {
            None => Some("Choose or start a character first.".to_owned()),
            Some(Selected::Draft) => Some(DRAFT_RIG.to_owned()),
            Some(Selected::Job(_)) => match self.loaded_job() {
                Some(loaded) => loaded.job.can_rig().err(),
                None => Some("Reading the character…".to_owned()),
            },
        }
    }

    fn rig_blocked(&self) -> Option<String> {
        let Some(loaded) = self.loaded_job() else {
            return Some("Choose or start a character first.".to_owned());
        };
        if let Err(why) = loaded.job.can_rig() {
            return Some(why);
        }
        if self.running_on(loaded.job.id()) {
            return Some("Wait for the character's run to finish.".to_owned());
        }
        if self.form.rigging {
            return Some("Rigging…".to_owned());
        }
        if let Err(why) = self.form.settings() {
            return Some(why);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use catchlight_editor_server::{Editor, GrantedStorage};

    use crate::{SystemClock, Workbench};

    fn workbench(dir: &std::path::Path) -> Workbench {
        let storage = Arc::new(GrantedStorage::new(dir).unwrap());
        let host = Arc::new(Editor::with_storage(storage.clone()));
        Workbench::new(host, storage, Arc::new(SystemClock), Arc::new(|| {}))
    }

    fn settle(workbench: &mut Workbench) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !workbench.jobs().is_empty() {
            assert!(Instant::now() < deadline, "jobs hung");
            workbench.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        workbench.pump();
    }

    #[test]
    fn a_list_thumbnail_is_the_top_of_a_tall_picture() {
        // A 20 × 80 figure: red head on top, blue below.
        let mut tall = image::RgbaImage::from_pixel(20, 80, image::Rgba([0, 0, 255, 255]));
        for y in 0..20 {
            for x in 0..20 {
                tall.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let picture = super::Picture {
            id: "tall".to_owned(),
            width: 20,
            height: 80,
            rgba: tall.into_raw().into(),
        };
        let square = picture.top_square(10);
        assert_eq!((square.width, square.height), (10, 10));
        assert!(square.rgba.chunks(4).all(|pixel| pixel == [255, 0, 0, 255]));
    }

    #[test]
    fn a_failed_key_save_never_shows_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut workbench = workbench(dir.path());
        workbench.key_save_failed(
            "Saving the image model stopped unexpectedly: bad key sk-test-SECRET-1",
            "sk-test-SECRET-1",
        );
        let error = workbench.job_panel().error.clone().unwrap();
        assert!(!error.contains("SECRET"), "{error}");
        assert!(error.contains("stopped unexpectedly"), "{error}");
    }

    #[test]
    fn a_rig_that_panics_lets_go_of_rigging_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let mut workbench = workbench(dir.path());
        workbench.panel().form.rigging = true;
        workbench.start_rig("Rigging Lan".to_owned(), |_| panic!("the rig broke"));
        settle(&mut workbench);
        let form = &workbench.job_panel().form;
        assert!(!form.rigging, "Create character works again");
        let error = form.error.as_deref().unwrap();
        assert!(
            error.contains("Rigging Lan stopped unexpectedly") && error.contains("the rig broke"),
            "{error}"
        );
    }
}
