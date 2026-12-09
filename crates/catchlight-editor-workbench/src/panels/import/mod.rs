//! Creating a character in a new model: from a drawing that Gemini splits
//! into layers, or from the layers See-through split one into; the rigging
//! steps to run; and the pictures that are drawn or picked. The split and
//! the drawn pictures cost money, so they are kept until other artwork is
//! chosen, even when a run fails or is stopped. Also where dropped files
//! are routed.
//!
//! The dialog's stage is not stored: [`Importer::stage`] reads it from what
//! is chosen and what runs.
//!
//! The React editor's `layer-import.ts`, `import-panel.tsx` and the drop
//! handling in `CatchlightEditor.tsx` are the record of what layer import
//! does there; drawings and head turns are the native Editor's alone.

mod art;
mod dialog;
mod drop;
mod layers;
mod run;
mod view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    ApiKeySource, Command, ErrorCode, ExpressionArtKind, ImageService, Reply, Request,
    ResponseBody, RigOptions, SessionId,
};
pub use catchlight_editor_server::SplitStep;
use catchlight_editor_server::{Attachments, SplitBody};

use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

pub use art::{ArtDrawer, HostDrawer};
pub use dialog::*;
pub use drop::{DRAWING_EXTENSIONS, Dropped, opens_drawing, opens_layers, opens_model};
pub use layers::{Layers, file_key};
use run::{Outcome, Plan, Rigged, Running, Source, Tasks};
pub use run::{Problem, Task, TaskState};
pub use view::{
    ArtAction, ArtRow, ImageModelView, ImportView, KeyView, LayersSection, PictureRow, StepRow,
};

/// A character drawing to split into layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawing {
    /// The file's stem: the new model's name until the person renames it.
    pub title: String,
    pub bytes: Arc<[u8]>,
}

/// The rigging steps, each on by default as on the web.
pub const DEFAULT_OPTIONS: RigOptions = RigOptions {
    blush: true,
    hair_shadow: true,
    clothing_shadows: true,
    tune_hair: true,
};

pub const ART: [ExpressionArtKind; 3] = [
    ExpressionArtKind::MouthSheet,
    ExpressionArtKind::ClosedEyes,
    ExpressionArtKind::HeadGraph,
];

pub const SERVICES: [ImageService; 2] = [ImageService::OpenAi, ImageService::Gemini];

pub const READY_IN_ITS_TAB: &str = "The import is ready in its own tab.";

/// How often the Create stage's times move while a run goes.
const TICK: Duration = Duration::from_secs(1);

/// What the dialog starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Drawing,
    /// See-through's layers.
    Layers,
}

/// Where the dialog is, read from the importer's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Choosing the drawing or the layers.
    Source(Route),
    Review(Route),
    /// Running, or stopped by a task that failed.
    Create(Route),
    Ready,
}

/// Where a picture comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtSource {
    /// Left out.
    None,
    /// Drawn by the image model, at a cost.
    #[default]
    Draw,
    /// A file the person picked, or one found beside the layers.
    File,
}

/// One of the optional rigging steps.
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

/// A picture that goes with See-through's layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// The original drawing, which restores details the layers lost.
    Drawing,
    /// See-through's head cut-out, which helps restore the ears.
    Head,
}

impl Picture {
    const fn attachment(self) -> &'static str {
        match self {
            Self::Drawing => "drawing",
            Self::Head => "head",
        }
    }
}

/// One picture's choice and what is held for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtChoice {
    pub source: ArtSource,
    pub drawn: Option<Arc<[u8]>>,
    pub picked: Option<Arc<[u8]>>,
    /// The file's name, when [`Self::picked`] was found beside the layers.
    pub found: Option<String>,
}

impl ArtChoice {
    /// The picture the run would use as it is.
    #[must_use]
    pub const fn shown(&self) -> Option<&Arc<[u8]>> {
        match self.source {
            ArtSource::Draw => self.drawn.as_ref(),
            ArtSource::File => self.picked.as_ref(),
            ArtSource::None => None,
        }
    }

    /// Drawing it is still to be paid for.
    fn to_draw(&self) -> bool {
        self.source == ArtSource::Draw && self.drawn.is_none()
    }
}

/// Which image model draws, and where its key comes from; never the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageModelInfo {
    pub model: String,
    pub key: ApiKeySource,
}

/// A change to the image model's settings.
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

#[derive(Debug)]
struct Run {
    job: JobId,
    cancel: Arc<AtomicBool>,
}

/// What a character made from a run holds, for the Ready stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub session: SessionId,
    pub name: String,
    pub drawing: Option<Arc<[u8]>>,
    pub layers: usize,
    /// The pictures rigged in.
    pub pictures: Vec<ExpressionArtKind>,
    /// Head turns were given but could not be read.
    pub head_unread: bool,
    /// Its drawing was split, at a cost.
    pub split: bool,
    /// Some of its pictures were drawn, at a cost.
    pub drew: bool,
}

/// What the guard held back, to carry on once it lets it through.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Open(Option<Route>, Vec<PathBuf>),
    Start,
}

/// Import's working state. It belongs to no session: a run makes a new
/// one.
#[derive(Debug)]
pub struct Importer {
    open: bool,
    route: Route,
    /// The layers to rig: See-through's, or the drawing's once split.
    layers: Option<Layers>,
    /// The drawing chosen to split, kept beside its split.
    drawing: Option<Drawing>,
    /// The new model's name, as the person edits it; blank is the title.
    name: String,
    /// The body's layers of the drawing's split, once paid for, which a
    /// split that stopped after them starts from. Held by a split running.
    body: Arc<Mutex<Option<SplitBody>>>,
    /// Which service draws on the layers route; a drawing is Gemini's.
    service: ImageService,
    options: RigOptions,
    art: [ArtChoice; 3],
    /// Art last turned off by hand; pictures found beside layers do not
    /// turn paid drawing back on.
    opted_out: [bool; 3],
    /// Each service's settings, by [`SERVICES`].
    image_models: [Option<ImageModelInfo>; 2],
    /// A service refused its saved key, until another is saved.
    key_refused: [bool; 2],
    /// Files being read.
    reads: usize,
    run: Option<Run>,
    /// The latest run's tasks, which outlast it when one failed.
    tasks: Tasks,
    /// A task of the latest run failed, and the person has not gone back.
    failed: bool,
    made: Option<Made>,
    /// When the views were last told the time moved.
    ticked: Option<Instant>,
    error: Option<String>,
    /// Counts changes of artwork, so a run from older artwork is dropped.
    artwork: u64,
    /// Image model changes not yet sent, in order; one runs at a time.
    changes: Vec<(ImageService, ModelChange)>,
    changing: bool,
    resume: Option<Step>,
    drawer: Arc<dyn ArtDrawer>,
}

impl Default for Importer {
    fn default() -> Self {
        Self {
            open: false,
            route: Route::Drawing,
            layers: None,
            drawing: None,
            name: String::new(),
            body: Arc::default(),
            service: ImageService::OpenAi,
            options: DEFAULT_OPTIONS,
            art: Default::default(),
            opted_out: [false; 3],
            image_models: [None, None],
            key_refused: [false; 2],
            reads: 0,
            run: None,
            tasks: Arc::default(),
            failed: false,
            made: None,
            ticked: None,
            error: None,
            artwork: 0,
            changes: Vec::new(),
            changing: false,
            resume: None,
            drawer: Arc::new(HostDrawer),
        }
    }
}

const fn slot(kind: ExpressionArtKind) -> usize {
    match kind {
        ExpressionArtKind::MouthSheet => 0,
        ExpressionArtKind::ClosedEyes => 1,
        ExpressionArtKind::HeadGraph => 2,
    }
}

const fn service_slot(service: ImageService) -> usize {
    match service {
        ImageService::OpenAi => 0,
        ImageService::Gemini => 1,
    }
}

/// The `session_create` attachment a picture goes in.
const fn art_attachment(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "mouth_sheet",
        ExpressionArtKind::ClosedEyes => "closed_eyes",
        ExpressionArtKind::HeadGraph => "head_graph",
    }
}

fn attachments(artwork: &[(String, Arc<[u8]>)]) -> Attachments {
    artwork
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.to_vec()))
        .collect()
}

/// `message` with every trace of `secret` taken out.
fn redact(message: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.is_empty() {
        message.to_owned()
    } else {
        message.replace(secret, "…")
    }
}

/// The host's warning when the head turns could not be read.
fn about_head(warning: &str) -> bool {
    warning.contains("head graph")
}

impl Importer {
    /// A run goes, or a file is being read.
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.run.is_some() || self.reads > 0
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.run.is_some()
    }

    #[must_use]
    pub const fn route(&self) -> Route {
        self.route
    }

    #[must_use]
    pub const fn layers(&self) -> Option<&Layers> {
        self.layers.as_ref()
    }

    #[must_use]
    pub const fn drawing(&self) -> Option<&Drawing> {
        self.drawing.as_ref()
    }

    #[must_use]
    pub const fn made(&self) -> Option<&Made> {
        self.made.as_ref()
    }

    /// The service that draws: Gemini for a drawing, else the person's
    /// choice.
    #[must_use]
    pub const fn service(&self) -> ImageService {
        match self.route {
            Route::Drawing => ImageService::Gemini,
            Route::Layers => self.service,
        }
    }

    #[must_use]
    pub const fn art(&self, kind: ExpressionArtKind) -> &ArtChoice {
        &self.art[slot(kind)]
    }

    /// The latest run's tasks and how each went.
    #[must_use]
    pub fn tasks(&self) -> Vec<(Task, TaskState)> {
        run::tasks_of(&self.tasks)
    }

    /// What the route starts from is chosen.
    const fn chosen(&self) -> bool {
        match self.route {
            Route::Drawing => self.drawing.is_some(),
            Route::Layers => self.layers.is_some() && self.drawing.is_none(),
        }
    }

    #[must_use]
    pub const fn stage(&self) -> Stage {
        if self.made.is_some() {
            Stage::Ready
        } else if self.run.is_some() || self.failed {
            Stage::Create(self.route)
        } else if self.chosen() {
            Stage::Review(self.route)
        } else {
            Stage::Source(self.route)
        }
    }

    /// The name the new model takes.
    #[must_use]
    pub fn name(&self) -> &str {
        let typed = self.name.trim();
        if !typed.is_empty() {
            return typed;
        }
        match (self.route, &self.drawing, &self.layers) {
            (Route::Drawing, Some(drawing), _) => &drawing.title,
            (_, _, Some(layers)) => &layers.title,
            _ => "character",
        }
    }

    /// A drawing is chosen and not split yet.
    const fn to_split(&self) -> bool {
        matches!(self.route, Route::Drawing) && self.drawing.is_some() && self.layers.is_none()
    }

    /// The split's body layers are paid for; false while a split holds them.
    fn body_kept(&self) -> bool {
        matches!(self.body.try_lock().as_deref(), Ok(Some(_)))
    }

    /// Pictures still to draw.
    fn to_draw(&self) -> usize {
        self.art.iter().filter(|a| a.to_draw()).count()
    }

    const fn image_model(&self, service: ImageService) -> Option<&ImageModelInfo> {
        self.image_models[service_slot(service)].as_ref()
    }

    /// The service's key is wanted and missing, or was refused.
    fn key_wanted(&self) -> bool {
        let service = self.service();
        let wanted = self.to_split() || self.to_draw() > 0;
        let missing = self
            .image_model(service)
            .is_some_and(|m| m.key == ApiKeySource::Missing);
        wanted && (missing || self.key_refused[service_slot(service)])
    }

    /// Other artwork was taken: the pictures beside it become the art, and
    /// pictures picked for the old artwork are let go.
    fn took_artwork(&mut self, beside: &[(ExpressionArtKind, Arc<[u8]>, String)], had: bool) {
        self.forget_drawn();
        for kind in ART {
            let at = slot(kind);
            let found = beside.iter().find(|(k, _, _)| *k == kind);
            let art = &mut self.art[at];
            if let Some((_, bytes, file)) = found {
                art.source = ArtSource::File;
                art.picked = Some(bytes.clone());
                art.found = Some(file.clone());
            } else if had || art.found.is_some() {
                if art.source == ArtSource::File {
                    art.source = if self.opted_out[at] {
                        ArtSource::None
                    } else {
                        ArtSource::Draw
                    };
                }
                art.picked = None;
                art.found = None;
            }
        }
    }

    fn forget_drawn(&mut self) {
        self.artwork += 1;
        self.failed = false;
        self.tasks = Arc::default();
        for art in &mut self.art {
            art.drawn = None;
        }
    }

    /// The person starts over after a character was made.
    fn reset(&mut self) {
        let keep = Self {
            open: self.open,
            route: self.route,
            service: self.service,
            options: self.options,
            opted_out: self.opted_out,
            image_models: self.image_models.clone(),
            key_refused: self.key_refused,
            artwork: self.artwork + 1,
            drawer: self.drawer.clone(),
            ..Self::default()
        };
        let mut art = keep;
        for (at, choice) in art.art.iter_mut().enumerate() {
            if art.opted_out[at] {
                choice.source = ArtSource::None;
            }
        }
        *self = art;
    }

    /// The tasks a run from here has, each kept done when it was done
    /// before.
    fn plan_tasks(&self) -> Vec<(Task, TaskState)> {
        let before = self.tasks();
        let kept = |task: Task| {
            before.iter().find_map(|(t, state)| match state {
                TaskState::Done { took } if *t == task => Some(TaskState::Done { took: *took }),
                _ => None,
            })
        };
        let mut tasks = Vec::new();
        if self.route == Route::Drawing {
            let split = !self.to_split();
            let body = split || self.body_kept();
            for (task, done) in [(Task::Body, body), (Task::Face, split)] {
                let state = if done {
                    kept(task).unwrap_or(TaskState::Done {
                        took: Duration::ZERO,
                    })
                } else {
                    TaskState::Waiting
                };
                tasks.push((task, state));
            }
        }
        for kind in ART {
            let art = &self.art[slot(kind)];
            let task = Task::Picture(kind);
            if art.to_draw() {
                tasks.push((task, TaskState::Waiting));
            } else if art.source == ArtSource::Draw
                && let Some(done) = kept(task)
            {
                tasks.push((task, done));
            }
        }
        tasks.push((Task::Rig, TaskState::Waiting));
        tasks
    }
}

impl Workbench {
    #[must_use]
    pub const fn importer(&self) -> &Importer {
        &self.importer
    }

    /// Puts something else in front of the image model; tests stand in for
    /// the paid service here.
    pub fn set_art_drawer(&mut self, drawer: Arc<dyn ArtDrawer>) {
        self.importer.drawer = drawer;
    }

    fn importer_mut(&mut self) -> &mut Importer {
        self.changes.bump();
        &mut self.importer
    }

    fn refuse_busy(&mut self) -> Result<(), Refusal> {
        if self.importer.busy() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "the import is busy; wait for it to finish",
            ));
        }
        Ok(())
    }

    /// When the Create stage's times next move.
    pub(crate) fn import_wake(&self) -> Option<Instant> {
        self.importer.run.as_ref()?;
        Some(self.importer.ticked.unwrap_or_else(|| self.clock.now()) + TICK)
    }

    /// Tells the views the time moved, once a second while a run goes.
    pub(crate) fn import_tick(&mut self) {
        if self.importer.run.is_none() {
            return;
        }
        let now = self.clock.now();
        let due = self.importer.ticked.is_none_or(|at| now >= at + TICK);
        if due {
            self.importer_mut().ticked = Some(now);
        }
    }

    /// Opens the dialog where it was. A mesh draft with unapplied changes
    /// in the active tab asks first; the UI then runs
    /// [`Self::import_resumed`] when [`Self::take_resumed`] hands back
    /// [`Guarded::Import`].
    pub fn open_import(&mut self) -> Result<(), Refusal> {
        self.import_step(Step::Open(None, Vec::new()))
    }

    /// Opens the dialog on `route`'s first stage, unless a run goes.
    pub fn open_import_at(&mut self, route: Route) -> Result<(), Refusal> {
        self.import_step(Step::Open(Some(route), Vec::new()))
    }

    fn import_step(&mut self, step: Step) -> Result<(), Refusal> {
        if self.guard(Guarded::Import)? {
            self.run_step(step)
        } else {
            self.importer_mut().resume = Some(step);
            Ok(())
        }
    }

    /// Carries on with the import the guard held back.
    pub fn import_resumed(&mut self) -> Result<(), Refusal> {
        match self.importer_mut().resume.take() {
            Some(step) => self.run_step(step),
            None => Ok(()),
        }
    }

    fn run_step(&mut self, step: Step) -> Result<(), Refusal> {
        match step {
            Step::Open(route, paths) => {
                let first = !self.importer.open;
                let importer = self.importer_mut();
                importer.open = true;
                if let Some(route) = route {
                    importer.made = None;
                    if importer.run.is_none() && !importer.failed {
                        importer.route = route;
                    }
                }
                if first {
                    self.refresh_image_models();
                }
                if !paths.is_empty() && !self.importer.busy() {
                    self.choose_layers(paths)?;
                }
                Ok(())
            }
            Step::Start => self.start_import_now().map(drop),
        }
    }

    /// Moves between the drawing and the layers routes; what was chosen on
    /// each is kept until something else is.
    pub fn set_import_route(&mut self, route: Route) -> Result<(), Refusal> {
        self.refuse_busy()?;
        let importer = self.importer_mut();
        importer.route = route;
        importer.failed = false;
        Ok(())
    }

    /// Hides the dialog; a run carries on. A finished character's summary
    /// goes away.
    pub fn close_import(&mut self) {
        let importer = self.importer_mut();
        importer.open = false;
        importer.made = None;
    }

    /// Names the new model; blank is the drawing's or the layers' name.
    pub fn set_import_name(&mut self, name: &str) {
        name.clone_into(&mut self.importer_mut().name);
    }

    /// Reads the See-through export among `paths`, files or a folder, on a
    /// job. Its pictures beside the layers become the art. One image alone
    /// is instead the drawing to split.
    pub fn choose_layers(&mut self, paths: Vec<PathBuf>) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        if let Some(drawing) = opens_drawing(&paths) {
            return Ok(self.choose_drawing(drawing.to_path_buf()));
        }
        let importer = self.importer_mut();
        importer.reads += 1;
        importer.error = None;
        importer.route = Route::Layers;
        importer.failed = false;
        importer.made = None;
        Ok(self.spawn_job(
            crate::JobKind::LayerImport,
            "Reading layers",
            None,
            move |_| layers::read(&paths),
            Self::layers_read,
        ))
    }

    fn layers_read(&mut self, found: Result<layers::Found, String>) {
        let importer = self.importer_mut();
        importer.reads -= 1;
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                importer.error = Some(error);
                return;
            }
        };
        let had = importer.layers.replace(found.layers).is_some() || importer.drawing.is_some();
        importer.drawing = None;
        importer.name.clear();
        importer.body = Arc::default();
        importer.took_artwork(&found.beside, had);
    }

    fn choose_drawing(&mut self, path: PathBuf) -> JobId {
        let importer = self.importer_mut();
        importer.reads += 1;
        importer.error = None;
        importer.route = Route::Drawing;
        importer.failed = false;
        importer.made = None;
        let title = path.file_stem().map_or_else(
            || "drawing".to_owned(),
            |s| s.to_string_lossy().into_owned(),
        );
        self.spawn_job(
            crate::JobKind::LayerImport,
            "Reading a drawing",
            None,
            move |_| std::fs::read(&path).map_err(|e| e.to_string()),
            move |workbench, read| workbench.drawing_read(title, read),
        )
    }

    fn drawing_read(&mut self, title: String, read: Result<Vec<u8>, String>) {
        let importer = self.importer_mut();
        importer.reads -= 1;
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) => {
                importer.error = Some(error);
                return;
            }
        };
        let had = importer.layers.take().is_some() || importer.drawing.is_some();
        importer.drawing = Some(Drawing {
            title,
            bytes: bytes.into(),
        });
        importer.name.clear();
        importer.body = Arc::default();
        importer.took_artwork(&[], had);
    }

    /// Sets the drawing or the head cut-out that goes with the layers, or
    /// with `None` removes it, reading the file on a job.
    pub fn choose_picture(
        &mut self,
        picture: Picture,
        path: Option<PathBuf>,
    ) -> Result<Option<JobId>, Refusal> {
        self.refuse_busy()?;
        if self.importer.layers.is_none() || self.importer.drawing.is_some() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "choose See-through's layers first",
            ));
        }
        let Some(path) = path else {
            self.picture_read(picture, Ok(None));
            return Ok(None);
        };
        self.importer_mut().reads += 1;
        Ok(Some(self.spawn_job(
            crate::JobKind::LayerImport,
            "Reading a picture",
            None,
            move |_| std::fs::read(&path).map(Some).map_err(|e| e.to_string()),
            move |workbench, read| {
                workbench.importer_mut().reads -= 1;
                workbench.picture_read(picture, read);
            },
        )))
    }

    fn picture_read(&mut self, picture: Picture, read: Result<Option<Vec<u8>>, String>) {
        let importer = self.importer_mut();
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) => {
                importer.error = Some(error);
                return;
            }
        };
        let Some(layers) = &mut importer.layers else {
            return;
        };
        let name = picture.attachment();
        layers.artwork.retain(|(held, _)| held != name);
        if let Some(bytes) = bytes {
            layers.artwork.push((name.to_owned(), bytes.into()));
        }
        importer.forget_drawn();
    }

    pub fn set_rig_step(&mut self, step: RigStep, on: bool) {
        *step.on(&mut self.importer_mut().options) = on;
    }

    /// Ticks a picture on or off. On, it is the person's own picture when
    /// one is held, else drawn.
    pub fn set_art_on(&mut self, kind: ExpressionArtKind, on: bool) {
        let importer = self.importer_mut();
        importer.opted_out[slot(kind)] = !on;
        let art = &mut importer.art[slot(kind)];
        art.source = match (on, &art.picked) {
            (false, _) => ArtSource::None,
            (true, Some(_)) => ArtSource::File,
            (true, None) => ArtSource::Draw,
        };
    }

    /// Picks the person's own picture in place of drawing one, reading it
    /// on a job.
    pub fn choose_art(&mut self, kind: ExpressionArtKind, path: PathBuf) -> JobId {
        self.importer_mut().reads += 1;
        self.spawn_job(
            crate::JobKind::LayerImport,
            "Reading a picture",
            None,
            move |_| std::fs::read(&path).map_err(|e| e.to_string()),
            move |workbench, read| {
                let importer = workbench.importer_mut();
                importer.reads -= 1;
                match read {
                    Ok(bytes) => {
                        importer.opted_out[slot(kind)] = false;
                        let art = &mut importer.art[slot(kind)];
                        art.picked = Some(bytes.into());
                        art.found = None;
                        art.source = ArtSource::File;
                    }
                    Err(error) => importer.error = Some(error),
                }
            },
        )
    }

    /// Lets go of the person's own picture: the picture is drawn instead.
    pub fn forget_own_art(&mut self, kind: ExpressionArtKind) {
        let art = &mut self.importer_mut().art[slot(kind)];
        art.picked = None;
        art.found = None;
        if art.source == ArtSource::File {
            art.source = ArtSource::Draw;
        }
    }

    /// Lets go of a picture already drawn, so the next run draws it again.
    pub fn draw_again(&mut self, kind: ExpressionArtKind) -> Result<(), Refusal> {
        self.refuse_busy()?;
        self.importer_mut().art[slot(kind)].drawn = None;
        Ok(())
    }

    /// Writes the picture shown for `kind` to `path`, on a job: a drawing
    /// paid for outlives the dialog.
    pub fn save_art(&mut self, kind: ExpressionArtKind, path: PathBuf) -> Result<JobId, Refusal> {
        let art = &self.importer.art[slot(kind)];
        let bytes = art
            .drawn
            .clone()
            .filter(|_| art.source != ArtSource::File)
            .or_else(|| art.shown().cloned())
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "no picture to save"))?;
        Ok(self.spawn_job(
            crate::JobKind::LayerImport,
            "Saving a picture",
            None,
            move |_| std::fs::write(&path, &bytes).map_err(|e| e.to_string()),
            move |workbench, written| {
                if let Err(error) = written {
                    workbench.notify(
                        NoticeLevel::Error,
                        None,
                        format!("The picture could not be saved: {error}"),
                    );
                }
            },
        ))
    }

    /// Reads which image model each service draws with, and whether its key
    /// is saved, on jobs.
    pub fn refresh_image_models(&mut self) {
        for service in SERVICES {
            self.spawn_job(
                crate::JobKind::LayerImport,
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
                move |workbench, reply| workbench.image_model_read(service, reply, ""),
            );
        }
    }

    /// Chooses which service draws the layers' pictures. A drawing is
    /// split by Gemini, so on the drawing route Gemini draws.
    pub fn set_image_service(&mut self, service: ImageService) -> Result<(), Refusal> {
        if self.importer.route == Route::Drawing && service != ImageService::Gemini {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "a drawing is split by Gemini, which draws its pictures too",
            ));
        }
        self.importer_mut().service = service;
        Ok(())
    }

    fn image_model_read(&mut self, service: ImageService, reply: Reply, secret: &str) {
        let importer = self.importer_mut();
        match reply {
            Reply::Ok {
                body: ResponseBody::ImageModel { model, key },
                ..
            } => importer.image_models[service_slot(service)] = Some(ImageModelInfo { model, key }),
            Reply::Err { message, .. } => importer.error = Some(redact(&message, secret)),
            other => tracing::error!(?other, "the image model answered with something else"),
        }
    }

    /// Names the drawing service's image model from now on; blank is its
    /// default.
    pub fn set_image_model(&mut self, model: &str) {
        self.change_image_model(ModelChange::Model(model.to_owned()));
    }

    /// Saves the person's API key for the drawing service in their user
    /// settings. The key goes to the host as bytes and appears in no
    /// notice, error or log.
    pub fn save_image_key(&mut self, key: String) {
        let service = self.importer.service();
        self.importer_mut().key_refused[service_slot(service)] = false;
        self.change_image_model(ModelChange::Key(key));
    }

    pub fn remove_image_key(&mut self) {
        self.change_image_model(ModelChange::RemoveKey);
    }

    fn change_image_model(&mut self, change: ModelChange) {
        let importer = self.importer_mut();
        importer.changes.push((importer.service(), change));
        if !importer.changing {
            self.next_model_change();
        }
    }

    fn next_model_change(&mut self) {
        let importer = self.importer_mut();
        if importer.changes.is_empty() {
            importer.changing = false;
            return;
        }
        let (service, change) = importer.changes.remove(0);
        importer.changing = true;
        importer.error = None;
        self.spawn_job(
            crate::JobKind::LayerImport,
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
                workbench.image_model_read(service, reply, &secret);
                workbench.next_model_change();
            },
        );
    }

    /// Creates the character, or tries again from the task that failed:
    /// splits the drawing if it is not split yet, draws what is still
    /// missing, then rigs the layers into a new session, all on one job.
    /// The new session is shown unless a mesh draft with unapplied changes
    /// is open, which asks before it starts.
    pub fn start_import(&mut self) -> Result<(), Refusal> {
        self.import_step(Step::Start)
    }

    /// Leaves out the pictures that failed and creates the character with
    /// everything else.
    pub fn create_without_failed(&mut self) -> Result<(), Refusal> {
        let failed: Vec<ExpressionArtKind> = self
            .importer
            .tasks()
            .into_iter()
            .filter_map(|(task, state)| match (task, state) {
                (Task::Picture(kind), TaskState::Failed(_)) => Some(kind),
                _ => None,
            })
            .collect();
        if failed.is_empty() {
            return Err(Refusal::new(ErrorCode::BadRequest, "no picture failed"));
        }
        for kind in failed {
            self.set_art_on(kind, false);
        }
        self.start_import()
    }

    /// Back from a task that failed to the review; what was kept stays.
    pub fn import_back(&mut self) {
        if self.importer.run.is_none() {
            self.importer_mut().failed = false;
        }
    }

    fn start_import_now(&mut self) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        let importer = &self.importer;
        if !importer.chosen() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "choose a drawing or layers first",
            ));
        }
        let source = match (importer.route, &importer.layers, &importer.drawing) {
            (_, Some(layers), _) => Source::Layers(layers.clone()),
            (_, None, Some(drawing)) => Source::Drawing(drawing.clone()),
            (_, None, None) => unreachable!("chosen holds one"),
        };
        if importer.key_wanted() {
            let service = run::service_name(importer.service());
            return Err(Refusal::new(
                ErrorCode::ImageKey,
                format!("save a {service} API key first"),
            ));
        }
        let plan: Vec<(ExpressionArtKind, Plan)> = ART
            .into_iter()
            .map(|kind| {
                let art = &importer.art[slot(kind)];
                let plan = match art.source {
                    ArtSource::None => Plan::Without,
                    ArtSource::File => art.picked.clone().map_or(Plan::Draw, Plan::Have),
                    ArtSource::Draw => art.drawn.clone().map_or(Plan::Draw, Plan::Have),
                };
                (kind, plan)
            })
            .collect();
        let tasks = importer.plan_tasks();
        let drawer = importer.drawer.clone();
        let options = importer.options;
        let service = importer.service();
        let from = importer.artwork;
        let title = importer.name().to_owned();
        let body = importer.body.clone();
        let inbox = self.inbox();
        let clock = self.clock.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let label = format!("Creating {title}");
        let stop = cancel.clone();
        let importer = self.importer_mut();
        *importer
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = tasks;
        let records = importer.tasks.clone();
        importer.error = None;
        importer.failed = false;
        importer.ticked = None;
        let job = self.spawn_job(
            crate::JobKind::LayerImport,
            label,
            None,
            move |host| {
                let run = Running {
                    host,
                    drawer: &*drawer,
                    service,
                    body: &body,
                    inbox: &inbox,
                    tasks: &records,
                    clock: &*clock,
                    cancel: &stop,
                };
                run.import(source, &title, plan, options)
            },
            move |workbench, outcome| workbench.imported(from, outcome),
        );
        self.importer_mut().run = Some(Run { job, cancel });
        Ok(job)
    }

    /// Stops a run before its next request; a split and pictures already
    /// paid for are kept, and a model already rigged is discarded.
    pub fn cancel_import(&mut self) -> bool {
        let Some(run) = &self.importer.run else {
            return false;
        };
        run.cancel.store(true, Ordering::Relaxed);
        self.changes.bump();
        true
    }

    fn imported(&mut self, from: u64, outcome: Outcome) {
        let importer = self.importer_mut();
        let cancelled = importer
            .run
            .take()
            .is_some_and(|run| run.cancel.load(Ordering::Relaxed));
        importer.ticked = None;
        let fresh = from == importer.artwork;
        if fresh && let Some(split) = outcome.split {
            importer.layers = Some(split);
        }
        if fresh {
            for (kind, drawn) in outcome.drawn {
                match drawn {
                    Ok(bytes) => importer.art[slot(kind)].drawn = Some(bytes.into()),
                    Err(refusal) if refusal.code == ErrorCode::ImageKey => {
                        importer.key_refused[service_slot(importer.service())] = true;
                    }
                    Err(_) => {}
                }
            }
        }
        let refused_key = importer.tasks().iter().any(|(_, state)| {
            matches!(state, TaskState::Failed(problem) if problem.code == ErrorCode::ImageKey)
        });
        if fresh && refused_key {
            importer.key_refused[service_slot(importer.service())] = true;
        }
        match outcome.rigged {
            Rigged::Session(session, _) if cancelled => {
                if let Err(refusal) = self.send_quiet(Command::SessionClose { session }) {
                    tracing::debug!(%refusal, "a stopped run's session would not close");
                }
            }
            Rigged::Session(session, warnings) => self.made(session, warnings),
            Rigged::Cancelled => {}
            Rigged::Failed => {
                let importer = self.importer_mut();
                importer.failed = fresh;
                if fresh && !importer.open {
                    let name = importer.name().to_owned();
                    let problem = importer
                        .tasks()
                        .into_iter()
                        .find_map(|(_, state)| match state {
                            TaskState::Failed(problem) => Some(problem.title),
                            _ => None,
                        });
                    let text = match problem {
                        Some(title) => format!("Creating {name} stopped: {title}"),
                        None => format!("Creating {name} stopped."),
                    };
                    self.notify(NoticeLevel::Error, None, text);
                }
            }
        }
    }

    fn made(&mut self, session: SessionId, warnings: Vec<String>) {
        let importer = &self.importer;
        let open = importer.open;
        let made = Made {
            session,
            name: importer.name().to_owned(),
            drawing: match importer.route {
                Route::Drawing => importer.drawing.as_ref().map(|d| d.bytes.clone()),
                Route::Layers => None,
            },
            layers: importer.layers.as_ref().map_or(0, Layers::images),
            pictures: ART
                .into_iter()
                .filter(|kind| importer.art[slot(*kind)].shown().is_some())
                .collect(),
            head_unread: warnings.iter().any(|w| about_head(w)),
            split: importer.route == Route::Drawing,
            drew: importer
                .art
                .iter()
                .any(|a| a.source == ArtSource::Draw && a.drawn.is_some()),
        };
        let importer = self.importer_mut();
        importer.reset();
        for warning in warnings {
            if !(open && about_head(&warning)) {
                self.notify(NoticeLevel::Warning, Some(session), warning);
            }
        }
        let drafting = self
            .active_replica()
            .and_then(crate::Replica::mesh)
            .is_some_and(crate::MeshMode::dirty);
        if drafting {
            self.notify(NoticeLevel::Info, Some(session), READY_IN_ITS_TAB);
        } else if let Err(refusal) = self.show(session) {
            self.notify(NoticeLevel::Error, Some(session), refusal.message);
        }
        if open {
            self.importer_mut().made = Some(made);
        } else {
            let text = format!("{} is ready. Save it to keep it.", made.name);
            self.notify(NoticeLevel::Info, Some(session), text);
        }
    }
}
