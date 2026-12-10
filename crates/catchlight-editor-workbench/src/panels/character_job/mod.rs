//! Creating characters as character jobs: every character started from a
//! drawing or from layers, kept per user with each file it holds, every
//! version of it and every paid response, until the person deletes it.
//! The panel lists the jobs, shows the selected job's files as a tree,
//! previews and replaces them, generates what is missing and rigs the job
//! into a new session.
//!
//! The store lives on disk and is only touched on jobs: the panel keeps a
//! snapshot of the list, of the selected job and of the previewed file's
//! bytes, and reads them again after every change it makes and whenever a
//! running unit ends.

mod drop;
mod layers;
mod view;
mod words;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    ApiKeySource, Command, ErrorCode, ExpressionArtKind, ImageService, Reply, Request,
    ResponseBody, RigOptions, SessionId,
};
use catchlight_editor_server::character_job::{
    CharacterJob, CharacterJobs, Cost, DRAWING, GivenLayers, ImageServices, JobEntry, JobSummary,
    LAYER_INFO, LAYERS, RigSettings, RunOutcome, RunPlan, UnitEnd, UnitEvent, UnreadableJob,
    tuning_overrides,
};
use catchlight_editor_server::{Attachments, Editor, EditorError, Unit};

use crate::inbox::Message;
use crate::jobs::{JobId, JobKind};
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};
use drop::has_extension;
pub use drop::{
    DRAWING_EXTENSIONS, Dropped, opens_character, opens_drawing, opens_layers, opens_model,
};
pub use view::*;
pub use words::Problem;

/// A character job's id in the store.
pub type CharacterJobId = catchlight_editor_server::JobId;

/// How often a run's times move.
const TICK: Duration = Duration::from_secs(1);

const NO_STORE: &str = "This computer names no folder for your characters, so Catchlight cannot \
                        keep what it generates. Set CATCHLIGHT_STATE_DIR to a folder and open \
                        this again.";

const NOT_A_SOURCE: &str =
    "Choose a drawing (PNG, JPG or WebP), a See-through PSD or a folder of layers.";

/// Why Generate waits while the job is read again or checked.
const CHECKING: &str = "Checking what can be generated…";

/// Why a run was refused before it asked for anything.
const JOB_CHANGED: &str = "This character changed since Generate was shown, so nothing was \
                           asked for. Check what Generate will do now and press it again.";

/// The name a job started from a file other than a drawing or layers takes.
const NEW_NAME: &str = "New character";
/// What a new character lacks for rigging, as the store says it of a job.
const DRAFT_RIG: &str = "Rigging needs layers, mouth shapes and closed eyes.";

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

#[derive(Debug, Clone)]
enum Store {
    /// Read from the environment when first needed.
    Unresolved,
    Missing,
    Ready(Arc<CharacterJobs>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selected {
    /// A new character not kept yet: it is kept once it holds a file.
    Draft,
    Job(CharacterJobId),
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

    /// No file `unit` makes is held yet.
    fn missing(&self, unit: Unit) -> bool {
        match unit.picture_key() {
            Some(key) => self
                .job
                .file_of(key)
                .is_none_or(|file| file.current.is_none()),
            None => !self.job.layer_sets().iter().any(|set| set.current),
        }
    }

    /// `target` holds a current version.
    fn holds(&self, target: &Target) -> bool {
        match target {
            Target::Layers => !self.missing(Unit::Face),
            Target::File(key) => self
                .job
                .file_of(key)
                .is_some_and(|file| file.current.is_some()),
        }
    }
}

/// What a read of the store found.
#[derive(Debug)]
struct Snapshot {
    list: Vec<JobSummary>,
    unreadable: Vec<UnreadableJob>,
    job: Option<Loaded>,
    target: Option<Target>,
    content: Option<Content>,
}

/// The longest side of a job's thumbnail in the list and of a version's.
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
    /// Each listed job's drawing, else its layers put together.
    thumbnails: Vec<(CharacterJobId, Picture)>,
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

/// What the store gives as `id`, decoded; `held` when it was read before.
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
    format!("{}/set/{set}/{}", job.id(), job.revision())
}

fn current_set(job: &CharacterJob) -> Option<u32> {
    job.layer_sets()
        .iter()
        .find(|set| set.current)
        .map(|set| set.id)
}

/// Reads the pictures for the list and for `loaded`'s `target`.
fn pictures_of(
    store: &CharacterJobs,
    list: &[JobSummary],
    loaded: Option<&CharacterJob>,
    target: Option<&Target>,
    shown_set: Option<u32>,
    held: &Pictures,
) -> Pictures {
    let thumbnails = list
        .iter()
        .filter_map(|summary| {
            let job = &summary.id;
            let square = |picture: Picture| picture.top_square(THUMBNAIL_SIDE as u32);
            let picture = if let Some(version) = summary.drawing_version {
                let id = format!("{job}/{DRAWING}/{version}@top{THUMBNAIL_SIDE}");
                list_picture_of(held, id, square, || {
                    store.thumbnail(job, DRAWING, Some(version), LIST_READ_SIDE)
                })?
            } else if summary.has_layers {
                let opened = store.open(job).ok()?;
                let set = current_set(&opened)?;
                let id = format!("{}@top{THUMBNAIL_SIDE}", set_id(&opened, set));
                list_picture_of(held, id, square, || {
                    store.layer_set_picture(job, set, LIST_READ_SIDE)
                })?
            } else {
                return None;
            };
            Some((job.clone(), picture))
        })
        .collect();
    let Some(job) = loaded else {
        return Pictures {
            thumbnails,
            ..Pictures::default()
        };
    };
    let id = job.id();
    let versions = match target {
        Some(Target::File(key)) if key != LAYER_INFO => {
            job.file_of(key).map_or_else(Vec::new, |file| {
                file.versions
                    .iter()
                    .filter_map(|version| {
                        let name = format!("{id}/{key}/{}@{THUMBNAIL_SIDE}", version.id);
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
        job: Some(id.clone()),
        thumbnails,
        versions,
        sets: small_sets,
        composite,
        summary,
    }
}

/// Each unit of a run, the service it asks and how it goes.
type Units = Vec<(Unit, ImageService, UnitState)>;

type Records = Arc<Mutex<Units>>;

fn records_of(records: &Records) -> Units {
    records
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// A run going on one job.
#[derive(Debug)]
struct Run {
    job: CharacterJobId,
    name: String,
    cancel: Arc<AtomicBool>,
    units: Records,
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
    name: String,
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
            name: String::new(),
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
            job: Some(job.id().clone()),
            name: job.name().to_owned(),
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
    tuning_overrides(&[(key.to_owned(), value)])?;
    let default = catchlight_editor_server::character_job::tuning_keys()
        .into_iter()
        .find(|k| k.key == key)
        .map(|k| k.default);
    Ok((default != Some(value)).then_some(value))
}

/// A unit's prompt as it is being edited, kept here until it is saved.
#[derive(Debug, Clone)]
struct PromptDraft {
    job: CharacterJobId,
    unit: Unit,
    text: String,
}

/// The character jobs panel's state. It belongs to no session: rigging
/// makes a new one.
#[derive(Debug)]
pub struct JobPanel {
    open: bool,
    store: Store,
    /// `None`: the host's own image model, with the person's keys.
    services: Option<Arc<dyn ImageServices>>,
    list: Vec<JobSummary>,
    /// Job directories whose record cannot be read, which can only be
    /// deleted.
    unreadable: Vec<UnreadableJob>,
    listed: bool,
    selected: Option<Selected>,
    job: Option<Loaded>,
    target: Option<Target>,
    expanded: bool,
    step: JobStep,
    /// The past jobs' own dialog shows; never with the steps' one.
    past_open: bool,
    /// The job that cannot be read whose details are shown among the past
    /// jobs.
    details: Option<CharacterJobId>,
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
    /// Jobs reading or changing the store.
    busy: usize,
    /// Of those, the checks of what can be generated.
    checks: usize,
    /// The job and revision whose check goes now, and the last one checked:
    /// a snapshot of the same record is not checked twice.
    checking: Option<(CharacterJobId, u64)>,
    checked_for: Option<(CharacterJobId, u64)>,
    /// Counts reads of the store; only the latest one's snapshot is shown.
    loads: u64,
    error: Option<String>,
    /// The job whose deletion waits for the person to confirm it.
    confirm: Option<CharacterJobId>,
    /// When the views were last told a run's time moved.
    ticked: Option<Instant>,
    /// Set when a running unit ends, so the snapshot is read again.
    stale: Arc<AtomicBool>,
    /// The image models were read since the panel first opened.
    keys_read: bool,
}

impl Default for JobPanel {
    fn default() -> Self {
        Self {
            open: false,
            store: Store::Unresolved,
            services: None,
            list: Vec::new(),
            unreadable: Vec::new(),
            listed: false,
            selected: None,
            job: None,
            target: None,
            expanded: true,
            step: JobStep::Assets,
            past_open: false,
            details: None,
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
            confirm: None,
            ticked: None,
            stale: Arc::default(),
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
/// one that makes it again; else every unit that can run and whose files
/// are still missing, so the common path is one click.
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
    let body_kept = loaded.job.has_usable_body();
    Unit::ALL
        .into_iter()
        .filter(|&unit| loaded.available(unit).is_ok() && loaded.missing(unit))
        .filter(|&unit| unit != Unit::Body || !body_kept)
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
    store: &CharacterJobs,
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
    match store.file_bytes(job.id(), key, Some(version)) {
        Ok(bytes) if key == LAYER_INFO => {
            Some(Content::Text(String::from_utf8_lossy(&bytes).into_owned()))
        }
        Ok(bytes) => Some(
            Picture::decode(format!("{}/{key}/{version}", job.id()), &bytes).map_or(
                Content::Unreadable,
                |picture| Content::Image {
                    picture,
                    save_as: save_extensions(key, &bytes),
                },
            ),
        ),
        Err(error) => {
            tracing::warn!(job = %job.id(), key, "cannot read a job's file: {error}");
            None
        }
    }
}

/// Reads the list and the job `id`, with `target`'s bytes, else the job's
/// first file it needs.
fn snapshot(
    store: &CharacterJobs,
    id: Option<&CharacterJobId>,
    target: Option<Target>,
    viewing: Option<u32>,
) -> Snapshot {
    let (mut list, mut unreadable) = (Vec::new(), Vec::new());
    for entry in store.list() {
        match entry {
            JobEntry::Job(summary) => list.push(summary),
            JobEntry::Unreadable(job) => unreadable.push(job),
        }
    }
    let empty = |list, target| Snapshot {
        list,
        unreadable: unreadable.clone(),
        job: None,
        target,
        content: None,
    };
    let Some(id) = id else {
        return empty(list, target);
    };
    let job = match store.open(id) {
        Ok(job) => job,
        Err(error) => {
            tracing::debug!(job = %id, "the selected job is gone: {error}");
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
        unreadable,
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
fn source_name(paths: &[PathBuf]) -> String {
    if let Some(psd) = paths.iter().find(|p| has_extension(p, "psd")) {
        return file_name(psd);
    }
    if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
        return file_name(dir);
    }
    let info = paths.iter().find(|p| file_name(p) == "info.json");
    if let Some(folder) = info.and_then(|info| info.parent()) {
        return file_name(folder);
    }
    paths.first().map_or_else(String::new, |p| file_name(p))
}

/// Reads See-through's layers among `paths`, with the pictures found
/// beside them, as the store takes them. Runs on a job.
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
        title: found.layers.title,
        file_name: source_name(paths),
        files,
    })
}

/// What a store change does with the selection once it is done.
enum Then {
    Stay,
    Select(CharacterJobId),
}

impl JobPanel {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The past jobs' own dialog shows.
    #[must_use]
    pub const fn is_past_open(&self) -> bool {
        self.past_open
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

    /// Jobs still reading or changing the store.
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.busy > 0
    }

    const fn store_missing(&self) -> bool {
        matches!(self.store, Store::Missing)
    }

    fn service_of(&self, unit: Unit) -> ImageService {
        picture_slot(unit).map_or(ImageService::Gemini, |at| {
            self.picture_services[at].unwrap_or_else(|| self.default_service())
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

    /// What Generate would run, as the store plans it; `None` while a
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
        if self.store_missing() {
            return Some("There is nowhere to keep what is generated.".to_owned());
        }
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
        if self.store_missing() {
            return Some(NO_STORE.to_owned());
        }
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

    /// Keeps character jobs in `store`, or nowhere with `None`; tests keep
    /// them in a temporary folder. Unset, the panel uses this user's
    /// folder ([`CharacterJobs::for_user`]) when it first needs one.
    pub fn set_character_jobs(&mut self, store: Option<CharacterJobs>) {
        self.panel().store = store.map_or(Store::Missing, |store| Store::Ready(Arc::new(store)));
    }

    /// Puts something else in front of the paid image models; tests stand
    /// in for them here. Unset, runs ask the host's image model with the
    /// person's keys.
    pub fn set_image_services(&mut self, services: Arc<dyn ImageServices>) {
        self.panel().services = Some(services);
    }

    fn job_store(&mut self) -> Option<Arc<CharacterJobs>> {
        if matches!(self.character_jobs.store, Store::Unresolved) {
            self.character_jobs.store = CharacterJobs::for_user()
                .map_or(Store::Missing, |store| Store::Ready(Arc::new(store)));
        }
        match &self.character_jobs.store {
            Store::Ready(store) => Some(store.clone()),
            Store::Unresolved | Store::Missing => None,
        }
    }

    fn no_store(&mut self) -> Refusal {
        self.panel().error = Some(NO_STORE.to_owned());
        Refusal::new(ErrorCode::BadRequest, NO_STORE)
    }

    /// Opens the panel where it was, reading the jobs again; on the job
    /// whose run goes, if one does. The past jobs' dialog gives way to it.
    pub fn open_character_jobs(&mut self) {
        let panel = self.panel();
        panel.open = true;
        panel.past_open = false;
        panel.confirm = None;
        panel.details = None;
        if let Some(running) = panel.run.as_ref().map(|run| run.job.clone())
            && panel.selected() != Some(&running)
        {
            self.select_character_job(&running);
        }
        let panel = self.panel();
        if let Some(ran) = &panel.ran
            && panel.run.is_none()
            && panel.selected.is_none()
        {
            panel.selected = Some(Selected::Job(ran.job.clone()));
        }
        if !self.character_jobs.keys_read {
            self.character_jobs.keys_read = true;
            self.refresh_job_image_models();
        }
        if self.job_store().is_some() {
            self.reload_jobs();
        }
    }

    /// Opens the panel on the drawing or the layers among `paths`, as the
    /// window's entry points hand them over: a drawing opens the job that
    /// already holds it, else starts one; layers, with the pictures beside
    /// them, start a job of their own.
    pub fn open_character_jobs_with(&mut self, paths: Vec<PathBuf>) -> Result<JobId, Refusal> {
        self.open_character_jobs();
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        if let Some(drawing) = opens_drawing(&paths) {
            let path = drawing.to_path_buf();
            return Ok(self.change_jobs("Reading a drawing", true, move |_| {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let id = match store.find_by_drawing(&bytes) {
                    Some(id) => id,
                    None => store
                        .create_from_drawing(&bytes, &file_name(&path))
                        .map_err(|e| e.to_string())?,
                };
                Ok((store, Then::Select(id)))
            }));
        }
        if opens_layers(&paths) {
            return Ok(self.change_jobs("Reading layers", true, move |_| {
                let given = read_layers(&paths)?;
                let id = store
                    .create_from_layers(&given)
                    .map_err(|e| e.to_string())?;
                Ok((store, Then::Select(id)))
            }));
        }
        let panel = self.panel();
        panel.error = Some(NOT_A_SOURCE.to_owned());
        Err(Refusal::new(ErrorCode::BadRequest, NOT_A_SOURCE))
    }

    /// Hides the panel; a run carries on, and the chip stands for it.
    pub fn close_character_jobs(&mut self) {
        let panel = self.panel();
        panel.open = false;
        panel.confirm = None;
    }

    /// Runs `change` on the store on a job, then reads the snapshot again:
    /// of the job it selects, else of the one selected now. A snapshot
    /// overtaken by a later read is dropped and read again.
    fn change_jobs(
        &mut self,
        label: &str,
        mutates: bool,
        change: impl FnOnce(&Editor) -> Result<(Arc<CharacterJobs>, Then), String> + Send + 'static,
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
        self.spawn_job_or(
            JobKind::CharacterJob,
            label,
            None,
            move |host| match change(host) {
                Ok((store, then)) => {
                    let (id, target, viewing) = match &then {
                        Then::Select(id) => (Some(id.clone()), None, None),
                        Then::Stay => (selected, target, viewing),
                    };
                    let snapshot = snapshot(&store, id.as_ref(), target, viewing);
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
        if let Then::Select(id) = then {
            panel.selected = Some(Selected::Job(id));
            panel.step = JobStep::Assets;
        }
        self.apply_snapshot(snapshot);
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        let panel = self.panel();
        panel.list = snapshot.list;
        panel.unreadable = snapshot.unreadable;
        panel.listed = true;
        let Some(Selected::Job(id)) = panel.selected.clone() else {
            panel.job = None;
            // The past jobs' pictures, beside a new character.
            self.read_pictures();
            return;
        };
        let Some(loaded) = snapshot.job.filter(|loaded| loaded.job.id() == &id) else {
            if panel.unreadable.iter().any(|job| job.id == id) {
                // Shown for its reason; nothing else of it can be read.
                panel.job = None;
                panel.target = None;
                panel.content = None;
                self.read_pictures();
                return;
            }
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
        let Some(store) = self.job_store() else {
            return;
        };
        let panel = &self.character_jobs;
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
            move |_| {
                pictures_of(
                    &store,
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

    /// Asks the store which units the selected job can run, which looks at
    /// the layers pictures are drawn from.
    fn check_units(&mut self) {
        let Some(store) = self.job_store() else {
            return;
        };
        let panel = self.panel();
        let Some(loaded) = panel.loaded_job() else {
            return;
        };
        let job = loaded.job.clone();
        let key = (job.id().clone(), job.revision());
        let done = loaded.checked.is_some() && panel.checked_for.as_ref() == Some(&key);
        if done || panel.checking.as_ref() == Some(&key) {
            return;
        }
        panel.checking = Some(key.clone());
        panel.busy += 1;
        panel.checks += 1;
        let failed = key.clone();
        self.spawn_job_or(
            JobKind::CharacterJob,
            "Checking what can be generated".to_owned(),
            None,
            move |_| store.units(&job),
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
        if let Some(zip) = opens_character(&paths) {
            let _ = self.import_character_job(zip.to_owned());
            return;
        }
        if self.character_jobs.past_open {
            // Among past jobs nothing is selected to give it to: a drawing
            // or layers start or reopen their job on the steps. The refusal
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

    /// Reads the list and the selected job again.
    pub fn reload_jobs(&mut self) {
        let Some(store) = self.job_store() else {
            return;
        };
        self.change_jobs("Reading characters", false, move |_| {
            Ok((store, Then::Stay))
        });
    }

    /// Shows the job, with the first file it still needs selected.
    pub fn select_character_job(&mut self, id: &CharacterJobId) {
        let panel = self.panel();
        panel.confirm = None;
        if panel.selected() == Some(id) {
            return;
        }
        panel.step = JobStep::Assets;
        panel.selected = Some(Selected::Job(id.clone()));
        panel.job = None;
        panel.target = None;
        panel.content = None;
        panel.viewing = None;
        panel.viewing_set = None;
        panel.regenerate = false;
        panel.chosen.clear();
        panel.confirm = None;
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

    /// Starts a new character, which is kept once it holds a file.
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

    pub fn rename_character_job(&mut self, id: &CharacterJobId, name: &str) -> Result<(), Refusal> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "a character needs a name",
            ));
        }
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let panel = self.panel();
        if panel.form.job.as_ref() == Some(id) {
            panel.form.name.clone_from(&name);
        }
        let id = id.clone();
        self.change_jobs("Renaming a character", true, move |_| {
            store.rename(&id, &name).map_err(|e| e.to_string())?;
            Ok((store, Then::Stay))
        });
        Ok(())
    }

    /// Asks the person to confirm deleting the job, which removes what was
    /// paid for with it for good.
    pub fn delete_character_job(&mut self, id: &CharacterJobId) -> Result<(), Refusal> {
        if self.character_jobs.running_on(id) {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "stop the character's run before deleting it",
            ));
        }
        self.panel().confirm = Some(id.clone());
        Ok(())
    }

    /// Deletes the job the confirmation asked about.
    pub fn confirm_character_job_delete(&mut self) -> Result<(), Refusal> {
        let Some(id) = self.panel().confirm.take() else {
            return Ok(());
        };
        if self.character_jobs.running_on(&id) {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "stop the character's run before deleting it",
            ));
        }
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let panel = self.panel();
        if panel.details.as_ref() == Some(&id) {
            panel.details = None;
        }
        if panel.selected() == Some(&id) {
            panel.dropped = None;
            panel.step = JobStep::Assets;
            panel.selected = None;
            panel.job = None;
            panel.target = None;
            panel.content = None;
            panel.viewing = None;
            panel.viewing_set = None;
        }
        if panel.ran.as_ref().is_some_and(|ran| ran.job == id) {
            panel.ran = None;
        }
        self.change_jobs("Deleting a character", true, move |_| {
            store.delete(&id).map_err(|e| e.to_string())?;
            Ok((store, Then::Stay))
        });
        Ok(())
    }

    pub fn cancel_character_job_delete(&mut self) {
        self.panel().confirm = None;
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

    /// Opens the past jobs' own dialog, read again, in place of the
    /// steps' one; a run carries on.
    pub fn open_past_jobs(&mut self) {
        if !self.character_jobs.keys_read {
            self.character_jobs.keys_read = true;
            self.refresh_job_image_models();
        }
        let panel = self.panel();
        panel.open = false;
        panel.past_open = true;
        panel.confirm = None;
        panel.details = None;
        panel.error = None;
        self.reload_jobs();
    }

    /// From the steps to the past jobs: "Browse past jobs".
    pub fn browse_past_jobs(&mut self) {
        self.open_past_jobs();
    }

    /// Closes the past jobs' dialog, back to the editor.
    pub fn close_past_jobs(&mut self) {
        let panel = self.panel();
        panel.past_open = false;
        panel.confirm = None;
        panel.details = None;
    }

    /// Opens a past job on its files, the steps' dialog in place of the
    /// past jobs'.
    pub fn open_past_job(&mut self, id: &CharacterJobId) {
        self.close_past_jobs();
        let panel = self.panel();
        panel.open = true;
        self.select_character_job(id);
        self.panel().step = JobStep::Assets;
    }

    /// Starts a new character on the steps' dialog, in place of the past
    /// jobs'.
    pub fn new_character_from_past(&mut self) {
        self.close_past_jobs();
        self.open_new_character(Target::file(DRAWING));
    }

    /// Shows or hides why a job cannot be read, among the past jobs.
    pub fn toggle_past_job_details(&mut self, id: &CharacterJobId) {
        let panel = self.panel();
        panel.details = if panel.details.as_ref() == Some(id) {
            None
        } else {
            Some(id.clone())
        };
    }

    /// Gives the files the person chose or dropped as `target`: one file
    /// as that file, a PSD or a folder of layers as a new layer set. A new
    /// character is kept with it, and a drawing starts its job.
    pub fn give_job_files(
        &mut self,
        target: Target,
        paths: Vec<PathBuf>,
    ) -> Result<JobId, Refusal> {
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let job = self.character_jobs.selected().cloned();
        let one_file = match (&target, paths.as_slice()) {
            (Target::File(_), [path]) if path.is_file() && !has_extension(path, "psd") => {
                Some(path.clone())
            }
            _ => None,
        };
        if let (Target::File(key), Some(path)) = (&target, one_file) {
            let key = key.clone();
            return Ok(self.change_jobs("Reading a file", true, move |_| {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let name = file_name(&path);
                let given = |id: &CharacterJobId| {
                    store
                        .give(id, &key, &bytes, &name)
                        .map_err(|e| e.to_string())
                };
                let then = match job {
                    Some(id) => {
                        given(&id)?;
                        Then::Stay
                    }
                    None if key == DRAWING => Then::Select(
                        store
                            .create_from_drawing(&bytes, &name)
                            .map_err(|e| e.to_string())?,
                    ),
                    None => {
                        let id = store.create(NEW_NAME).map_err(|e| e.to_string())?;
                        if let Err(error) = given(&id) {
                            let _ = store.delete(&id);
                            return Err(error);
                        }
                        Then::Select(id)
                    }
                };
                Ok((store, then))
            }));
        }
        if !opens_layers(&paths) {
            let panel = self.panel();
            panel.error = Some(NOT_A_SOURCE.to_owned());
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_A_SOURCE));
        }
        let panel = self.panel();
        panel.target = Some(Target::Layers);
        Ok(self.change_jobs("Reading layers", true, move |_| {
            let given = read_layers(&paths)?;
            let then = match job {
                Some(id) => {
                    store.give_layers(&id, &given).map_err(|e| e.to_string())?;
                    Then::Stay
                }
                None => Then::Select(
                    store
                        .create_from_layers(&given)
                        .map_err(|e| e.to_string())?,
                ),
            };
            Ok((store, then))
        }))
    }

    /// Writes a copy of the file's current version to `path`: a layer as
    /// large as its canvas.
    pub fn save_job_file_copy(&mut self, key: &str, path: PathBuf) -> Result<JobId, Refusal> {
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let Some(id) = self.character_jobs.selected().cloned() else {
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
            move |_| {
                let bytes = match key.strip_prefix(LAYERS) {
                    Some(tag) if key != LAYER_INFO => store.full_canvas_layer(&id, tag),
                    _ => store.file_bytes(&id, &key, None),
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

    /// Writes the job, all it was given and paid for, to a zip file at
    /// `path`.
    pub fn export_character_job(
        &mut self,
        id: &CharacterJobId,
        path: PathBuf,
    ) -> Result<JobId, Refusal> {
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let id = id.clone();
        Ok(self.spawn_job(
            JobKind::CharacterJob,
            "Exporting a character",
            None,
            move |_| store.export_zip(&id, &path).map_err(|e| e.to_string()),
            |workbench, written| {
                if let Err(error) = written {
                    workbench.notify(
                        NoticeLevel::Error,
                        None,
                        format!("The character could not be exported: {error}"),
                    );
                }
            },
        ))
    }

    /// Adds the job a zip file from [`Self::export_character_job`] holds,
    /// as a copy, then opens the panel on it.
    pub fn import_character_job(&mut self, path: PathBuf) -> Result<JobId, Refusal> {
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        Ok(self.spawn_job(
            JobKind::CharacterJob,
            "Importing a character",
            None,
            move |_| store.import_zip(&path).map_err(|e| e.to_string()),
            |workbench, imported| match imported {
                Ok(id) => workbench.open_past_job(&id),
                Err(error) => {
                    workbench.notify(
                        NoticeLevel::Error,
                        None,
                        format!("The character could not be imported: {error}"),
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
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let Some(id) = self.character_jobs.selected().cloned() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let key = key.to_owned();
        self.panel().viewing = None;
        Ok(self.change_jobs("Changing a file", true, move |_| {
            store
                .make_current(&id, &key, version)
                .map_err(|e| e.to_string())?;
            Ok((store, Then::Stay))
        }))
    }

    /// Makes another layer set of the selected job current.
    pub fn use_job_layer_set(&mut self, set: u32) -> Result<JobId, Refusal> {
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let Some(id) = self.character_jobs.selected().cloned() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        self.panel().viewing_set = None;
        Ok(self.change_jobs("Changing the layers", true, move |_| {
            store
                .make_set_current(&id, set)
                .map_err(|e| e.to_string())?;
            Ok((store, Then::Stay))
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
        let Some(at) = picture_slot(unit) else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "the layers are always split by Gemini",
            ));
        };
        self.panel().picture_services[at] = Some(service);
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
            job: loaded.job.id().clone(),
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
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        self.panel().prompt = None;
        let text = (!reset).then_some(draft.text);
        self.change_jobs("Keeping the prompt", true, move |_| {
            store
                .set_prompt(&draft.job, draft.unit, text.as_deref())
                .map_err(|e| e.to_string())?;
            Ok((store, Then::Stay))
        });
        Ok(())
    }

    /// Runs the ticked units, and those they bring, on the selected job:
    /// each paid response is kept the moment it arrives, so a unit that
    /// fails or a stop loses nothing paid for.
    pub fn generate(&mut self) -> Result<JobId, Refusal> {
        if let Some(why) = self.character_jobs.generate_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let panel = &self.character_jobs;
        let Some(loaded) = panel.loaded_job() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let id = loaded.job.id().clone();
        let name = loaded.job.name().to_owned();
        let plan = loaded
            .job
            .plan(&panel.asked())
            .map_err(|why| Refusal::new(ErrorCode::BadRequest, why))?;
        let records: Records = Arc::new(Mutex::new(
            panel
                .closure()
                .into_iter()
                .map(|unit| (unit, panel.service_of(unit), UnitState::Waiting))
                .collect(),
        ));
        let services = panel.services.clone();
        let stale = panel.stale.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let inbox = self.inbox();
        let clock = self.clock.clone();
        let (heard, stop, job) = (records.clone(), cancel.clone(), id.clone());
        let label = format!("Generating {name}");
        let spawned = self.spawn_job_or(
            JobKind::CharacterJob,
            label,
            None,
            move |host| {
                let events = |event: UnitEvent| {
                    let now = clock.now();
                    let mut units = heard.lock().unwrap_or_else(PoisonError::into_inner);
                    let (unit, state) = match event {
                        UnitEvent::Started(unit) => (unit, None),
                        UnitEvent::Finished(unit) => (unit, Some(None)),
                        UnitEvent::Failed(unit, failure) => (unit, Some(Some(failure))),
                    };
                    if let Some((_, service, at)) = units.iter_mut().find(|(u, _, _)| *u == unit) {
                        *at = match (state, &*at) {
                            (None, _) => UnitState::Running { since: now },
                            (Some(None), UnitState::Running { since }) => UnitState::Done {
                                took: now.saturating_duration_since(*since),
                            },
                            (Some(None), _) => UnitState::Done {
                                took: Duration::ZERO,
                            },
                            (Some(Some(failure)), _) => UnitState::Failed(Problem::of(
                                unit,
                                *service,
                                failure.code,
                                &failure.message,
                            )),
                        };
                    }
                    drop(units);
                    stale.store(true, Ordering::Relaxed);
                    inbox.push(Message::Progress);
                };
                let ran = match &services {
                    Some(services) => store.run(&job, &plan, &**services, &events, &stop),
                    None => match host.image_model() {
                        Some(model) => store.run(&job, &plan, model, &events, &stop),
                        None => Err(EditorError::BadRequest(
                            "this editor has nowhere to keep an image model".to_owned(),
                        )),
                    },
                };
                ran.map_err(|error| match error {
                    EditorError::JobChanged(_) => JOB_CHANGED.to_owned(),
                    error => error.to_string(),
                })
            },
            Self::run_ended,
            |workbench, failure| workbench.run_ended(Err(failure)),
        );
        let panel = self.panel();
        panel.error = None;
        panel.ran = None;
        panel.ticked = None;
        panel.regenerate = false;
        panel.run = Some(Run {
            job: id,
            name,
            cancel,
            units: records,
        });
        Ok(spawned)
    }

    fn run_ended(&mut self, outcome: Result<RunOutcome, String>) {
        let panel = self.panel();
        let Some(run) = panel.run.take() else {
            return;
        };
        panel.ticked = None;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                panel.error = Some(error.clone());
                if !panel.open {
                    let text = format!("Generating for {} stopped: {error}", run.name);
                    self.notify(NoticeLevel::Error, None, text);
                }
                self.reload_jobs();
                return;
            }
        };
        let mut units = records_of(&run.units);
        for (unit, service, state) in &mut units {
            let Some(end) = outcome.end(*unit) else {
                continue;
            };
            *state = match (end, &*state) {
                (UnitEnd::Done, UnitState::Done { took }) => UnitState::Done { took: *took },
                (UnitEnd::Done, _) => UnitState::Done {
                    took: Duration::ZERO,
                },
                (UnitEnd::Failed(_), UnitState::Failed(problem)) => {
                    UnitState::Failed(problem.clone())
                }
                (UnitEnd::Failed(failure), _) => {
                    UnitState::Failed(Problem::of(*unit, *service, failure.code, &failure.message))
                }
                (UnitEnd::Stopped, _) => UnitState::Stopped,
                (UnitEnd::Skipped, _) => UnitState::Skipped,
            };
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

    /// Stops the run before its next request; what was paid for is kept.
    pub fn stop_generating(&mut self) -> bool {
        let Some(run) = &self.character_jobs.run else {
            return false;
        };
        run.cancel.store(true, Ordering::Relaxed);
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
        if self.character_jobs.stale.swap(false, Ordering::Relaxed) {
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
                    host.handle(Request {
                        id: 0,
                        command: Command::ImageModelGet {
                            service: Some(service),
                        },
                    })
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
                let request = Request {
                    id: 0,
                    command: Command::ImageModelSet {
                        service: Some(service),
                        model,
                        remove_key,
                    },
                };
                (host.handle_with(request, attachments).0, secret)
            },
            move |workbench, (reply, secret)| {
                workbench.job_image_model_read(service, reply, &secret);
                workbench.next_job_model_change();
            },
            move |workbench, failure| workbench.key_save_failed(&failure, &typed),
        );
    }

    /// Edits the model's name in the Rig tab; [`Self::commit_rig_name`]
    /// keeps it.
    pub fn set_rig_name(&mut self, name: &str) {
        name.clone_into(&mut self.panel().form.name);
    }

    /// Renames the job to the name typed in the Rig tab.
    pub fn commit_rig_name(&mut self) -> Result<(), Refusal> {
        let Some(id) = self.character_jobs.selected().cloned() else {
            return Ok(());
        };
        let name = self.character_jobs.form.name.trim().to_owned();
        let same = self
            .character_jobs
            .loaded_job()
            .is_some_and(|loaded| loaded.job.name() == name);
        if same {
            return Ok(());
        }
        self.rename_character_job(&id, &name)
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
        let Some(id) = self.character_jobs.form.job.clone() else {
            return;
        };
        let Ok(settings) = self.character_jobs.form.settings() else {
            return;
        };
        let Some(store) = self.job_store() else {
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
            move |_| {
                store
                    .set_rig_settings(&id, settings)
                    .map_err(|e| e.to_string())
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

    /// Rigs the selected job on a job with the Rig tab's settings and opens
    /// it as a new session in its own tab, then closes the panel. Rigging
    /// again makes another tab.
    pub fn create_character(&mut self) -> Result<JobId, Refusal> {
        if let Some(why) = self.character_jobs.rig_blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let Some(store) = self.job_store() else {
            return Err(self.no_store());
        };
        let panel = &self.character_jobs;
        let Some(loaded) = panel.loaded_job() else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "no character is chosen",
            ));
        };
        let id = loaded.job.id().clone();
        let typed = panel.form.name.trim().to_owned();
        let rename = (!typed.is_empty() && typed != loaded.job.name()).then_some(typed);
        let settings = panel
            .form
            .settings()
            .map_err(|why| Refusal::new(ErrorCode::BadRequest, why))?;
        let form = &mut self.panel().form;
        form.rigging = true;
        form.error = None;
        let label = format!("Rigging {}", loaded_name(&self.character_jobs));
        Ok(self.start_rig(label, move |host| {
            let rigged = (|| {
                if let Some(name) = &rename {
                    store.rename(&id, name)?;
                }
                store.set_rig_settings(&id, settings)?;
                let rigged = store.rig(&id)?;
                let (session, mut warnings) = host.open_model(rigged.model, &rigged.name)?;
                warnings.extend(rigged.warnings);
                Ok::<_, EditorError>((session, rigged.name, warnings))
            })();
            rigged.map_err(|e| e.to_string())
        }))
    }

    /// Rigs on a job; the Rig tab lets go of rigging however it ends.
    fn start_rig(
        &mut self,
        label: String,
        rig: impl FnOnce(&Editor) -> Result<(SessionId, String, Vec<String>), String> + Send + 'static,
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

    fn rigged(&mut self, rigged: Result<(SessionId, String, Vec<String>), String>) {
        self.panel().form.rigging = false;
        match rigged {
            Ok((session, name, warnings)) => {
                self.panel().open = false;
                self.character_made(session, &name, warnings);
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

    fn character_made(&mut self, session: SessionId, name: &str, warnings: Vec<String>) {
        for warning in warnings {
            let text = if words::about_head(&warning) {
                words::HEAD_UNREAD.to_owned()
            } else {
                warning
            };
            self.notify(NoticeLevel::Warning, Some(session), text);
        }
        let drafting = self
            .active_replica()
            .and_then(crate::Replica::mesh)
            .is_some_and(crate::MeshMode::dirty);
        if drafting {
            self.notify(NoticeLevel::Info, Some(session), words::READY_IN_ITS_TAB);
        } else if let Err(refusal) = self.show(session) {
            self.notify(NoticeLevel::Error, Some(session), refusal.message);
        }
        self.notify(NoticeLevel::Info, Some(session), words::ready(name, true));
    }
}

fn loaded_name(panel: &JobPanel) -> String {
    panel
        .loaded_job()
        .map_or_else(String::new, |loaded| loaded.job.name().to_owned())
}

impl JobPanel {
    /// Why the character cannot be rigged now.
    /// Why the job cannot go on to rigging yet: what it still lacks.
    fn rig_blocker(&self) -> Option<String> {
        if self.store_missing() {
            return Some(NO_STORE.to_owned());
        }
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
        workbench.set_character_jobs(None);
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
