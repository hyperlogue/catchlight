//! Importing See-through layers into a new model: the artwork, the rigging
//! steps to run, and expression art that is drawn or picked. Drawn pictures
//! cost money, so they are kept until other artwork is chosen, even when an
//! import fails or is cancelled. Also where dropped files are routed.
//!
//! The React editor's `layer-import.ts`, `import-panel.tsx` and the drop
//! handling in `CatchlightEditor.tsx` are the record of what it does.

mod art;
mod drop;
mod layers;
mod view;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use catchlight_editor_protocol::{
    ApiKeySource, Command, ErrorCode, ExpressionArtKind, Reply, Request, ResponseBody, RigOptions,
    SessionId, SessionSource,
};
use catchlight_editor_server::{Attachments, Editor};

use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

pub use art::{ArtDrawer, HostDrawer};
pub use drop::{Dropped, opens_layers, opens_model};
pub use layers::{Layers, file_key};
pub use view::{
    ArtAction, ArtRow, ImageModelView, ImportView, KeyView, LayersSection, PictureRow, StepRow,
};

/// The rigging steps, each on by default as on the web.
pub const DEFAULT_OPTIONS: RigOptions = RigOptions {
    blush: true,
    hair_shadow: true,
    clothing_shadows: true,
    tune_hair: true,
};

pub const ART: [ExpressionArtKind; 2] =
    [ExpressionArtKind::MouthSheet, ExpressionArtKind::ClosedEyes];

pub const MISSING_PICTURE: &str = "An expression picture is missing, so nothing was imported.";
pub const READY_IN_ITS_TAB: &str = "The import is ready in its own tab.";

/// Where an expression picture comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtSource {
    /// Left out.
    None,
    /// Drawn by the image model, at a cost.
    #[default]
    Draw,
    /// A file the person picks.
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

/// A picture that goes with the layers.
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

/// One expression picture's choice and what is held for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtChoice {
    pub source: ArtSource,
    pub drawn: Option<Arc<[u8]>>,
    pub picked: Option<Arc<[u8]>>,
    pub drawing: bool,
    pub error: Option<String>,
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

/// What an import that runs is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Drawing,
    Rigging,
}

#[derive(Debug)]
struct Run {
    job: JobId,
    phase: Arc<std::sync::Mutex<Phase>>,
    cancel: Arc<AtomicBool>,
}

/// What the guard held back, to carry on once it lets it through.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Open(Vec<PathBuf>),
    Start,
}

/// Layer import's working state. It belongs to no session: an import makes
/// a new one.
#[derive(Debug)]
pub struct Importer {
    open: bool,
    layers: Option<Layers>,
    options: RigOptions,
    art: [ArtChoice; 2],
    /// Art last turned off by hand; pictures found beside layers do not
    /// turn paid drawing back on.
    opted_out: [bool; 2],
    image_model: Option<ImageModelInfo>,
    /// Files being read.
    reads: usize,
    run: Option<Run>,
    error: Option<String>,
    /// Counts changes of artwork, so a picture drawn from older artwork is
    /// dropped.
    artwork: u64,
    /// Image model changes not yet sent, in order; one runs at a time.
    changes: Vec<ModelChange>,
    changing: bool,
    resume: Option<Step>,
    drawer: Arc<dyn ArtDrawer>,
}

impl Default for Importer {
    fn default() -> Self {
        Self {
            open: false,
            layers: None,
            options: DEFAULT_OPTIONS,
            art: Default::default(),
            opted_out: [false; 2],
            image_model: None,
            reads: 0,
            run: None,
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
        ExpressionArtKind::ClosedEyes | ExpressionArtKind::HeadGraph => 1,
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

impl Importer {
    /// An import runs, or a picture is being drawn or read.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.run.is_some() || self.reads > 0 || self.art.iter().any(|a| a.drawing)
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub const fn layers(&self) -> Option<&Layers> {
        self.layers.as_ref()
    }

    #[must_use]
    pub const fn art(&self, kind: ExpressionArtKind) -> &ArtChoice {
        &self.art[slot(kind)]
    }

    #[must_use]
    pub fn phase(&self) -> Option<Phase> {
        let run = self.run.as_ref()?;
        Some(
            *run.phase
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Pictures to draw before the import can rig.
    fn to_draw(&self) -> usize {
        self.art
            .iter()
            .filter(|a| a.source == ArtSource::Draw && a.drawn.is_none())
            .count()
    }

    fn key_missing(&self) -> bool {
        self.to_draw() > 0
            && self
                .image_model
                .as_ref()
                .is_some_and(|m| m.key == ApiKeySource::Missing)
    }

    fn forget_drawn(&mut self) {
        self.artwork += 1;
        for art in &mut self.art {
            art.drawn = None;
            art.drawing = false;
            art.error = None;
        }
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

    /// Opens the import panel. A mesh draft with unapplied changes in the
    /// active tab asks first; the UI then runs [`Self::import_resumed`]
    /// when [`Self::take_resumed`] hands back [`Guarded::Import`].
    pub fn open_import(&mut self) -> Result<(), Refusal> {
        self.import_step(Step::Open(Vec::new()))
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
            Step::Open(paths) => {
                let first = !self.importer.open;
                self.importer_mut().open = true;
                if first {
                    self.refresh_image_model();
                }
                if !paths.is_empty() && !self.importer.busy() {
                    self.choose_layers(paths)?;
                }
                Ok(())
            }
            Step::Start => self.start_import_now().map(drop),
        }
    }

    /// Closes the panel; an import or a drawing running carries on.
    pub fn close_import(&mut self) {
        self.importer_mut().open = false;
    }

    /// Reads the See-through export among `paths`, files or a folder, on a
    /// job. Its pictures beside the layers become the expression art.
    pub fn choose_layers(&mut self, paths: Vec<PathBuf>) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        let importer = self.importer_mut();
        importer.reads += 1;
        importer.error = None;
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
        let had = importer.layers.replace(found.layers).is_some();
        importer.forget_drawn();
        for kind in ART {
            let at = slot(kind);
            let picked = found.beside.iter().find(|(k, _)| *k == kind);
            let art = &mut importer.art[at];
            if let Some((_, bytes)) = picked {
                art.source = ArtSource::File;
                art.picked = Some(bytes.clone());
            } else if had {
                if art.source == ArtSource::File {
                    art.source = if importer.opted_out[at] {
                        ArtSource::None
                    } else {
                        ArtSource::Draw
                    };
                }
                art.picked = None;
            }
        }
    }

    /// Sets the drawing or the head cut-out that goes with the layers, or
    /// with `None` removes it, reading the file on a job.
    pub fn choose_picture(
        &mut self,
        picture: Picture,
        path: Option<PathBuf>,
    ) -> Result<Option<JobId>, Refusal> {
        self.refuse_busy()?;
        if self.importer.layers.is_none() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "choose the layers first",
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

    pub fn set_art_source(&mut self, kind: ExpressionArtKind, source: ArtSource) {
        let importer = self.importer_mut();
        importer.opted_out[slot(kind)] = source == ArtSource::None;
        let art = &mut importer.art[slot(kind)];
        art.source = source;
        art.error = None;
    }

    /// Picks the person's own picture for an expression, reading it on a
    /// job.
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
                        let art = &mut importer.art[slot(kind)];
                        art.picked = Some(bytes.into());
                        art.error = None;
                    }
                    Err(error) => importer.error = Some(error),
                }
            },
        )
    }

    /// Writes the picture shown for an expression to `path`, on a job, as
    /// the web's link to keep it: a drawing paid for outlives the panel.
    pub fn save_art(&mut self, kind: ExpressionArtKind, path: PathBuf) -> Result<JobId, Refusal> {
        let art = &self.importer.art[slot(kind)];
        let bytes = match art.source {
            ArtSource::Draw => art.drawn.clone(),
            ArtSource::File => art.picked.clone(),
            ArtSource::None => None,
        }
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

    /// Draws one expression picture now, on a job; every drawing costs
    /// money. A drawing from artwork chosen since is dropped.
    pub fn draw_art(&mut self, kind: ExpressionArtKind) -> Result<JobId, Refusal> {
        let importer = &self.importer;
        let layers = importer
            .layers
            .as_ref()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "choose the layers first"))?;
        if importer.art[slot(kind)].drawing {
            return Err(Refusal::new(ErrorCode::BadRequest, "already drawing it"));
        }
        let artwork = attachments(&layers.artwork);
        let drawer = importer.drawer.clone();
        let from = importer.artwork;
        let art = &mut self.importer_mut().art[slot(kind)];
        art.drawing = true;
        art.error = None;
        Ok(self.spawn_job(
            crate::JobKind::LayerImport,
            "Drawing an expression picture",
            None,
            move |host| drawer.draw(host, kind, artwork),
            move |workbench, drawn| workbench.art_drawn(kind, from, drawn),
        ))
    }

    fn art_drawn(&mut self, kind: ExpressionArtKind, from: u64, drawn: Result<Vec<u8>, String>) {
        let importer = self.importer_mut();
        if from != importer.artwork {
            return;
        }
        let art = &mut importer.art[slot(kind)];
        art.drawing = false;
        match drawn {
            Ok(bytes) => art.drawn = Some(bytes.into()),
            Err(error) => art.error = Some(error),
        }
    }

    /// Reads which image model draws, and whether a key is saved, on a job.
    pub fn refresh_image_model(&mut self) -> JobId {
        self.spawn_job(
            crate::JobKind::LayerImport,
            "Reading the image model",
            None,
            |host| {
                host.handle(Request {
                    id: 0,
                    command: Command::ImageModelGet { service: None },
                })
            },
            |workbench, reply| workbench.image_model_read(reply, ""),
        )
    }

    fn image_model_read(&mut self, reply: Reply, secret: &str) {
        let importer = self.importer_mut();
        match reply {
            Reply::Ok {
                body: ResponseBody::ImageModel { model, key },
                ..
            } => importer.image_model = Some(ImageModelInfo { model, key }),
            Reply::Err { message, .. } => importer.error = Some(redact(&message, secret)),
            other => tracing::error!(?other, "the image model answered with something else"),
        }
    }

    /// Names the image model that draws from now on; blank is the default.
    pub fn set_image_model(&mut self, model: &str) {
        self.change_image_model(ModelChange::Model(model.to_owned()));
    }

    /// Saves the person's `OpenAI` API key in their user settings. The key
    /// goes to the host as bytes and appears in no notice, error or log.
    pub fn save_image_key(&mut self, key: String) {
        self.change_image_model(ModelChange::Key(key));
    }

    pub fn remove_image_key(&mut self) {
        self.change_image_model(ModelChange::RemoveKey);
    }

    fn change_image_model(&mut self, change: ModelChange) {
        let importer = self.importer_mut();
        importer.changes.push(change);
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
        let change = importer.changes.remove(0);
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
                        attachments.insert("openai_key", key.as_bytes().to_vec());
                        (None, false, key)
                    }
                };
                let request = Request {
                    id: 0,
                    command: Command::ImageModelSet {
                        service: None,
                        model,
                        remove_key,
                    },
                };
                (host.handle_with(request, attachments).0, secret)
            },
            |workbench, (reply, secret)| {
                workbench.image_model_read(reply, &secret);
                workbench.next_model_change();
            },
        );
    }

    /// Draws what is still missing, then rigs the layers into a new session,
    /// on a job; nothing is rigged if a drawing fails. The new session is
    /// shown unless a mesh draft with unapplied changes is open. A mesh
    /// draft with unapplied changes asks before it starts.
    pub fn start_import(&mut self) -> Result<(), Refusal> {
        self.import_step(Step::Start)
    }

    fn start_import_now(&mut self) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        let importer = &self.importer;
        let layers = importer
            .layers
            .clone()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "choose the layers first"))?;
        if importer.key_missing() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "Save an OpenAI API key to draw, or turn drawing off.",
            ));
        }
        let plan: Vec<(ExpressionArtKind, Plan)> = ART
            .into_iter()
            .map(|kind| {
                let art = &importer.art[slot(kind)];
                let plan = match art.source {
                    ArtSource::None => Plan::Without,
                    ArtSource::File => art.picked.clone().map_or(Plan::Missing, Plan::Have),
                    ArtSource::Draw => art.drawn.clone().map_or(Plan::Draw, Plan::Have),
                };
                (kind, plan)
            })
            .collect();
        let drawer = importer.drawer.clone();
        let options = importer.options;
        let from = importer.artwork;
        let phase = Arc::new(std::sync::Mutex::new(Phase::Drawing));
        let cancel = Arc::new(AtomicBool::new(false));
        let label = format!("Importing {}", layers.title);
        let (at, stop) = (phase.clone(), cancel.clone());
        let importer = self.importer_mut();
        importer.error = None;
        for (kind, plan) in &plan {
            if matches!(plan, Plan::Draw) {
                let art = &mut importer.art[slot(*kind)];
                art.drawing = true;
                art.error = None;
            }
        }
        let job = self.spawn_job(
            crate::JobKind::LayerImport,
            label,
            None,
            move |host| run_import(host, &*drawer, &layers, plan, options, &at, &stop),
            move |workbench, outcome| workbench.imported(from, outcome),
        );
        self.importer_mut().run = Some(Run { job, phase, cancel });
        Ok(job)
    }

    /// Stops a running import before its next step; drawings already paid
    /// for are kept, and a model already rigged is discarded.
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
        let fresh = from == importer.artwork;
        for (kind, drawn) in outcome.drawn {
            let art = &mut importer.art[slot(kind)];
            if fresh {
                art.drawing = false;
            }
            match drawn {
                Ok(bytes) if fresh => art.drawn = Some(bytes.into()),
                Err(error) if fresh => art.error = Some(error),
                _ => {}
            }
        }
        if fresh {
            for art in &mut importer.art {
                art.drawing = false;
            }
        }
        match outcome.rigged {
            Rigged::Session(session) if cancelled => {
                if let Err(refusal) = self.send_quiet(Command::SessionClose { session }) {
                    tracing::debug!(%refusal, "a cancelled import's session would not close");
                }
                self.notify(NoticeLevel::Info, None, "Import cancelled.");
            }
            Rigged::Session(session) => {
                self.importer_mut().open = false;
                let drafting = self
                    .active_replica()
                    .and_then(crate::Replica::mesh)
                    .is_some_and(crate::MeshMode::dirty);
                if drafting {
                    self.notify(NoticeLevel::Info, Some(session), READY_IN_ITS_TAB);
                } else if let Err(refusal) = self.show(session) {
                    self.notify(NoticeLevel::Error, Some(session), refusal.message);
                }
            }
            Rigged::Cancelled => {
                self.notify(NoticeLevel::Info, None, "Import cancelled.");
            }
            Rigged::NotRun(error) => {
                self.importer_mut().error = Some(error.clone());
                self.notify(NoticeLevel::Error, None, format!("Import failed: {error}"));
            }
        }
    }
}

/// What each picture comes to before rigging.
#[derive(Debug, Clone)]
enum Plan {
    Without,
    Have(Arc<[u8]>),
    Draw,
    Missing,
}

#[derive(Debug)]
enum Rigged {
    Session(SessionId),
    Cancelled,
    NotRun(String),
}

#[derive(Debug)]
struct Outcome {
    /// What was drawn, or why not.
    drawn: Vec<(ExpressionArtKind, Result<Vec<u8>, String>)>,
    rigged: Rigged,
}

/// The import's job: draw in parallel, then rig.
fn run_import(
    host: &Editor,
    drawer: &dyn ArtDrawer,
    layers: &Layers,
    plan: Vec<(ExpressionArtKind, Plan)>,
    options: RigOptions,
    phase: &std::sync::Mutex<Phase>,
    cancel: &AtomicBool,
) -> Outcome {
    let drawn: Vec<(ExpressionArtKind, Result<Vec<u8>, String>)> = std::thread::scope(|scope| {
        let drawing: Vec<_> = plan
            .iter()
            .filter(|(_, plan)| matches!(plan, Plan::Draw))
            .map(|(kind, _)| {
                let kind = *kind;
                let artwork = attachments(&layers.artwork);
                (kind, scope.spawn(move || drawer.draw(host, kind, artwork)))
            })
            .collect();
        drawing
            .into_iter()
            .map(|(kind, handle)| {
                let drawn = handle
                    .join()
                    .unwrap_or_else(|_| Err("the drawing stopped unexpectedly".to_owned()));
                (kind, drawn)
            })
            .collect()
    });
    let mut artwork = attachments(&layers.artwork);
    let mut missing = false;
    for (kind, plan) in plan {
        let name = match kind {
            ExpressionArtKind::MouthSheet => "mouth_sheet",
            ExpressionArtKind::ClosedEyes | ExpressionArtKind::HeadGraph => "closed_eyes",
        };
        let bytes = match plan {
            Plan::Without => continue,
            Plan::Have(bytes) => Some(bytes.to_vec()),
            Plan::Draw => drawn
                .iter()
                .find(|(k, _)| *k == kind)
                .and_then(|(_, d)| d.as_ref().ok().cloned()),
            Plan::Missing => None,
        };
        match bytes {
            Some(bytes) => artwork.insert(name, bytes),
            None => missing = true,
        }
    }
    let rigged = if cancel.load(Ordering::Relaxed) {
        Rigged::Cancelled
    } else if missing {
        Rigged::NotRun(MISSING_PICTURE.to_owned())
    } else {
        *phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Phase::Rigging;
        let request = Request {
            id: 0,
            command: Command::SessionNew {
                name: Some(file_key(&format!("{}.clm", layers.title))),
                source: Some(SessionSource::SeeThrough {
                    options: Some(options),
                }),
            },
        };
        match host.handle_with(request, artwork).0 {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => Rigged::Session(session),
            Reply::Err { message, .. } => Rigged::NotRun(message),
            _ => Rigged::NotRun("the host did not answer with a session".to_owned()),
        }
    };
    Outcome { drawn, rigged }
}
