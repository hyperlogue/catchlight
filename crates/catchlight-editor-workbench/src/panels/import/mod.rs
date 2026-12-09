//! Importing a character into a new model: a drawing that Gemini splits
//! into layers, or the layers See-through split one into; the rigging steps
//! to run; and expression art and a head graph that are drawn or picked.
//! The split and drawn pictures cost money, so they are kept until other
//! artwork is chosen, even when an import fails or is cancelled. Also where
//! dropped files are routed.
//!
//! The React editor's `layer-import.ts`, `import-panel.tsx` and the drop
//! handling in `CatchlightEditor.tsx` are the record of what layer import
//! does there; drawings and head graphs are the native Editor's alone.

mod art;
mod drop;
mod layers;
mod view;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use catchlight_editor_protocol::{
    ApiKeySource, Command, ErrorCode, ExpressionArtKind, ImageService, Reply, Request,
    ResponseBody, RigOptions, SessionId, SessionSource,
};
pub use catchlight_editor_server::SplitStep;
use catchlight_editor_server::{Attachments, Editor, SplitBody};

use crate::inbox::{Inbox, Message};
use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::workbench::{Refusal, Workbench};

pub use art::{ArtDrawer, HostDrawer};
pub use drop::{DRAWING_EXTENSIONS, Dropped, opens_drawing, opens_layers, opens_model};
pub use layers::{Layers, file_key};
pub use view::{
    ArtAction, ArtRow, ImageModelView, ImportView, KeyView, LayersSection, PictureRow, StepRow,
};

/// A character drawing to split into layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawing {
    /// The file's stem: the new model's name.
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
    Splitting(SplitStep),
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

/// Import's working state. It belongs to no session: an import makes a new
/// one.
#[derive(Debug)]
pub struct Importer {
    open: bool,
    /// The layers to rig: See-through's, or the drawing's once split.
    layers: Option<Layers>,
    /// The drawing chosen to split, kept beside its split.
    drawing: Option<Drawing>,
    /// The body's layers of the drawing's split, once paid for, which a
    /// split that stopped after them starts from. Held by a split running.
    body: Arc<std::sync::Mutex<Option<SplitBody>>>,
    /// Which service draws the art.
    service: ImageService,
    options: RigOptions,
    art: [ArtChoice; 3],
    /// Art last turned off by hand; pictures found beside layers do not
    /// turn paid drawing back on.
    opted_out: [bool; 3],
    /// Each service's settings, by [`SERVICES`].
    image_models: [Option<ImageModelInfo>; 2],
    /// Files being read.
    reads: usize,
    run: Option<Run>,
    error: Option<String>,
    /// Counts changes of artwork, so a picture drawn from older artwork is
    /// dropped.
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
            layers: None,
            drawing: None,
            body: Arc::default(),
            service: ImageService::OpenAi,
            options: DEFAULT_OPTIONS,
            art: Default::default(),
            opted_out: [false; 3],
            image_models: [None, None],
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

/// Why an import cannot start without `service`'s key.
fn key_wanted(service: ImageService, split: bool) -> String {
    match (service, split) {
        (ImageService::Gemini, true) => "Save a Gemini API key to split the drawing.".to_owned(),
        (ImageService::OpenAi, _) => {
            "Save an OpenAI API key to draw, or turn drawing off.".to_owned()
        }
        (ImageService::Gemini, false) => {
            "Save a Gemini API key to draw, or turn drawing off.".to_owned()
        }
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
    pub const fn drawing(&self) -> Option<&Drawing> {
        self.drawing.as_ref()
    }

    #[must_use]
    pub const fn service(&self) -> ImageService {
        self.service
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

    /// A drawing is chosen and not split yet.
    const fn to_split(&self) -> bool {
        self.drawing.is_some() && self.layers.is_none()
    }

    /// The split's body layers are paid for; false while a split holds them.
    fn body_kept(&self) -> bool {
        matches!(self.body.try_lock().as_deref(), Ok(Some(_)))
    }

    const fn image_model(&self, service: ImageService) -> Option<&ImageModelInfo> {
        self.image_models[service_slot(service)].as_ref()
    }

    fn key_missing_for(&self, service: ImageService) -> bool {
        self.image_model(service)
            .is_some_and(|m| m.key == ApiKeySource::Missing)
    }

    /// Why the import cannot start for want of a key, naming the service.
    fn key_missing(&self) -> Option<String> {
        if self.to_split() && self.key_missing_for(ImageService::Gemini) {
            Some(key_wanted(ImageService::Gemini, true))
        } else if self.to_draw() > 0 && self.key_missing_for(self.service) {
            Some(key_wanted(self.service, false))
        } else {
            None
        }
    }

    /// Other artwork was taken: the pictures beside it become the art, and
    /// pictures picked for the old artwork are let go.
    fn took_artwork(&mut self, beside: &[(ExpressionArtKind, Arc<[u8]>)], had: bool) {
        self.forget_drawn();
        for kind in ART {
            let at = slot(kind);
            let picked = beside.iter().find(|(k, _)| *k == kind);
            let art = &mut self.art[at];
            if let Some((_, bytes)) = picked {
                art.source = ArtSource::File;
                art.picked = Some(bytes.clone());
            } else if had {
                if art.source == ArtSource::File {
                    art.source = if self.opted_out[at] {
                        ArtSource::None
                    } else {
                        ArtSource::Draw
                    };
                }
                art.picked = None;
            }
        }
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

    /// Closes the panel; an import or a drawing running carries on.
    pub fn close_import(&mut self) {
        self.importer_mut().open = false;
    }

    /// Reads the See-through export among `paths`, files or a folder, on a
    /// job. Its pictures beside the layers become the expression art. One
    /// image alone is instead the drawing to split, which Gemini draws for.
    pub fn choose_layers(&mut self, paths: Vec<PathBuf>) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        if let Some(drawing) = opens_drawing(&paths) {
            return Ok(self.choose_drawing(drawing.to_path_buf()));
        }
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
        let had = importer.layers.replace(found.layers).is_some() || importer.drawing.is_some();
        importer.drawing = None;
        importer.body = Arc::default();
        importer.took_artwork(&found.beside, had);
    }

    fn choose_drawing(&mut self, path: PathBuf) -> JobId {
        let importer = self.importer_mut();
        importer.reads += 1;
        importer.error = None;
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
        importer.body = Arc::default();
        importer.service = ImageService::Gemini;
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
        let service = importer.service;
        let art = &mut self.importer_mut().art[slot(kind)];
        art.drawing = true;
        art.error = None;
        Ok(self.spawn_job(
            crate::JobKind::LayerImport,
            "Drawing an expression picture",
            None,
            move |host| drawer.draw(host, kind, service, artwork),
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

    /// Chooses which service draws the art. A drawing is split by Gemini,
    /// so while one is chosen Gemini draws too.
    pub fn set_image_service(&mut self, service: ImageService) -> Result<(), Refusal> {
        if self.importer.drawing.is_some() && service != ImageService::Gemini {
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

    /// Names the chosen service's image model from now on; blank is its
    /// default.
    pub fn set_image_model(&mut self, model: &str) {
        self.change_image_model(ModelChange::Model(model.to_owned()));
    }

    /// Saves the person's API key for the chosen service in their user
    /// settings. The key goes to the host as bytes and appears in no notice,
    /// error or log.
    pub fn save_image_key(&mut self, key: String) {
        self.change_image_model(ModelChange::Key(key));
    }

    pub fn remove_image_key(&mut self) {
        self.change_image_model(ModelChange::RemoveKey);
    }

    fn change_image_model(&mut self, change: ModelChange) {
        let importer = self.importer_mut();
        importer.changes.push((importer.service, change));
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

    /// Splits the drawing if it is not split yet, draws what is still
    /// missing, then rigs the layers into a new session, all on one job;
    /// nothing is rigged if a step fails. The new session is shown unless a
    /// mesh draft with unapplied changes is open, and a head graph that
    /// went unused is told as a warning. A mesh draft with unapplied
    /// changes asks before it starts.
    pub fn start_import(&mut self) -> Result<(), Refusal> {
        self.import_step(Step::Start)
    }

    fn start_import_now(&mut self) -> Result<JobId, Refusal> {
        self.refuse_busy()?;
        let importer = &self.importer;
        let source = match (&importer.layers, &importer.drawing) {
            (Some(layers), _) => Source::Layers(layers.clone()),
            (None, Some(drawing)) => Source::Drawing(drawing.clone()),
            (None, None) => {
                return Err(Refusal::new(
                    ErrorCode::BadRequest,
                    "choose a drawing or layers first",
                ));
            }
        };
        if let Some(wanted) = importer.key_missing() {
            return Err(Refusal::new(ErrorCode::BadRequest, wanted));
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
        let service = importer.service;
        let from = importer.artwork;
        let phase = Arc::new(std::sync::Mutex::new(match source {
            Source::Layers(_) => Phase::Drawing,
            Source::Drawing(_) if importer.body_kept() => Phase::Splitting(SplitStep::Face),
            Source::Drawing(_) => Phase::Splitting(SplitStep::Body),
        }));
        let body = importer.body.clone();
        let inbox = self.inbox();
        let cancel = Arc::new(AtomicBool::new(false));
        let label = format!("Importing {}", source.title());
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
            move |host| {
                let run = Running {
                    host,
                    drawer: &*drawer,
                    service,
                    body: &body,
                    inbox: &inbox,
                    phase: &at,
                    cancel: &stop,
                };
                run.import(source, plan, options)
            },
            move |workbench, outcome| workbench.imported(from, outcome),
        );
        self.importer_mut().run = Some(Run { job, phase, cancel });
        Ok(job)
    }

    /// Stops a running import before its next step; a split and drawings
    /// already paid for are kept, and a model already rigged is discarded.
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
        if fresh && let Some(split) = outcome.split {
            importer.layers = Some(split);
        }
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
            Rigged::Session(session, _) if cancelled => {
                if let Err(refusal) = self.send_quiet(Command::SessionClose { session }) {
                    tracing::debug!(%refusal, "a cancelled import's session would not close");
                }
                self.notify(NoticeLevel::Info, None, "Import cancelled.");
            }
            Rigged::Session(session, warnings) => {
                self.importer_mut().open = false;
                for warning in warnings {
                    self.notify(NoticeLevel::Warning, Some(session), warning);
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

/// What an import rigs from.
#[derive(Debug, Clone)]
enum Source {
    Layers(Layers),
    /// Split first.
    Drawing(Drawing),
}

impl Source {
    fn title(&self) -> &str {
        match self {
            Self::Layers(layers) => &layers.title,
            Self::Drawing(drawing) => &drawing.title,
        }
    }
}

#[derive(Debug)]
enum Rigged {
    /// With the warnings the host gave.
    Session(SessionId, Vec<String>),
    Cancelled,
    NotRun(String),
}

#[derive(Debug)]
struct Outcome {
    /// The drawing's layers, when this import split it.
    split: Option<Layers>,
    /// What was drawn, or why not.
    drawn: Vec<(ExpressionArtKind, Result<Vec<u8>, String>)>,
    rigged: Rigged,
}

impl Outcome {
    const fn stopped(split: Option<Layers>, rigged: Rigged) -> Self {
        Self {
            split,
            drawn: Vec::new(),
            rigged,
        }
    }
}

/// The import's job: split, draw in parallel, then rig.
struct Running<'a> {
    host: &'a Editor,
    drawer: &'a dyn ArtDrawer,
    service: ImageService,
    body: &'a std::sync::Mutex<Option<SplitBody>>,
    inbox: &'a Inbox,
    phase: &'a std::sync::Mutex<Phase>,
    cancel: &'a AtomicBool,
}

impl Running<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn enter(&self, phase: Phase) {
        *self
            .phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = phase;
        self.inbox.push(Message::Progress);
    }

    fn import(
        &self,
        source: Source,
        plan: Vec<(ExpressionArtKind, Plan)>,
        options: RigOptions,
    ) -> Outcome {
        let (layers, split) = match source {
            Source::Layers(layers) => (layers, None),
            Source::Drawing(drawing) => {
                let mut step = |at| {
                    if self.cancelled() {
                        return false;
                    }
                    self.enter(Phase::Splitting(at));
                    true
                };
                let mut body = self
                    .body
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let split = self
                    .drawer
                    .split(self.host, &drawing.bytes, &mut body, &mut step);
                drop(body);
                match split {
                    Ok(Some(found)) => {
                        let layers = Layers {
                            title: drawing.title,
                            artwork: found
                                .into_iter()
                                .map(|(name, bytes)| (name, bytes.into()))
                                .collect(),
                        };
                        (layers.clone(), Some(layers))
                    }
                    Ok(None) => return Outcome::stopped(None, Rigged::Cancelled),
                    Err(error) => return Outcome::stopped(None, Rigged::NotRun(error)),
                }
            }
        };
        if self.cancelled() {
            return Outcome::stopped(split, Rigged::Cancelled);
        }
        self.enter(Phase::Drawing);
        let drawn = self.draw(&layers, &plan);
        let mut artwork = attachments(&layers.artwork);
        let mut missing = false;
        for (kind, plan) in plan {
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
                Some(bytes) => artwork.insert(art_attachment(kind), bytes),
                None => missing = true,
            }
        }
        let rigged = if self.cancelled() {
            Rigged::Cancelled
        } else if missing {
            Rigged::NotRun(MISSING_PICTURE.to_owned())
        } else {
            self.enter(Phase::Rigging);
            self.rig(&layers.title, artwork, options)
        };
        Outcome {
            split,
            drawn,
            rigged,
        }
    }

    fn draw(
        &self,
        layers: &Layers,
        plan: &[(ExpressionArtKind, Plan)],
    ) -> Vec<(ExpressionArtKind, Result<Vec<u8>, String>)> {
        std::thread::scope(|scope| {
            let drawing: Vec<_> = plan
                .iter()
                .filter(|(_, plan)| matches!(plan, Plan::Draw))
                .map(|(kind, _)| {
                    let kind = *kind;
                    let artwork = attachments(&layers.artwork);
                    let drawn = scope
                        .spawn(move || self.drawer.draw(self.host, kind, self.service, artwork));
                    (kind, drawn)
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
        })
    }

    fn rig(&self, title: &str, artwork: Attachments, options: RigOptions) -> Rigged {
        let request = Request {
            id: 0,
            command: Command::SessionNew {
                name: Some(file_key(&format!("{title}.clm"))),
                source: Some(SessionSource::SeeThrough {
                    options: Some(options),
                }),
            },
        };
        match self.host.handle_with(request, artwork).0 {
            Reply::Ok {
                body: ResponseBody::Session { session, warnings },
                ..
            } => Rigged::Session(session, warnings),
            Reply::Err { message, .. } => Rigged::NotRun(message),
            _ => Rigged::NotRun("the host did not answer with a session".to_owned()),
        }
    }
}
