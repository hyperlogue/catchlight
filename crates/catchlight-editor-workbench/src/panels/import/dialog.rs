//! What the import dialog shows at each stage, and the chip that stands for
//! it while it is hidden.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{ApiKeySource, ExpressionArtKind, ImageService, SessionId};

use super::run::{picture_title, service_name, task_title};
use super::{
    ART, ArtSource, Importer, Made, Picture, Problem, RigStep, Route, SERVICES, Stage, Task,
    TaskState, slot,
};
use crate::workbench::Workbench;

/// The file dialog's title for a picture.
const CHOOSE_IMAGE: &str = "Choose image";
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp"];

/// Rough prices of Gemini's requests in US dollars, measured in December
/// 2026: both split requests together, and one picture.
const SPLIT_PRICE: f64 = 0.96;
const PICTURE_PRICE: f64 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMark {
    Done,
    Current,
    Ahead,
}

/// One of the three steps in the dialog's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderStep {
    pub number: u8,
    pub label: &'static str,
    pub mark: StepMark,
}

/// What a button that picks files asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// One file of these extensions.
    File(&'static [&'static str]),
    Folder,
}

/// A button that opens a file dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickButton {
    pub label: &'static str,
    /// The file dialog's title.
    pub dialog: &'static str,
    pub want: Want,
    pub enabled: bool,
}

/// A link to the other route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLink {
    pub label: &'static str,
    pub route: Route,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    pub title: &'static str,
    pub text: &'static str,
}

/// Choosing the drawing or the layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceView {
    pub drop_title: &'static str,
    pub drop_hint: &'static str,
    pub pick: Vec<PickButton>,
    pub tips_title: Option<&'static str>,
    pub tips: Vec<Tip>,
    pub switch: RouteLink,
    pub cancel: &'static str,
    /// A file is being read.
    pub reading: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanMark {
    /// Always done; a check that is not a tick box.
    Fixed,
    /// A tick box for a picture.
    Tick { kind: ExpressionArtKind, on: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRow {
    pub label: &'static str,
    pub detail: String,
    pub mark: PlanMark,
    /// "2 requests", "free", "off".
    pub cost: Option<String>,
    pub thumbnail: Option<Arc<[u8]>>,
    pub enabled: bool,
}

/// What a run will cost and take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostView {
    pub summary: String,
    pub note: &'static str,
}

/// Asks for a key, as the one thing between the person and the button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectCard {
    pub title: String,
    pub text: &'static str,
    /// Shown in the empty field; never a key.
    pub placeholder: &'static str,
    pub save: &'static str,
    /// Where a key comes from, as a label and an address.
    pub link: (&'static str, &'static str),
    pub place: &'static str,
    /// Why the saved key needs replacing.
    pub refused: Option<String>,
}

/// The drawing service's key, never the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    /// Not read yet.
    Unknown,
    /// Not needed: nothing is split or drawn.
    Unneeded,
    Saved {
        text: String,
        remove: &'static str,
    },
    Environment {
        text: String,
    },
    Connect(ConnectCard),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceChoice {
    pub label: &'static str,
    pub services: [(ImageService, &'static str); 2],
    pub chosen: ImageService,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigSwitch {
    pub step: RigStep,
    pub label: &'static str,
    pub note: Option<&'static str>,
    pub on: bool,
    pub enabled: bool,
}

/// One picture under More options: the person's own in place of drawing
/// it, and a drawn one to keep or draw again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPicture {
    pub kind: ExpressionArtKind,
    pub label: &'static str,
    /// What is used now when it is not drawn: "Your picture", or the file
    /// found beside the layers.
    pub chosen: Option<String>,
    pub choose: PickButton,
    /// Lets go of the person's own picture.
    pub forget: Option<&'static str>,
    /// Saves the drawn picture, with the file name offered.
    pub save: Option<(&'static str, &'static str)>,
    pub draw_again: Option<&'static str>,
    pub enabled: bool,
}

/// A picture that goes with See-through's layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerPicture {
    pub picture: Picture,
    pub label: &'static str,
    pub detail: &'static str,
    /// Held: the action removes it. Else it picks a PNG.
    pub attached: bool,
    pub action: &'static str,
    pub choose: PickButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoreOptions {
    pub title: &'static str,
    pub rig_title: &'static str,
    pub rig: Vec<RigSwitch>,
    pub own_title: &'static str,
    pub own: Vec<OwnPicture>,
    pub model_label: String,
    pub model: Option<String>,
    pub pictures_title: Option<&'static str>,
    /// On the layers route.
    pub pictures: Vec<LayerPicture>,
}

/// The plan, its cost and the key, before anything is spent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewView {
    pub picture: Option<Arc<[u8]>>,
    pub name_label: &'static str,
    pub name: String,
    /// "akari · 17 layers", on the layers route.
    pub source_note: Option<String>,
    pub change: Vec<PickButton>,
    pub plan_title: &'static str,
    pub plan: Vec<PlanRow>,
    pub cost: CostView,
    pub key: KeyState,
    /// On the layers route only: a drawing is Gemini's.
    pub service: Option<ServiceChoice>,
    pub more: MoreOptions,
    pub switch: Option<RouteLink>,
    pub cancel: &'static str,
    pub create: &'static str,
    pub create_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Waiting,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    pub label: String,
    pub state: RowState,
    /// What runs, while it runs.
    pub detail: Option<String>,
    /// Elapsed while running, or what it took: "2:14".
    pub time: Option<String>,
    /// "3 pictures", for waiting pictures shown as one row.
    pub count: Option<String>,
    pub thumbnails: Vec<Arc<[u8]>>,
    pub problem: Option<Problem>,
}

/// Named steps with times while a run goes, or what stopped it.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateView {
    pub picture: Option<Arc<[u8]>>,
    pub heading: String,
    pub status: String,
    /// How far along, from 0 to 1, while running.
    pub progress: Option<f32>,
    pub rows: Vec<TaskRow>,
    pub note: Option<&'static str>,
    /// What is kept after a failure, after its title.
    pub kept: Option<(&'static str, String)>,
    pub stop: Option<(&'static str, &'static str)>,
    pub hide: Option<&'static str>,
    pub back: Option<&'static str>,
    pub retry: Option<&'static str>,
    pub without: Option<String>,
}

/// What was made, and the prompt to save it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyView {
    pub session: SessionId,
    pub picture: Option<Arc<[u8]>>,
    pub heading: &'static str,
    pub made: Vec<String>,
    pub warning: Option<&'static str>,
    pub save_title: &'static str,
    pub save_note: String,
    pub next: &'static str,
    pub show: &'static str,
    pub save: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DialogBody {
    Source(SourceView),
    Review(Box<ReviewView>),
    Create(CreateView),
    Ready(ReadyView),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportDialog {
    pub title: String,
    pub stage: Stage,
    pub steps: [HeaderStep; 3],
    pub body: DialogBody,
    pub error: Option<String>,
    /// Closing hides a run, or ends the dialog.
    pub close: &'static str,
}

/// The hidden dialog, in the window's top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportChip {
    pub text: String,
    pub failed: bool,
}

/// `m:ss`.
fn clock_time(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn minutes(seconds: u64) -> u64 {
    seconds.div_ceil(60).max(1)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

const fn number_word(n: usize) -> &'static str {
    match n {
        1 => "one",
        2 => "two",
        3 => "three",
        _ => "some",
    }
}

fn sentence_start(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// "a, b and c".
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

const fn picture_detail(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "Nine mouths, so the character can talk and smile.",
        ExpressionArtKind::ClosedEyes => "So the character can blink.",
        ExpressionArtKind::HeadGraph => {
            "The head drawn from nine angles, so turning and nodding match your art."
        }
    }
}

const fn save_name(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "mouth-shapes.png",
        ExpressionArtKind::ClosedEyes => "closed-eyes.png",
        ExpressionArtKind::HeadGraph => "head-turns.png",
    }
}

/// What leaving a picture out costs the character.
const fn without(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "it will not talk until you add them",
        ExpressionArtKind::ClosedEyes => "it will not blink until you add them",
        ExpressionArtKind::HeadGraph => "the head will use standard motion",
    }
}

fn running_detail(task: Task, service: ImageService) -> String {
    let name = service_name(service);
    match task {
        Task::Body => {
            format!("{name} is drawing the hair, clothes, arms and legs as separate parts.")
        }
        Task::Face => {
            format!("{name} is drawing the eyes, brows, nose and mouth as separate parts.")
        }
        Task::Picture(_) => format!("{name} is drawing it."),
        Task::Rig => "Fitting the mesh and the motion on this computer.".to_owned(),
    }
}

const fn rig_text(step: RigStep) -> (&'static str, Option<&'static str>) {
    match step {
        RigStep::Blush => ("Separate blush", None),
        RigStep::HairShadow => ("Hair shadow on the face", None),
        RigStep::ClothingShadows => ("Clothing shadows", None),
        RigStep::TuneHair => ("Tune hair motion", Some("(slower)")),
    }
}

struct KeyText {
    connect: &'static str,
    placeholder: &'static str,
    link: (&'static str, &'static str),
    place: &'static str,
    bills: &'static str,
}

const fn key_text(service: ImageService) -> KeyText {
    match service {
        ImageService::Gemini => KeyText {
            connect: "Catchlight uses Google's Gemini image model to split and draw your \
                      character. Paste an API key from Google AI Studio.",
            placeholder: "AIza…",
            link: (
                "Get a key at aistudio.google.com/apikey ↗",
                "https://aistudio.google.com/apikey",
            ),
            place: "Kept in your user settings on this computer, sent only to Google.",
            bills: "Google bills your Gemini key. Nothing is charged until you press Create \
                    character.",
        },
        ImageService::OpenAi => KeyText {
            connect: "Catchlight uses OpenAI's image model to draw your character's pictures. \
                      Paste an API key from the OpenAI platform.",
            placeholder: "sk-…",
            link: (
                "Get a key at platform.openai.com/api-keys ↗",
                "https://platform.openai.com/api-keys",
            ),
            place: "Kept in your user settings on this computer, sent only to OpenAI.",
            bills: "OpenAI bills your key. Nothing is charged until you press Create character.",
        },
    }
}

/// Seconds a task has left, from how long it usually takes.
fn left(task: Task, state: &TaskState, now: Instant) -> u64 {
    let expected = task.expected();
    match state {
        TaskState::Waiting => expected.as_secs(),
        TaskState::Running { since } => expected
            .saturating_sub(now.saturating_duration_since(*since))
            .as_secs(),
        TaskState::Done { .. } | TaskState::Failed(_) => 0,
    }
}

/// Seconds left and seconds in all, pictures counted once as they run
/// together.
fn time_left(tasks: &[(Task, TaskState)], now: Instant) -> (u64, u64) {
    let mut remaining = 0;
    let mut total = 0;
    let mut pictures_left = None;
    let mut pictures = false;
    for (task, state) in tasks {
        if let Task::Picture(_) = task {
            pictures = true;
            let left = left(*task, state, now);
            pictures_left = Some(pictures_left.map_or(left, |l: u64| l.max(left)));
        } else {
            remaining += left(*task, state, now);
            total += task.expected().as_secs();
        }
    }
    if pictures {
        let task = Task::Picture(ExpressionArtKind::MouthSheet);
        remaining += pictures_left.unwrap_or(0);
        total += task.expected().as_secs();
    }
    (remaining, total)
}

impl Importer {
    fn header(&self, stage: Stage) -> [HeaderStep; 3] {
        let first = match self.route {
            Route::Drawing => "Drawing",
            Route::Layers => "Layers",
        };
        let at = match stage {
            Stage::Source(_) => 0,
            Stage::Review(_) => 1,
            Stage::Create(_) => 2,
            Stage::Ready => 3,
        };
        let mark = |n: usize| match n.cmp(&at) {
            std::cmp::Ordering::Less => StepMark::Done,
            std::cmp::Ordering::Equal => StepMark::Current,
            std::cmp::Ordering::Greater => StepMark::Ahead,
        };
        [
            HeaderStep {
                number: 1,
                label: first,
                mark: mark(0),
            },
            HeaderStep {
                number: 2,
                label: "Review",
                mark: mark(1),
            },
            HeaderStep {
                number: 3,
                label: "Create",
                mark: mark(2),
            },
        ]
    }

    const fn pick_drawing(&self, label: &'static str) -> PickButton {
        PickButton {
            label,
            dialog: "Choose a drawing",
            want: Want::File(&super::DRAWING_EXTENSIONS),
            enabled: !self.busy(),
        }
    }

    const fn pick_layers(&self, psd: &'static str, folder: &'static str) -> [PickButton; 2] {
        [
            PickButton {
                label: psd,
                dialog: "Choose a See-through PSD",
                want: Want::File(&["psd"]),
                enabled: !self.busy(),
            },
            PickButton {
                label: folder,
                dialog: "Choose a folder of layers",
                want: Want::Folder,
                enabled: !self.busy(),
            },
        ]
    }

    fn source_view(&self, route: Route) -> SourceView {
        let reading = (self.reads > 0).then_some("Reading…");
        match route {
            Route::Drawing => SourceView {
                drop_title: "Drop your character drawing here",
                drop_hint: "PNG, JPG or WebP",
                pick: vec![self.pick_drawing("Choose a file…")],
                tips_title: Some("Works best when"),
                tips: vec![
                    Tip {
                        title: "One character",
                        text: "standing, facing you",
                    },
                    Tip {
                        title: "Whole body",
                        text: "inside the picture, nothing cropped",
                    },
                    Tip {
                        title: "Plain background",
                        text: "white or a single colour",
                    },
                ],
                switch: RouteLink {
                    label: "I already have layers (See-through PSD or folder)…",
                    route: Route::Layers,
                },
                cancel: "Cancel",
                reading,
            },
            Route::Layers => SourceView {
                drop_title: "Drop your See-through layers here",
                drop_hint: "A colour PSD, or a folder of PNGs with info.json",
                pick: self.pick_layers("Choose PSD…", "Choose folder…").into(),
                tips_title: None,
                tips: Vec::new(),
                switch: RouteLink {
                    label: "I only have a drawing…",
                    route: Route::Drawing,
                },
                cancel: "Cancel",
                reading,
            },
        }
    }

    fn plan(&self) -> Vec<PlanRow> {
        let busy = self.busy();
        let mut rows = vec![match self.route {
            Route::Drawing => PlanRow {
                label: "Split the drawing into layers",
                detail: "Hair, face, eyes, clothes, arms and legs become parts that can move."
                    .to_owned(),
                mark: PlanMark::Fixed,
                cost: Some(if !self.to_split() {
                    "done".to_owned()
                } else if self.body_kept() {
                    "1 request".to_owned()
                } else {
                    "2 requests".to_owned()
                }),
                thumbnail: None,
                enabled: !busy,
            },
            Route::Layers => PlanRow {
                label: "Use your layers",
                detail: "Already split by See-through.".to_owned(),
                mark: PlanMark::Fixed,
                cost: Some("free".to_owned()),
                thumbnail: None,
                enabled: !busy,
            },
        }];
        for kind in ART {
            let art = &self.art[slot(kind)];
            let (detail, cost) = match (art.source, &art.found, &art.drawn) {
                (ArtSource::None, _, _) => (picture_detail(kind).to_owned(), Some("off")),
                (ArtSource::File, Some(file), _) => {
                    (format!("Found beside the layers: {file}"), None)
                }
                (ArtSource::File, None, _) => ("Your own picture.".to_owned(), None),
                (ArtSource::Draw, _, Some(_)) => {
                    ("Drawn already, and kept.".to_owned(), Some("free"))
                }
                (ArtSource::Draw, _, None) => (picture_detail(kind).to_owned(), Some("1 request")),
            };
            rows.push(PlanRow {
                label: picture_title(kind),
                detail,
                mark: PlanMark::Tick {
                    kind,
                    on: art.source != ArtSource::None,
                },
                cost: cost.map(str::to_owned),
                thumbnail: art.shown().cloned(),
                enabled: !busy,
            });
        }
        rows.push(PlanRow {
            label: "Build the rig",
            detail: "On this computer.".to_owned(),
            mark: PlanMark::Fixed,
            cost: Some("free".to_owned()),
            thumbnail: None,
            enabled: !busy,
        });
        rows
    }

    fn cost(&self) -> CostView {
        let service = self.service();
        let split = self.to_split();
        let face_only = split && self.body_kept();
        let pictures = self.to_draw();
        let split_requests = match (split, face_only) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => 2,
        };
        let requests = split_requests + pictures;
        let mut seconds = Task::Rig.expected().as_secs();
        if split {
            seconds += Task::Face.expected().as_secs();
            if !face_only {
                seconds += Task::Body.expected().as_secs();
            }
        }
        if pictures > 0 {
            seconds += Task::Picture(ExpressionArtKind::MouthSheet)
                .expected()
                .as_secs();
        }
        if requests == 0 {
            return CostView {
                summary: "No paid requests · about a minute".to_owned(),
                note: "Everything runs on this computer.",
            };
        }
        let minutes = minutes(seconds);
        let mut summary = format!(
            "{} to {} · about {}",
            plural(requests, "request", "requests"),
            service_name(service),
            plural(
                usize::try_from(minutes).unwrap_or(usize::MAX),
                "minute",
                "minutes"
            ),
        );
        if service == ImageService::Gemini {
            #[expect(clippy::cast_precision_loss, reason = "a count of requests is small")]
            let price = SPLIT_PRICE * split_requests as f64 / 2.0 + PICTURE_PRICE * pictures as f64;
            summary.push_str(&format!(" · roughly US${price:.2}"));
        }
        CostView {
            summary,
            note: key_text(service).bills,
        }
    }

    fn key_state(&self) -> KeyState {
        let service = self.service();
        let name = service_name(service);
        if !self.to_split() && self.to_draw() == 0 {
            return KeyState::Unneeded;
        }
        let Some(model) = self.image_model(service) else {
            return KeyState::Unknown;
        };
        let refused = self.key_refused[super::service_slot(service)];
        match model.key {
            ApiKeySource::Environment => KeyState::Environment {
                text: format!("Using the key in {}", service.key_variable()),
            },
            ApiKeySource::Saved if !refused => KeyState::Saved {
                text: format!("{name} key saved"),
                remove: "Remove",
            },
            ApiKeySource::Saved | ApiKeySource::Missing => {
                let text = key_text(service);
                KeyState::Connect(ConnectCard {
                    title: format!("Connect {name} to continue"),
                    text: text.connect,
                    placeholder: text.placeholder,
                    save: "Save key",
                    link: text.link,
                    place: text.place,
                    refused: refused.then(|| {
                        format!("{name} did not accept the saved key. Paste another one.")
                    }),
                })
            }
        }
    }

    fn more(&self) -> MoreOptions {
        let busy = self.busy();
        let service = self.service();
        MoreOptions {
            title: "More options",
            rig_title: "Rig details",
            rig: RigStep::ALL
                .into_iter()
                .map(|step| {
                    let (label, note) = rig_text(step);
                    let mut options = self.options;
                    RigSwitch {
                        step,
                        label,
                        note,
                        on: *step.on(&mut options),
                        enabled: !busy,
                    }
                })
                .collect(),
            own_title: "Use a picture of your own instead of drawing one",
            own: ART
                .into_iter()
                .map(|kind| {
                    let art = &self.art[slot(kind)];
                    let own = art.picked.is_some();
                    OwnPicture {
                        kind,
                        label: picture_title(kind),
                        chosen: art.picked.as_ref().map(|_| {
                            art.found
                                .clone()
                                .unwrap_or_else(|| "Your picture".to_owned())
                        }),
                        choose: PickButton {
                            label: if own {
                                "Choose another…"
                            } else {
                                "Choose image…"
                            },
                            dialog: CHOOSE_IMAGE,
                            want: Want::File(IMAGES),
                            enabled: !busy,
                        },
                        forget: own.then_some("Draw instead"),
                        save: art.drawn.as_ref().map(|_| ("Save image", save_name(kind))),
                        draw_again: art.drawn.as_ref().map(|_| "Draw again"),
                        enabled: !busy,
                    }
                })
                .collect(),
            model_label: format!("{} image model", service_name(service)),
            model: self.image_model(service).map(|m| m.model.clone()),
            pictures_title: (self.route == Route::Layers).then_some("With the layers"),
            pictures: if self.route == Route::Layers {
                [Picture::Drawing, Picture::Head]
                    .into_iter()
                    .map(|picture| self.layer_picture(picture))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    fn layer_picture(&self, picture: Picture) -> LayerPicture {
        let attached = self
            .layers
            .as_ref()
            .is_some_and(|l| l.has(picture.attachment()));
        let (label, detail) = match picture {
            Picture::Drawing => (
                "Original drawing",
                "Restores details the layers lost. Same size as the layers.",
            ),
            Picture::Head => (
                "Head cut-out",
                "See-through's head.png, which helps restore the ears.",
            ),
        };
        LayerPicture {
            picture,
            label,
            detail,
            attached,
            action: if attached { "Remove" } else { "Choose…" },
            choose: PickButton {
                label: "Choose…",
                dialog: CHOOSE_IMAGE,
                want: Want::File(&["png"]),
                enabled: !self.busy(),
            },
        }
    }

    fn review(&self, route: Route) -> ReviewView {
        let key = self.key_state();
        let blocked = matches!(key, KeyState::Connect(_) | KeyState::Unknown);
        ReviewView {
            picture: match route {
                Route::Drawing => self.drawing.as_ref().map(|d| d.bytes.clone()),
                Route::Layers => self
                    .layers
                    .as_ref()
                    .and_then(|l| l.artwork.iter().find(|(name, _)| name == "drawing"))
                    .map(|(_, bytes)| bytes.clone()),
            },
            name_label: "Name",
            name: self.name().to_owned(),
            source_note: match route {
                Route::Drawing => None,
                Route::Layers => self.layers.as_ref().map(|layers| {
                    format!(
                        "{} · {}",
                        layers.title,
                        plural(layers.images(), "layer", "layers")
                    )
                }),
            },
            change: match route {
                Route::Drawing => vec![self.pick_drawing("Choose another drawing…")],
                Route::Layers => self
                    .pick_layers("Choose another PSD…", "Choose another folder…")
                    .into(),
            },
            plan_title: "What Catchlight will do",
            plan: self.plan(),
            cost: self.cost(),
            key,
            service: (route == Route::Layers).then(|| ServiceChoice {
                label: "Draw with",
                services: SERVICES.map(|service| (service, service_name(service))),
                chosen: self.service(),
                enabled: !self.busy(),
            }),
            more: self.more(),
            switch: (route == Route::Layers).then_some(RouteLink {
                label: "I only have a drawing…",
                route: Route::Drawing,
            }),
            cancel: "Cancel",
            create: "Create character",
            create_enabled: !self.busy() && !blocked && !self.changing,
        }
    }

    /// The rows of the Create stage: waiting pictures as one row, the rest
    /// one each.
    fn rows(&self, tasks: &[(Task, TaskState)], now: Instant) -> Vec<TaskRow> {
        let service = self.service();
        let waiting_pictures: Vec<ExpressionArtKind> = tasks
            .iter()
            .filter_map(|(task, state)| match (task, state) {
                (Task::Picture(kind), TaskState::Waiting) => Some(*kind),
                _ => None,
            })
            .collect();
        let pictures = tasks
            .iter()
            .filter(|(task, _)| matches!(task, Task::Picture(_)))
            .count();
        let grouped = !waiting_pictures.is_empty() && waiting_pictures.len() == pictures;
        let mut rows = Vec::new();
        let mut grouped_done = false;
        for (task, state) in tasks {
            if let Task::Picture(_) = task
                && grouped
            {
                if !grouped_done {
                    grouped_done = true;
                    let names: Vec<String> = waiting_pictures
                        .iter()
                        .map(|kind| picture_title(*kind).to_lowercase())
                        .collect();
                    rows.push(TaskRow {
                        label: sentence_start(&names.join(", ")),
                        state: RowState::Waiting,
                        detail: None,
                        time: None,
                        count: Some(plural(pictures, "picture", "pictures")),
                        thumbnails: Vec::new(),
                        problem: None,
                    });
                }
                continue;
            }
            let thumbnails = match (task, state) {
                (Task::Picture(kind), TaskState::Done { .. }) => {
                    self.art[slot(*kind)].drawn.iter().cloned().collect()
                }
                _ => Vec::new(),
            };
            rows.push(TaskRow {
                label: task_title(*task).to_owned(),
                state: match state {
                    TaskState::Waiting => RowState::Waiting,
                    TaskState::Running { .. } => RowState::Running,
                    TaskState::Done { .. } => RowState::Done,
                    TaskState::Failed(_) => RowState::Failed,
                },
                detail: matches!(state, TaskState::Running { .. })
                    .then(|| running_detail(*task, service)),
                time: match state {
                    TaskState::Running { since } => {
                        Some(clock_time(now.saturating_duration_since(*since)))
                    }
                    TaskState::Done { took } if !took.is_zero() => Some(clock_time(*took)),
                    _ => None,
                },
                count: None,
                thumbnails,
                problem: match state {
                    TaskState::Failed(problem) => Some(problem.clone()),
                    _ => None,
                },
            });
        }
        rows
    }

    /// What is kept after a failure, and what trying again does.
    fn kept(&self, tasks: &[(Task, TaskState)]) -> Option<String> {
        let failed: Vec<Task> = tasks
            .iter()
            .filter(|(_, state)| matches!(state, TaskState::Failed(_)))
            .map(|(task, _)| *task)
            .collect();
        let drawn = ART
            .into_iter()
            .filter(|kind| {
                let art = &self.art[slot(*kind)];
                art.source == ArtSource::Draw && art.drawn.is_some()
            })
            .count();
        let pictures = |what: &str| match drawn {
            0 => format!("{what} are kept"),
            1 => format!("{what} and the finished picture are kept"),
            n => format!(
                "{what} and the {} finished pictures are kept",
                number_word(n)
            ),
        };
        let first = failed.first()?;
        Some(match first {
            Task::Body => return None,
            Task::Face => {
                "The body layers are kept, so trying again starts at the face layers.".to_owned()
            }
            Task::Picture(_) => {
                let kinds: Vec<ExpressionArtKind> = failed
                    .iter()
                    .filter_map(|task| match task {
                        Task::Picture(kind) => Some(*kind),
                        _ => None,
                    })
                    .collect();
                let names: Vec<String> = kinds
                    .iter()
                    .map(|kind| picture_title(*kind).to_lowercase())
                    .collect();
                let cost = match kinds.as_slice() {
                    [one] => without(*one),
                    _ => "it will do without them until you add them",
                };
                format!(
                    "{}. Try the {} again, or create the character without them: {cost}.",
                    pictures("The layers"),
                    listed(&names)
                )
            }
            Task::Rig => format!(
                "{}, so trying again only builds the rig.",
                pictures("The layers")
            ),
        })
    }

    fn create(&self, now: Instant) -> CreateView {
        let tasks = self.tasks();
        let name = self.name();
        let picture = match self.route {
            Route::Drawing => self.drawing.as_ref().map(|d| d.bytes.clone()),
            Route::Layers => None,
        };
        if let Some(run) = &self.run {
            let stopping = run.cancel.load(Ordering::Relaxed);
            let (left, total) = time_left(&tasks, now);
            #[expect(clippy::cast_precision_loss, reason = "seconds of a run are few")]
            let progress = if total == 0 {
                0.0
            } else {
                1.0 - left as f32 / total as f32
            };
            return CreateView {
                picture,
                heading: format!("Creating {name}"),
                status: if stopping {
                    "Stopping after this step…".to_owned()
                } else if left < 60 {
                    "Less than a minute left".to_owned()
                } else {
                    format!(
                        "About {} left",
                        plural(
                            usize::try_from(minutes(left)).unwrap_or(usize::MAX),
                            "minute",
                            "minutes"
                        )
                    )
                },
                progress: Some(progress),
                rows: self.rows(&tasks, now),
                note: Some(
                    "You can close this window. Catchlight keeps working and opens the \
                     character when it is ready.",
                ),
                kept: None,
                stop: (!stopping).then_some(("Stop", "Finished steps are kept")),
                hide: Some("Hide"),
                back: None,
                retry: None,
                without: None,
            };
        }
        let failed_pictures: Vec<ExpressionArtKind> = tasks
            .iter()
            .filter_map(|(task, state)| match (task, state) {
                (Task::Picture(kind), TaskState::Failed(_)) => Some(*kind),
                _ => None,
            })
            .collect();
        let failed = tasks
            .iter()
            .filter(|(_, state)| matches!(state, TaskState::Failed(_)))
            .count();
        let only_pictures = failed > 0 && failed == failed_pictures.len();
        let status = match (only_pictures, failed) {
            (true, 1) => "One picture did not finish.".to_owned(),
            (true, n) => format!(
                "{} pictures did not finish.",
                sentence_start(number_word(n))
            ),
            (false, _) => "One step did not finish.".to_owned(),
        };
        CreateView {
            picture,
            heading: format!("Creating {name} stopped"),
            status,
            progress: None,
            rows: self.rows(&tasks, now),
            note: None,
            kept: self.kept(&tasks).map(|kept| ("Nothing is lost.", kept)),
            stop: None,
            hide: None,
            back: Some("Back"),
            retry: Some("Try again"),
            without: only_pictures.then(|| {
                let names: Vec<String> = failed_pictures
                    .iter()
                    .map(|kind| picture_title(*kind).to_lowercase())
                    .collect();
                format!("Create without {}", listed(&names))
            }),
        }
    }

    fn ready(made: &Made) -> ReadyView {
        let mut list = vec![plural(made.layers, "layer", "layers")];
        for kind in &made.pictures {
            match kind {
                ExpressionArtKind::MouthSheet => list.push("Talks: nine mouth shapes".to_owned()),
                ExpressionArtKind::ClosedEyes => list.push("Blinks".to_owned()),
                ExpressionArtKind::HeadGraph if !made.head_unread => {
                    list.push("Head turns fitted to your art".to_owned());
                }
                ExpressionArtKind::HeadGraph => {}
            }
        }
        let paid = match (made.split, made.drew) {
            (true, true) => " The split and the pictures were paid for.",
            (true, false) => " The split was paid for.",
            (false, true) => " The pictures were paid for.",
            (false, false) => "",
        };
        ReadyView {
            session: made.session,
            picture: made.drawing.clone(),
            heading: "What was made",
            made: list,
            warning: made
                .head_unread
                .then_some("The head turns could not be read, so the head uses standard motion."),
            save_title: "Save it to keep it.",
            save_note: format!("The character is open in a new tab but not saved yet.{paid}"),
            next: if made.pictures.contains(&ExpressionArtKind::MouthSheet) {
                "Next: move the sliders in Params, under the character, to pose it, then open \
                 Expressions beside it to try the mouths."
            } else {
                "Next: move the sliders in Params, under the character, to pose it."
            },
            show: "Show character",
            save: "Save model…",
        }
    }

    /// What the dialog shows now, with times as of `now`.
    #[must_use]
    pub fn dialog(&self, now: Instant) -> ImportDialog {
        let stage = self.stage();
        let title = match (stage, self.route, &self.made) {
            (Stage::Ready, _, Some(made)) => format!("{} is ready", made.name),
            (_, Route::Drawing, _) => "Create a character from a drawing".to_owned(),
            (_, Route::Layers, _) => "Create a character from layers".to_owned(),
        };
        let body = match (stage, &self.made) {
            (Stage::Source(route), _) => DialogBody::Source(self.source_view(route)),
            (Stage::Review(route), _) => DialogBody::Review(Box::new(self.review(route))),
            (Stage::Ready, Some(made)) => DialogBody::Ready(Self::ready(made)),
            (Stage::Create(_) | Stage::Ready, _) => DialogBody::Create(self.create(now)),
        };
        ImportDialog {
            title,
            stage,
            steps: self.header(stage),
            body,
            error: self.error.clone(),
            close: if self.run.is_some() { "Hide" } else { "Close" },
        }
    }

    /// The chip that stands for the hidden dialog.
    #[must_use]
    pub fn chip(&self, now: Instant) -> Option<ImportChip> {
        if self.open {
            return None;
        }
        let name = self.name();
        if self.run.is_some() {
            let tasks = self.tasks();
            let step = tasks.iter().find_map(|(task, state)| {
                matches!(state, TaskState::Running { .. }).then(|| match task {
                    Task::Picture(_) => "Pictures",
                    task => task_title(*task),
                })
            });
            let (left, _) = time_left(&tasks, now);
            let left = if left < 60 {
                "less than a minute left".to_owned()
            } else {
                format!("{} min left", minutes(left))
            };
            let text = match step {
                Some(step) => format!("Creating {name} · {step} · {left}"),
                None => format!("Creating {name} · {left}"),
            };
            return Some(ImportChip {
                text,
                failed: false,
            });
        }
        self.failed.then(|| ImportChip {
            text: format!("Creating {name} stopped"),
            failed: true,
        })
    }
}

impl Workbench {
    /// What the import dialog shows now; `None` while it is hidden.
    #[must_use]
    pub fn import_dialog(&self) -> Option<ImportDialog> {
        self.importer
            .is_open()
            .then(|| self.importer.dialog(self.clock.now()))
    }

    /// The chip in the top bar while the dialog is hidden and a run goes or
    /// stopped; clicking it is [`Self::open_import`].
    #[must_use]
    pub fn import_chip(&self) -> Option<ImportChip> {
        self.importer.chip(self.clock.now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_minutes_and_seconds() {
        assert_eq!(clock_time(Duration::from_secs(134)), "2:14");
        assert_eq!(clock_time(Duration::from_secs(41)), "0:41");
        assert_eq!(minutes(61), 2);
        assert_eq!(minutes(0), 1);
    }

    #[test]
    fn pictures_running_together_count_once_in_the_time_left() {
        let now = Instant::now();
        let picture = |kind| (Task::Picture(kind), TaskState::Waiting);
        let tasks = [
            (
                Task::Body,
                TaskState::Done {
                    took: Duration::from_secs(120),
                },
            ),
            (
                Task::Face,
                TaskState::Running {
                    since: now - Duration::from_secs(20),
                },
            ),
            picture(ExpressionArtKind::MouthSheet),
            picture(ExpressionArtKind::ClosedEyes),
            (Task::Rig, TaskState::Waiting),
        ];
        assert_eq!(time_left(&tasks, now), (50 + 45 + 45, 135 + 70 + 45 + 45));
    }

    #[test]
    fn lists_read_as_a_sentence() {
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(listed(&names(&["a"])), "a");
        assert_eq!(listed(&names(&["a", "b", "c"])), "a, b and c");
        assert_eq!(sentence_start("mouth shapes"), "Mouth shapes");
    }
}
