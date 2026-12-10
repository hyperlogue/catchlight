//! What the character jobs panel shows, as plain data a view draws without
//! a word or a rule of its own, and the chip that stands for a hidden run.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use catchlight_editor_protocol::{ApiKeySource, ImageService};
use catchlight_editor_server::Unit;
pub use catchlight_editor_server::character_job::FileState;
use catchlight_editor_server::character_job::{
    CLOSED_EYES, DRAWING, HEAD, HEAD_GRAPH, JobFile, JobSummary, LAYER_INFO, LAYERS, MOUTH_SHEET,
    tuning_keys,
};

use super::words::{self, Problem, plural, service_name, unit_title};
use super::{
    CharacterJobId, Content, JobPanel, JobStep, Loaded, RigStep, SERVICES, Selected, Target,
    UnitState, Units, records_of, service_slot, tuning_value,
};
use crate::workbench::Workbench;

/// A button, and why it is off when it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub label: &'static str,
    pub enabled: bool,
    pub reason: Option<String>,
}

impl Button {
    const fn new(label: &'static str, blocked: Option<String>) -> Self {
        Self {
            label,
            enabled: blocked.is_none(),
            reason: blocked,
        }
    }
}

/// What a file dialog asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// One file of these extensions.
    File(&'static [&'static str]),
    Folder,
}

/// A button that opens a file dialog; what is chosen goes to
/// [`Workbench::give_job_files`] with [`Self::target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickButton {
    pub label: &'static str,
    /// The file dialog's title.
    pub dialog: &'static str,
    pub want: Want,
    pub target: Target,
    pub enabled: bool,
}

/// A button that opens a save dialog; the path chosen goes to
/// [`Workbench::save_job_file_copy`] with [`Self::key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveButton {
    pub label: &'static str,
    pub key: String,
    pub file_name: String,
    pub extensions: &'static [&'static str],
}

/// A button that opens a save dialog; the path chosen goes to
/// [`Workbench::export_character_job`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportButton {
    pub label: &'static str,
    pub file_name: String,
}

/// A job that cannot be read, among the past jobs: only deleting it is
/// offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableCard {
    /// Why, as one plain sentence.
    pub reason: String,
    /// "Its folder: …".
    pub folder: String,
    /// The technical cause, shown dim and monospaced.
    pub detail: String,
    pub note: &'static str,
    /// The folder and the detail show, in full, on the card:
    /// [`Workbench::toggle_past_job_details`].
    pub expanded: bool,
    /// "Show details" or "Hide details".
    pub toggle: &'static str,
}

/// One past job. Clicking it is [`Workbench::open_past_job`], or for one
/// that cannot be read [`Workbench::toggle_past_job_details`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobCard {
    /// For element ids.
    pub id: String,
    pub job: CharacterJobId,
    pub name: String,
    /// How far it is: "Needs a drawing", "Ready to split", "Layers ready",
    /// "Ready to rig", "Rigged", or "Cannot be read".
    pub note: &'static str,
    /// A run goes on it.
    pub running: Option<&'static str>,
    /// The note with when the job last changed, or that it is generating:
    /// "Ready to rig · 8 minutes ago".
    pub detail: String,
    /// What it holds, telling apart jobs of one name: "drawing · 17
    /// layers · mouth, eyes, head turns".
    pub layers: Option<String>,
    /// The top of the job's drawing or layers, square; `None` shows a
    /// neutral mark.
    pub thumbnail: Option<super::Picture>,
    /// The job the steps showed last, marked with [`Self::open_mark`].
    pub open: bool,
    pub open_mark: Option<&'static str>,
    /// Renaming takes the new name through
    /// [`Workbench::rename_character_job`].
    pub rename: Option<&'static str>,
    pub export: Option<ExportButton>,
    /// Asks through [`Workbench::delete_character_job`].
    pub delete: Button,
    /// Drawn quieter: a job that cannot be read.
    pub dim: bool,
    pub unreadable: Option<UnreadableCard>,
}

/// What shows while there are no past jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyPast {
    pub title: &'static str,
    pub text: &'static str,
}

/// The past jobs' own dialog: [`Workbench::open_past_jobs`]. Closing it
/// is [`Workbench::close_past_jobs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastJobsView {
    pub title: &'static str,
    pub close: &'static str,
    /// [`Workbench::new_character_from_past`].
    pub new: Button,
    /// Opens a file dialog titled [`Self::import_dialog`] for one zip file,
    /// which goes to [`Workbench::import_character_job`].
    pub import: Button,
    pub import_dialog: &'static str,
    pub error: Option<String>,
    pub no_store: Option<&'static str>,
    pub busy: Option<&'static str>,
    pub cards: Vec<JobCard>,
    pub empty: Option<EmptyPast>,
    pub confirm: Option<ConfirmView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Optional,
    Outdated,
    Running,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMark {
    pub kind: MarkKind,
    pub text: &'static str,
}

/// A row of the files tree. Selecting it is
/// [`Workbench::select_job_file`] with [`Self::target`]; a folder's
/// arrow is [`Workbench::toggle_job_folder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub id: String,
    pub target: Target,
    /// 0 at the top, 1 inside the `layers` folder.
    pub depth: u8,
    /// For the folder: whether it is open.
    pub folder: Option<bool>,
    pub label: String,
    /// The file's key, `layers/` for the folder, shown beside the label;
    /// `None` inside the folder, which names it already.
    pub key: Option<String>,
    pub state: FileState,
    /// "Needs a file", "Optional", "Ready", "Generated" or "Your file".
    /// The file's state, when there is one worth saying.
    pub badge: Option<&'static str>,
    pub marks: Vec<FileMark>,
    pub selected: bool,
}

/// One of the steps in the title bar; an enabled one is
/// [`Workbench::go_to_job_step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepView {
    pub step: JobStep,
    pub number: &'static str,
    pub label: &'static str,
    /// The step shown.
    pub current: bool,
    /// Finished: drawn with a tick.
    pub done: bool,
    pub enabled: bool,
    /// Why it is off.
    pub reason: Option<String>,
}

/// Where nothing is held yet: a drop target, which hands the paths to
/// [`Workbench::give_job_files`] with [`Self::target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropView {
    pub target: Target,
    pub title: String,
    /// The kinds of file taken.
    pub hint: &'static str,
    /// Why it cannot be generated now, when a run could make it.
    pub reason: Option<String>,
    pub choose: Vec<PickButton>,
}

/// The service a unit asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServicePick {
    /// The split is always Gemini's.
    Fixed {
        service: ImageService,
        label: &'static str,
    },
    /// [`Workbench::set_job_unit_service`].
    Choice {
        chosen: ImageService,
        options: [(ImageService, &'static str); 2],
        enabled: bool,
    },
}

/// One unit of the generation list. Its tick box is
/// [`Workbench::tick_job_unit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitRow {
    pub id: String,
    pub unit: Unit,
    pub title: &'static str,
    pub makes: &'static str,
    pub ticked: bool,
    pub enabled: bool,
    /// Ticked because another unit brings it: "Needed by the face layers".
    pub locked: Option<String>,
    /// Why it cannot run now.
    pub unavailable: Option<String>,
    /// "1 request", or "free" for a kept face only put together.
    pub requests: Option<String>,
    /// "Checking…" while the store looks at what it is drawn from.
    pub checking: Option<&'static str>,
    /// A paid reply for it that is kept but could not be used, and why.
    pub kept: Option<String>,
    pub service: ServicePick,
    pub prompt: PromptPick,
}

/// A unit's prompt: [`Workbench::toggle_job_prompt`] opens and closes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPick {
    /// "Prompt", or "Edited prompt" when the job sends its own.
    pub label: &'static str,
    pub edited: bool,
    pub enabled: bool,
    pub reason: Option<String>,
    pub editor: Option<PromptEditor>,
}

/// The open prompt: typing is [`Workbench::set_job_prompt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptEditor {
    pub text: String,
    /// [`Workbench::save_job_prompt`].
    pub save: Button,
    /// [`Workbench::reset_job_prompt`].
    pub reset: Button,
}

/// Asks for a key, as the one thing between the person and Generate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectCard {
    pub title: String,
    pub text: &'static str,
    /// Shown in the empty field; never a key.
    pub placeholder: &'static str,
    /// Saves through [`Workbench::save_job_image_key`].
    pub save: &'static str,
    /// Where a key comes from, as a label and an address.
    pub link: (&'static str, &'static str),
    pub place: &'static str,
    /// Why the saved key needs replacing.
    pub refused: Option<String>,
}

/// A service's key, never the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    /// Not read yet.
    Unknown,
    Saved {
        text: String,
        /// [`Workbench::remove_job_image_key`].
        remove: &'static str,
    },
    Environment {
        text: String,
    },
    Connect(ConnectCard),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyCard {
    pub service: ImageService,
    pub state: KeyState,
    /// The model it draws with, once read; [`Workbench::set_job_image_model`].
    pub model: Option<String>,
}

/// The units to run, what they cost and the keys they need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateView {
    pub title: &'static str,
    pub rows: Vec<UnitRow>,
    /// [`Workbench::tick_all_job_units`].
    pub select_all: Button,
    /// "3 requests to Gemini · about 4 minutes · roughly US$1.04".
    pub total: String,
    pub note: &'static str,
    /// For each service the ticked units pay.
    pub keys: Vec<KeyCard>,
    /// [`Workbench::generate`].
    pub generate: Button,
    /// "Already have layers?", before [`GenerateView::choose`].
    pub already: &'static str,
    /// "Choose a PSD…" and "or a folder…", or "Choose a file…".
    pub choose: Vec<PickButton>,
    /// Back to the held file: [`Workbench::back_from_generate`].
    pub back: Option<&'static str>,
}

/// One version of a file, newest first. Selecting it is
/// [`Workbench::view_job_version`]: `None` for the current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRow {
    pub id: String,
    pub version: u32,
    /// Where it came from: "From girl.png".
    pub label: String,
    /// When: "8 minutes ago".
    pub when: String,
    pub current: bool,
    /// The preview shows it.
    pub shown: bool,
    /// "outdated", when made from what is no longer current.
    pub outdated: Option<&'static str>,
    /// "current", beside the current one.
    pub mark: Option<&'static str>,
    pub thumbnail: Option<super::Picture>,
}

/// Making the version or the set shown current:
/// [`Workbench::use_job_version`] or [`Workbench::use_job_layer_set`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseShown {
    pub id: u32,
    /// "Showing an older version."
    pub note: &'static str,
    pub label: &'static str,
}

/// A held file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileView {
    pub key: String,
    pub title: String,
    /// The shown version's; `None` while it is read.
    pub content: Option<Content>,
    /// What shows instead of the content while there is none to show:
    /// "Reading…", or why it cannot be shown.
    pub placeholder: Option<&'static str>,
    /// Shown on white paper, as a drawing or a picture is; a layer shows on
    /// a well where light and dark art both read.
    pub paper: bool,
    /// Where the shown version came from, and when.
    pub origin: String,
    /// While an older version shows.
    pub use_shown: Option<UseShown>,
    /// Made from what is no longer current.
    pub outdated: Option<String>,
    pub replace: PickButton,
    pub save: SaveButton,
    /// [`Workbench::generate_again`], where a unit makes the file.
    pub generate_again: Option<Button>,
    pub history_title: &'static str,
    pub history: Vec<VersionRow>,
}

/// One layer set, newest first. Selecting it is
/// [`Workbench::view_job_layer_set`]: `None` for the current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetRow {
    pub id: String,
    pub set: u32,
    /// Where it came from: "From akari".
    pub label: String,
    /// When: "8 minutes ago".
    pub when: String,
    /// "300×260".
    pub size: String,
    pub current: bool,
    pub shown: bool,
    pub outdated: Option<&'static str>,
    pub mark: Option<&'static str>,
    /// The set put together, small.
    pub thumbnail: Option<super::Picture>,
}

/// The `layers` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayersView {
    /// "17 layers · 1024×1536".
    pub summary: String,
    /// The shown set's layers put together, once the store gives it.
    pub composite: Option<super::Picture>,
    /// Instead of the composite, until it is read.
    pub placeholder: Option<&'static str>,
    pub origin: String,
    pub outdated: Option<String>,
    pub sets_title: &'static str,
    pub sets: Vec<SetRow>,
    /// While an older set is picked out.
    pub use_shown: Option<UseShown>,
    pub generate_again: Option<Button>,
    pub replace: Vec<PickButton>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Waiting,
    Running,
    Done,
    Failed,
    Stopped,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: String,
    pub unit: Unit,
    pub title: &'static str,
    pub state: RowState,
    /// "Waiting", "Running for 12 s", "Done in 41 s", "Failed".
    pub text: String,
    /// What the service is doing, while it runs.
    pub detail: Option<String>,
    pub problem: Option<Problem>,
}

/// The run going on the selected job, or the last one that ended on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunView {
    pub heading: String,
    pub status: String,
    pub rows: Vec<RunRow>,
    /// What is kept after a failure or a stop, after its title.
    pub kept: Option<(&'static str, String)>,
    /// [`Workbench::stop_generating`].
    pub stop: Option<Button>,
    /// [`Workbench::dismiss_job_run`].
    pub dismiss: Option<&'static str>,
    /// [`Workbench::close_character_jobs`]: the run carries on.
    pub hide: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewBody {
    /// Nothing to show, and why.
    Empty(&'static str),
    Drop(DropView),
    Generate(Box<GenerateView>),
    File(Box<FileView>),
    Layers(Box<LayersView>),
    /// A job whose record cannot be read: only deleting it is offered.
    Unreadable(UnreadableView),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableView {
    /// Deleting it asks through [`Workbench::delete_character_job`].
    pub job: CharacterJobId,
    pub title: &'static str,
    pub reason: String,
    /// "Its folder: …".
    pub folder: String,
    /// The technical cause, shown dim and monospaced.
    pub detail: String,
    pub note: &'static str,
    pub delete: Button,
}

/// The files step's right side: what the selected file shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetsView {
    pub run: Option<RunView>,
    pub body: PreviewBody,
}

/// [`Workbench::set_job_rig_step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigSwitch {
    pub step: RigStep,
    pub label: &'static str,
    pub note: Option<&'static str>,
    pub on: bool,
    pub enabled: bool,
}

/// One tuning key: typing is [`Workbench::set_job_tuning`], the reset
/// [`Workbench::reset_job_tuning`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningRow {
    pub id: String,
    pub key: &'static str,
    pub doc: Option<&'static str>,
    pub default: String,
    /// "0 to 1", when the key has a range.
    pub range: Option<String>,
    /// As typed; blank is the default.
    pub value: String,
    pub placeholder: String,
    /// It overrides the rig's own value.
    pub changed: bool,
    /// "changed", beside the key while it does.
    pub changed_mark: Option<&'static str>,
    /// "default 0.6 · 0 to 1", or "default 4.5" without a range.
    pub limits: String,
    /// What is wrong with the text typed.
    pub invalid: Option<String>,
    pub reset: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningView {
    /// [`Workbench::show_job_tuning`].
    pub label: &'static str,
    /// "60 values · 1 changed", beside the label.
    pub summary: String,
    pub shown: bool,
    /// "2 changed".
    pub changed: Option<String>,
    /// [`Workbench::set_job_tuning_filter`].
    pub filter_label: &'static str,
    pub filter: String,
    /// Only while shown, filtered.
    pub rows: Vec<TuningRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigView {
    pub enabled: bool,
    pub reason: Option<String>,
    /// What goes into the rig.
    pub inputs_title: &'static str,
    pub inputs: Vec<RigInput>,
    /// [`Workbench::set_rig_name`], kept by [`Workbench::commit_rig_name`].
    pub name_label: &'static str,
    pub name: String,
    pub steps_title: &'static str,
    pub steps: Vec<RigSwitch>,
    pub tuning: TuningView,
    /// [`Workbench::create_character`].
    pub create: Button,
    /// "Rigging…" while it rigs, else when it was last rigged.
    pub status: Option<String>,
    pub error: Option<String>,
}

/// One thing the rig is made from, and what of it there is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigInput {
    /// Clicking it goes back to the files with this one selected:
    /// [`Workbench::select_job_file`].
    pub target: Target,
    pub label: String,
    /// "16 layers", "Your file", or "Not given: the head keeps its usual
    /// motion".
    pub state: String,
    pub given: bool,
    /// The shown layer set put together, beside the layers.
    pub picture: Option<super::Picture>,
}

/// What a footer button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterAction {
    /// [`Workbench::generate`].
    Generate,
    /// [`Workbench::stop_generating`].
    Stop,
    /// [`Workbench::next_job_step`].
    Next,
    /// [`Workbench::back_job_step`].
    Back,
    /// [`Workbench::create_character`].
    Create,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterButton {
    pub action: FooterAction,
    pub button: Button,
    /// At most one button of the footer is primary.
    pub primary: bool,
}

/// The row pinned under the steps: how it goes on the left, closing and
/// the step's actions on the right, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footer {
    pub status: Option<String>,
    /// The status is a failure.
    pub failed: bool,
    /// [`Workbench::close_character_jobs`]: "Hide" while a run goes; not on
    /// the rig step.
    pub close: Option<&'static str>,
    pub buttons: Vec<FooterButton>,
}

impl Footer {
    /// The primary button, if one is.
    #[must_use]
    pub fn primary(&self) -> Option<&FooterButton> {
        self.buttons.iter().find(|button| button.primary)
    }
}

/// Deleting a job waits for this: [`Workbench::confirm_character_job_delete`]
/// or [`Workbench::cancel_character_job_delete`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmView {
    pub title: String,
    pub text: &'static str,
    /// Only when the job holds paid replies.
    pub warning: Option<&'static str>,
    pub cancel: &'static str,
    pub confirm: &'static str,
}

/// The whole panel: the steps of one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPanelView {
    pub title: &'static str,
    /// Beside the title: the job's name.
    pub subtitle: Option<String>,
    /// [`Workbench::close_character_jobs`]: "Hide" while a run goes.
    pub close: &'static str,
    pub error: Option<String>,
    /// There is no folder to keep characters in; nothing else is offered.
    pub no_store: Option<&'static str>,
    /// "Reading…" while the store is read or changed.
    pub busy: Option<&'static str>,
    /// [`Workbench::browse_past_jobs`]: the steps' dialog gives way to the
    /// past jobs' own.
    pub browse: Button,
    /// In the middle of the title bar.
    pub steps: Vec<StepView>,
    pub step: JobStep,
    /// "Files", over the tree.
    pub files_title: &'static str,
    pub files: Vec<FileRow>,
    pub assets: AssetsView,
    pub rig: RigView,
    pub footer: Footer,
    pub confirm: Option<ConfirmView>,
}

/// A hidden run, in the window's top bar; clicking it is
/// [`Workbench::open_character_jobs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobChip {
    pub text: String,
    pub failed: bool,
}

fn note(summary: &JobSummary) -> &'static str {
    use catchlight_editor_protocol::ExpressionArtKind::{ClosedEyes, MouthSheet};
    if summary.rigged.is_some() {
        "Rigged"
    } else if summary.has_layers
        && summary.pictures.contains(&MouthSheet)
        && summary.pictures.contains(&ClosedEyes)
    {
        "Ready to rig"
    } else if summary.has_layers {
        "Layers ready"
    } else if summary.has_drawing {
        "Ready to split"
    } else {
        "Needs a drawing"
    }
}

/// What a job holds, short: "drawing · 17 layers · mouth, eyes".
fn holds(summary: &JobSummary) -> Option<String> {
    use catchlight_editor_protocol::ExpressionArtKind::{ClosedEyes, HeadGraph, MouthSheet};
    let mut parts = Vec::new();
    if summary.has_drawing {
        parts.push("drawing".to_owned());
    }
    if let Some((count, _)) = summary.layers {
        parts.push(plural(count, "layer", "layers"));
    }
    let pictures: Vec<&str> = [
        (MouthSheet, "mouth"),
        (ClosedEyes, "eyes"),
        (HeadGraph, "head turns"),
    ]
    .into_iter()
    .filter(|(kind, _)| summary.pictures.contains(kind))
    .map(|(_, name)| name)
    .collect();
    if !pictures.is_empty() {
        parts.push(pictures.join(", "));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

const fn badge(state: FileState) -> &'static str {
    match state {
        FileState::AwaitingFile => "Needs a file",
        FileState::ReadyToGenerate => "Ready",
        FileState::Generated => "Generated",
        FileState::Given => "Your file",
    }
}

/// A tree row's badge: an empty optional file says only that it is
/// optional, which its mark does.
const fn row_badge(state: FileState, optional: bool) -> Option<&'static str> {
    match state {
        FileState::AwaitingFile if optional => None,
        state => Some(badge(state)),
    }
}

/// A new character's files, which wait for one.
fn draft_files() -> Vec<JobFile> {
    [
        DRAWING,
        LAYER_INFO,
        HEAD,
        MOUTH_SHEET,
        CLOSED_EYES,
        HEAD_GRAPH,
    ]
    .into_iter()
    .map(|key| JobFile {
        key: key.to_owned(),
        state: FileState::AwaitingFile,
        optional: matches!(key, HEAD | HEAD_GRAPH),
        versions: Vec::new(),
        current: None,
    })
    .collect()
}

/// "12 s", "2 min 5 s".
fn seconds(time: Duration) -> String {
    let s = time.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

/// Seconds a unit has left, from how long it usually takes.
fn left(unit: Unit, state: &UnitState, now: Instant) -> u64 {
    let expected = words::expected(unit);
    match state {
        UnitState::Waiting => expected.as_secs(),
        UnitState::Running { since } => expected
            .saturating_sub(now.saturating_duration_since(*since))
            .as_secs(),
        _ => 0,
    }
}

/// Seconds left, pictures counted once as they run together; never less
/// than the slowest unfinished request usually takes, which a request
/// running late still may.
fn time_left(units: &[(Unit, ImageService, UnitState)], now: Instant) -> u64 {
    let mut remaining = 0;
    let mut pictures = 0;
    let mut slowest = 0;
    for (unit, _, state) in units {
        if matches!(state, UnitState::Waiting | UnitState::Running { .. }) {
            slowest = slowest.max(words::expected(*unit).as_secs());
        }
        let left = left(*unit, state, now);
        if unit.picture().is_some() {
            pictures = pictures.max(left);
        } else {
            remaining += left;
        }
    }
    (remaining + pictures).max(slowest)
}

fn range(range: (f64, f64)) -> Option<String> {
    (range.0 > f64::MIN || range.1 < f64::MAX).then(|| format!("{} to {}", range.0, range.1))
}

const fn rig_text(step: RigStep) -> (&'static str, Option<&'static str>) {
    match step {
        RigStep::Blush => (
            "Separate blush",
            Some("The blush goes on layers of its own, so it can fade."),
        ),
        RigStep::HairShadow => (
            "Hair shadow on the face",
            Some("Shades the face under the front hair."),
        ),
        RigStep::ClothingShadows => (
            "Clothing shadows",
            Some("Shades each garment where another overlaps it."),
        ),
        RigStep::TuneHair => (
            "Tune hair motion",
            Some("Simulates the hair so its swing never folds the art. Slower."),
        ),
    }
}

/// The extensions a saved copy of `key` takes, from what its bytes are: a
/// layer is always saved as a PNG as large as its canvas.
pub(super) fn save_extensions(key: &str, bytes: &[u8]) -> &'static [&'static str] {
    if key.starts_with(LAYERS) {
        words::PNG
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        &["jpg", "jpeg"]
    } else if bytes.get(8..12) == Some(b"WEBP") {
        &["webp"]
    } else {
        words::PNG
    }
}

const OUTDATED: &str = "outdated";

const READING: &str = "Reading…";

const UNREADABLE_NOTE: &str =
    "It may still hold replies that were paid for. Catchlight can only delete it.";

/// The most characters of a file name a version's row shows.
const ROW_NAME: usize = 26;

impl JobPanel {
    /// The units of the run on the selected job, going or ended.
    fn shown_run(&self) -> Option<(Units, bool, &str)> {
        let selected = self.selected()?;
        if let Some(run) = self.run.as_ref().filter(|run| &run.job == selected) {
            return Some((records_of(&run.units), true, &run.name));
        }
        let ran = self.ran.as_ref().filter(|ran| &ran.job == selected)?;
        Some((ran.units.clone(), false, &ran.name))
    }

    /// The past jobs' dialog, with times as of `wall`.
    #[must_use]
    pub fn past_view(&self, wall: SystemTime) -> PastJobsView {
        let mut cards = Vec::new();
        for summary in &self.list {
            let running = self.running_on(&summary.id);
            let generating = running.then_some("Generating…");
            let open = self.selected() == Some(&summary.id);
            cards.push(JobCard {
                id: format!("job-{}", summary.id),
                job: summary.id.clone(),
                name: summary.name.clone(),
                note: note(summary),
                running: generating,
                detail: generating.map_or_else(
                    || {
                        let when = summary.rigged.unwrap_or(summary.changed);
                        format!("{} · {}", note(summary), words::ago(when, wall))
                    },
                    str::to_owned,
                ),
                layers: holds(summary),
                thumbnail: self
                    .pictures
                    .thumbnails
                    .iter()
                    .find(|(job, _)| job == &summary.id)
                    .map(|(_, picture)| picture.clone()),
                open,
                open_mark: open.then_some("Last opened"),
                rename: Some("Rename"),
                export: Some(ExportButton {
                    label: "Export as a zip file",
                    file_name: words::export_name(&summary.name),
                }),
                delete: Button::new("Delete", running.then(|| "Stop its run first.".to_owned())),
                dim: false,
                unreadable: None,
            });
        }
        for job in &self.unreadable {
            let expanded = self.details.as_ref() == Some(&job.id);
            cards.push(JobCard {
                id: format!("job-{}", job.id),
                job: job.id.clone(),
                name: "Cannot be read".to_owned(),
                note: "Cannot be read",
                running: None,
                detail: job.reason.clone(),
                layers: None,
                thumbnail: None,
                open: false,
                open_mark: None,
                rename: None,
                export: None,
                delete: Button::new("Delete", None),
                dim: true,
                unreadable: Some(UnreadableCard {
                    reason: job.reason.clone(),
                    folder: format!("Its folder: {}", job.dir.display()),
                    detail: job.detail.clone(),
                    note: UNREADABLE_NOTE,
                    expanded,
                    toggle: if expanded {
                        "Hide details"
                    } else {
                        "Show details"
                    },
                }),
            });
        }
        let empty = (cards.is_empty() && self.listed).then_some(EmptyPast {
            title: "No characters yet",
            text: "Start a new character, or drop a drawing or layers here.",
        });
        PastJobsView {
            title: "Past jobs",
            close: "Close",
            new: self.new_button(),
            import: Button::new(
                "Import…",
                if self.store_missing() {
                    Some("There is nowhere to keep characters.".to_owned())
                } else {
                    self.busy().then(|| READING.to_owned())
                },
            ),
            import_dialog: "Import a character from a zip file",
            error: self.error.clone(),
            no_store: self.store_missing().then_some(super::NO_STORE),
            busy: self.busy().then_some(READING),
            cards,
            empty,
            confirm: self.confirm_view(),
        }
    }

    fn new_button(&self) -> Button {
        Button::new(
            "New character",
            self.store_missing()
                .then(|| "There is nowhere to keep characters.".to_owned()),
        )
    }

    /// The job's name beside the title.
    fn subtitle(&self) -> Option<String> {
        match self.selected.as_ref()? {
            Selected::Draft => Some(super::NEW_NAME.to_owned()),
            Selected::Job(id) => self
                .list
                .iter()
                .find(|summary| &summary.id == id)
                .map(|summary| summary.name.clone()),
        }
    }

    fn files_of_job(&self) -> Option<Vec<JobFile>> {
        match &self.selected {
            Some(Selected::Draft) => Some(draft_files()),
            Some(Selected::Job(_)) => Some(self.loaded_job()?.job.files()),
            None => None,
        }
    }

    /// The marks a run puts on the files `unit` makes.
    fn run_marks(&self, loaded: Option<&Loaded>) -> Vec<(String, MarkKind)> {
        let (Some(loaded), Some((units, _, _))) = (loaded, self.shown_run()) else {
            return Vec::new();
        };
        let mut marks = Vec::new();
        for (unit, _, state) in units {
            let kind = match state {
                UnitState::Running { .. } => MarkKind::Running,
                UnitState::Failed(_) => MarkKind::Failed,
                _ => continue,
            };
            for key in loaded.job.files_of(unit) {
                marks.push((key, kind));
            }
        }
        marks
    }

    fn files_view(&self) -> Vec<FileRow> {
        let Some(files) = self.files_of_job() else {
            return Vec::new();
        };
        let run = self.run_marks(self.loaded_job());
        let marks_of = |file: &JobFile, keys: &[&str]| {
            let mut marks = Vec::new();
            if file.optional {
                marks.push(FileMark {
                    kind: MarkKind::Optional,
                    text: "optional",
                });
            }
            if file.outdated() {
                marks.push(FileMark {
                    kind: MarkKind::Outdated,
                    text: "outdated",
                });
            }
            for (kind, text) in [
                (MarkKind::Running, "generating"),
                (MarkKind::Failed, "failed"),
            ] {
                let marked = run
                    .iter()
                    .any(|(key, k)| *k == kind && keys.iter().any(|at| at == key));
                if marked {
                    marks.push(FileMark { kind, text });
                }
            }
            marks
        };
        let layer_keys: Vec<String> = files
            .iter()
            .filter(|file| file.key.starts_with(LAYERS))
            .map(|file| file.key.clone())
            .collect();
        let layer_keys: Vec<&str> = layer_keys.iter().map(String::as_str).collect();
        let has_set = files
            .iter()
            .any(|file| file.key == LAYER_INFO && file.current.is_some());
        let selected = |target: &Target| self.target.as_ref() == Some(target);
        // While a file is generated its mark says so; its badge would say
        // what it was before.
        let badge = |marks: &[FileMark], state, optional| {
            (!marks.iter().any(|m| m.kind == MarkKind::Running))
                .then(|| row_badge(state, optional))
                .flatten()
        };
        let mut rows = Vec::new();
        for file in &files {
            let target = Target::File(file.key.clone());
            if file.key == LAYER_INFO {
                let folder = Target::Layers;
                let marks = marks_of(file, &layer_keys);
                rows.push(FileRow {
                    id: "file-layers".to_owned(),
                    selected: selected(&folder),
                    target: folder,
                    depth: 0,
                    folder: Some(self.expanded),
                    label: words::file_title(LAYERS),
                    key: Some(LAYERS.to_owned()),
                    state: file.state,
                    badge: badge(&marks, file.state, false),
                    marks,
                });
            }
            let inside = file.key.starts_with(LAYERS);
            if inside && (!self.expanded || !has_set) {
                continue;
            }
            let marks = marks_of(file, &[file.key.as_str()]);
            rows.push(FileRow {
                id: format!("file-{}", file.key),
                selected: selected(&target),
                target,
                depth: u8::from(inside),
                folder: None,
                label: words::file_title(&file.key),
                key: (!inside).then(|| file.key.clone()),
                state: file.state,
                badge: badge(&marks, file.state, file.optional),
                marks,
            });
        }
        rows
    }

    pub(super) fn key_state(&self, service: ImageService) -> KeyState {
        let name = service_name(service);
        let Some(model) = &self.keys.models[service_slot(service)] else {
            return KeyState::Unknown;
        };
        let refused = self.keys.refused[service_slot(service)];
        match model.key {
            ApiKeySource::Environment => KeyState::Environment {
                text: format!("Using the key in {}", service.key_variable()),
            },
            ApiKeySource::Saved if !refused => KeyState::Saved {
                text: format!("{name} key saved"),
                remove: "Remove",
            },
            ApiKeySource::Saved | ApiKeySource::Missing => {
                let text = words::key_text(service);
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

    fn steps_view(&self) -> Vec<StepView> {
        let rig = self.rig_blocker();
        let ready = rig.is_none();
        vec![
            StepView {
                step: JobStep::Assets,
                number: "1",
                label: "Assets",
                current: self.step == JobStep::Assets,
                done: ready,
                enabled: true,
                reason: None,
            },
            StepView {
                step: JobStep::Rig,
                number: "2",
                label: "Rig",
                current: self.step == JobStep::Rig,
                done: false,
                enabled: ready,
                reason: rig,
            },
        ]
    }

    fn pickers(
        &self,
        target: &Target,
        image: &'static str,
        layers: [&'static str; 2],
    ) -> Vec<PickButton> {
        let enabled = !self.store_missing();
        match target {
            Target::Layers => vec![
                PickButton {
                    label: layers[0],
                    dialog: "Choose a See-through PSD",
                    want: Want::File(words::PSD),
                    target: Target::Layers,
                    enabled,
                },
                PickButton {
                    label: layers[1],
                    dialog: "Choose a folder of layers",
                    want: Want::Folder,
                    target: Target::Layers,
                    enabled,
                },
            ],
            Target::File(key) => vec![PickButton {
                label: image,
                dialog: if key == DRAWING {
                    "Choose a drawing"
                } else {
                    "Choose a file"
                },
                want: Want::File(words::extensions(key)),
                target: target.clone(),
                enabled,
            }],
        }
    }

    fn drop_view(&self, target: &Target, reason: Option<String>) -> DropView {
        let key = target.key();
        DropView {
            target: target.clone(),
            title: match target {
                Target::Layers => "Drop your See-through layers here".to_owned(),
                Target::File(key) if key == DRAWING => {
                    "Drop your character drawing here".to_owned()
                }
                Target::File(key) => {
                    format!("Drop the {} here", words::file_title(key).to_lowercase())
                }
            },
            hint: words::accepts(key),
            reason,
            choose: self.pickers(
                target,
                "Choose a file…",
                ["Choose a PSD…", "Choose a folder…"],
            ),
        }
    }

    /// Why a unit was brought into the run by another.
    /// A picture read for the selected job, as `pick` finds it.
    fn job_picture(
        &self,
        pick: impl FnOnce(&super::Pictures) -> Option<super::Picture>,
    ) -> Option<super::Picture> {
        let selected = self.selected()?;
        (self.pictures.job.as_ref() == Some(selected))
            .then(|| pick(&self.pictures))
            .flatten()
    }

    fn brought_by(&self, unit: Unit, closure: &[Unit]) -> String {
        match unit {
            Unit::Body => "Needed by the face layers".to_owned(),
            Unit::Face if self.chosen.contains(&Unit::Body) => "Redone with the body".to_owned(),
            _ => {
                let pictures: Vec<String> = closure
                    .iter()
                    .filter(|u| u.picture().is_some())
                    .map(|u| unit_title(*u).to_lowercase())
                    .collect();
                format!("Needed by the {}", words::listed(&pictures))
            }
        }
    }

    fn prompt_pick(&self, loaded: &Loaded, unit: Unit) -> PromptPick {
        let edited = loaded.job.prompt_edited(unit);
        let blocked = self.prompt_blocked();
        let editor = self
            .open_prompt()
            .filter(|draft| draft.unit == unit)
            .map(|draft| {
                let unchanged = (draft.text == loaded.job.prompt(unit))
                    .then(|| words::PROMPT_UNCHANGED.to_owned());
                let default = (!edited && draft.text == unit.default_prompt())
                    .then(|| words::PROMPT_IS_DEFAULT.to_owned());
                PromptEditor {
                    text: draft.text.clone(),
                    save: Button::new(words::SAVE_PROMPT, blocked.clone().or(unchanged)),
                    reset: Button::new(words::RESET_PROMPT, blocked.clone().or(default)),
                }
            });
        PromptPick {
            label: if edited {
                words::EDITED_PROMPT
            } else {
                words::PROMPT
            },
            edited,
            enabled: blocked.is_none(),
            reason: blocked,
            editor,
        }
    }

    fn generate_view(&self, target: &Target, loaded: &Loaded, back: bool) -> GenerateView {
        let closure = self.closure();
        let plan = self.plan();
        let plan = plan.as_ref();
        let responses = loaded.job.responses();
        let running = self.run.is_some();
        let rows = Unit::ALL
            .into_iter()
            .map(|unit| {
                let unavailable = loaded.available(unit).err();
                let ticked = closure.contains(&unit);
                let locked = (ticked && !self.chosen.contains(&unit))
                    .then(|| self.brought_by(unit, &closure));
                let kept = responses
                    .iter()
                    .rfind(|response| response.unit == unit)
                    .and_then(|response| response.unusable.as_ref())
                    .map(|why| format!("The reply is kept, but it could not be used: {why}"));
                let requests = match Self::requests(unit, plan) {
                    _ if unavailable.is_some() => None,
                    0 => Some("free".to_owned()),
                    n => Some(plural(n, "request", "requests")),
                };
                let service = match unit.picture() {
                    None => ServicePick::Fixed {
                        service: ImageService::Gemini,
                        label: service_name(ImageService::Gemini),
                    },
                    Some(_) => ServicePick::Choice {
                        chosen: self.service_of(unit),
                        options: SERVICES.map(|s| (s, service_name(s))),
                        enabled: !running,
                    },
                };
                let checking =
                    (loaded.checking() && unit.picture().is_some()).then_some("Checking…");
                let prompt = self.prompt_pick(loaded, unit);
                UnitRow {
                    id: format!("unit-{unit:?}").to_lowercase(),
                    checking,
                    kept,
                    unit,
                    title: unit_title(unit),
                    makes: words::unit_makes(unit),
                    ticked,
                    enabled: !running && unavailable.is_none() && locked.is_none(),
                    locked,
                    unavailable,
                    requests,
                    service,
                    prompt,
                }
            })
            .collect();
        let requests: usize = closure.iter().map(|&u| Self::requests(u, plan)).sum();
        let paid = Self::paid_services(plan);
        let mut time: u64 = closure
            .iter()
            .filter(|u| u.picture().is_none())
            .filter(|&&u| Self::requests(u, plan) > 0)
            .map(|&u| words::expected(u).as_secs())
            .sum();
        if closure.iter().any(|u| u.picture().is_some()) {
            time += words::expected(Unit::MouthSheet).as_secs();
        }
        #[expect(clippy::cast_precision_loss, reason = "a count of requests is small")]
        let price: f64 = closure
            .iter()
            .filter(|&&u| self.service_of(u) == ImageService::Gemini)
            .map(|&u| {
                let each = if u.picture().is_some() {
                    words::PICTURE_PRICE
                } else {
                    words::SPLIT_REQUEST_PRICE
                };
                each * Self::requests(u, plan) as f64
            })
            .sum();
        let total = if closure.is_empty() {
            "Tick what to generate.".to_owned()
        } else if requests == 0 {
            "No paid requests · about a minute".to_owned()
        } else {
            let asked = if let [service] = paid[..] {
                format!(
                    "{} to {}",
                    plural(requests, "request", "requests"),
                    service_name(service)
                )
            } else {
                let each: Vec<String> = paid
                    .iter()
                    .map(|&service| {
                        let count = plan.map_or(0, |plan| {
                            plan.units
                                .iter()
                                .filter(|u| {
                                    u.service == service && Self::requests(u.unit, Some(plan)) > 0
                                })
                                .count()
                        });
                        format!("{count} to {}", service_name(service))
                    })
                    .collect();
                format!(
                    "{}: {}",
                    plural(requests, "request", "requests"),
                    words::listed(&each)
                )
            };
            let mut total = format!("{asked} · {}", words::minutes_left(time));
            if price > 0.0 {
                // Only Gemini's price is known; with one service it goes
                // without saying.
                if paid.len() == 1 {
                    total.push_str(&format!(" · roughly US${price:.2}"));
                } else {
                    total.push_str(&format!(" · roughly US${price:.2} at Gemini"));
                }
            }
            total
        };
        let keys = paid
            .iter()
            .map(|&service| KeyCard {
                service,
                state: self.key_state(service),
                model: self.keys.models[service_slot(service)]
                    .as_ref()
                    .map(|m| m.model.clone()),
            })
            .collect();
        let selectable = Unit::ALL.into_iter().any(|u| loaded.available(u).is_ok());
        GenerateView {
            title: "Generate",
            rows,
            select_all: Button::new(
                "Select all",
                if running {
                    Some("Generating…".to_owned())
                } else if selectable {
                    None
                } else {
                    Some("Nothing can be generated yet.".to_owned())
                },
            ),
            total,
            note: "Each service bills your own key. Nothing is charged until you press Generate.",
            keys,
            generate: Button::new("Generate", self.generate_blocked()),
            already: if *target == Target::Layers {
                "Already have layers?"
            } else {
                "Already have one?"
            },
            choose: self.pickers(target, "Choose a file…", ["Choose a PSD…", "or a folder…"]),
            back: back.then_some("Back"),
        }
    }

    fn outdated_text(key: &str) -> String {
        if key.starts_with(LAYERS) {
            "Split from an older drawing.".to_owned()
        } else {
            "Drawn from older layers.".to_owned()
        }
    }

    fn file_view(&self, key: &str, file: &JobFile, wall: SystemTime) -> FileView {
        let makers = !Unit::making(key).is_empty();
        let viewing = self
            .viewing
            .filter(|v| file.versions.iter().any(|version| version.id == *v));
        let shown_id = viewing.or(file.current);
        let shown = file.versions.iter().find(|v| Some(v.id) == shown_id);
        let content = self.content.clone();
        let mut history: Vec<VersionRow> = file
            .versions
            .iter()
            .map(|version| {
                let current = Some(version.id) == file.current;
                VersionRow {
                    id: format!("version-{}", version.id),
                    version: version.id,
                    label: words::source(&version.origin, ROW_NAME),
                    when: words::ago(version.at, wall),
                    current,
                    shown: Some(version.id) == shown_id,
                    outdated: version.outdated.then_some(OUTDATED),
                    mark: current.then_some("current"),
                    thumbnail: self.job_picture(|pictures| {
                        pictures
                            .versions
                            .iter()
                            .find(|(v, _)| *v == version.id)
                            .map(|(_, picture)| picture.clone())
                    }),
                }
            })
            .collect();
        history.reverse();
        let placeholder = match &content {
            None => Some(READING),
            Some(Content::Unreadable) => Some("Catchlight cannot show this file."),
            Some(_) => None,
        };
        FileView {
            key: key.to_owned(),
            title: words::file_title(key),
            placeholder,
            paper: !key.starts_with(LAYERS),
            origin: shown.map_or_else(String::new, |v| words::origin(&v.origin, v.at, wall)),
            use_shown: viewing.map(|id| UseShown {
                id,
                note: "Showing an older version.",
                label: "Use this version",
            }),
            outdated: shown
                .is_some_and(|v| v.outdated)
                .then(|| Self::outdated_text(key)),
            replace: PickButton {
                label: "Replace with a file…",
                dialog: "Choose a file",
                want: Want::File(words::extensions(key)),
                target: Target::File(key.to_owned()),
                enabled: !self.store_missing(),
            },
            save: SaveButton {
                label: "Save a copy…",
                key: key.to_owned(),
                file_name: words::save_name(key),
                extensions: match &content {
                    Some(Content::Image { save_as, .. }) => save_as,
                    Some(Content::Text(_)) => words::JSON,
                    _ => words::extensions(key),
                },
            },
            generate_again: makers.then(|| Button::new("Generate again…", None)),
            history_title: "Versions",
            history,
            content,
        }
    }

    fn layers_view(&self, loaded: &Loaded, info: &JobFile, wall: SystemTime) -> LayersView {
        let files = loaded.job.files();
        let layers = files
            .iter()
            .filter(|f| f.key.starts_with(LAYERS) && f.key != LAYER_INFO && f.current.is_some())
            .count();
        let sets = loaded.job.layer_sets();
        let current = sets.iter().find(|set| set.current);
        let summary = current.map_or_else(
            || plural(layers, "layer", "layers"),
            |set| {
                format!(
                    "{} · {}×{}",
                    plural(layers, "layer", "layers"),
                    set.size.0,
                    set.size.1
                )
            },
        );
        let viewing = self
            .viewing_set
            .filter(|v| sets.iter().any(|set| set.id == *v && !set.current));
        let mut rows: Vec<SetRow> = sets
            .iter()
            .map(|set| SetRow {
                id: format!("set-{}", set.id),
                set: set.id,
                label: words::source(&set.origin, ROW_NAME),
                when: words::ago(set.at, wall),
                size: format!("{}×{}", set.size.0, set.size.1),
                current: set.current,
                shown: viewing.map_or(set.current, |v| v == set.id),
                outdated: set.outdated.then_some(OUTDATED),
                mark: set.current.then_some("current"),
                thumbnail: self.job_picture(|pictures| {
                    pictures
                        .sets
                        .iter()
                        .find(|(id, _)| *id == set.id)
                        .map(|(_, picture)| picture.clone())
                }),
            })
            .collect();
        rows.reverse();
        let shown_set = viewing.or_else(|| current.map(|set| set.id));
        let composite = self.job_picture(|pictures| {
            pictures
                .composite
                .as_ref()
                .filter(|(set, _)| Some(*set) == shown_set)
                .map(|(_, picture)| picture.clone())
        });
        LayersView {
            placeholder: (composite.is_none() && shown_set.is_some())
                .then_some("Putting the layers together…"),
            use_shown: viewing.map(|id| UseShown {
                id,
                note: "An older layer set is picked out.",
                label: "Use this set",
            }),
            summary,
            composite,
            origin: current
                .map_or_else(String::new, |set| words::origin(&set.origin, set.at, wall)),
            outdated: (info.outdated() || current.is_some_and(|set| set.outdated))
                .then(|| Self::outdated_text(LAYERS)),
            sets_title: "Layer sets",
            sets: rows,
            generate_again: Some(Button::new("Generate again…", None)),
            replace: self.pickers(
                &Target::Layers,
                "",
                ["Replace with a PSD…", "Replace with a folder…"],
            ),
        }
    }

    fn body(&self, wall: SystemTime) -> PreviewBody {
        let Some(selected) = &self.selected else {
            return PreviewBody::Empty("Start a new character, or open one from the past jobs.");
        };
        if let Some(job) = self
            .unreadable
            .iter()
            .find(|job| self.selected() == Some(&job.id))
        {
            return PreviewBody::Unreadable(UnreadableView {
                job: job.id.clone(),
                delete: Button::new("Delete…", None),
                title: "This character cannot be read",
                reason: job.reason.clone(),
                folder: format!("Its folder: {}", job.dir.display()),
                detail: job.detail.clone(),
                note: UNREADABLE_NOTE,
            });
        }
        let Some(target) = &self.target else {
            return PreviewBody::Empty(READING);
        };
        if *selected == Selected::Draft {
            return PreviewBody::Drop(self.drop_view(target, None));
        }
        let Some(loaded) = self.loaded_job() else {
            return PreviewBody::Empty(READING);
        };
        let key = match target {
            Target::Layers => LAYER_INFO,
            Target::File(key) => key.as_str(),
        };
        let Some(file) = loaded.job.file_of(key) else {
            return PreviewBody::Empty(READING);
        };
        let makers = match target {
            Target::Layers => vec![Unit::Face],
            Target::File(key) => Unit::making(key),
        };
        let held = file.current.is_some();
        if held && !self.regenerate {
            return match target {
                Target::Layers => {
                    PreviewBody::Layers(Box::new(self.layers_view(loaded, &file, wall)))
                }
                Target::File(key) => PreviewBody::File(Box::new(self.file_view(key, &file, wall))),
            };
        }
        if !makers.is_empty() && (file.state == FileState::ReadyToGenerate || self.regenerate) {
            return PreviewBody::Generate(Box::new(self.generate_view(target, loaded, held)));
        }
        let reason = makers
            .first()
            .and_then(|&unit| loaded.available(unit).err());
        PreviewBody::Drop(self.drop_view(target, reason))
    }

    fn run_view(&self, now: Instant) -> Option<RunView> {
        let (units, going, name) = self.shown_run()?;
        let stopping = going
            && self
                .run
                .as_ref()
                .is_some_and(|run| run.cancel.load(Ordering::Relaxed));
        let rows: Vec<RunRow> = units
            .iter()
            .map(|(unit, service, state)| {
                let (row, text) = match state {
                    UnitState::Waiting => (RowState::Waiting, "Waiting".to_owned()),
                    UnitState::Running { since } => (
                        RowState::Running,
                        format!(
                            "Running for {}",
                            seconds(now.saturating_duration_since(*since))
                        ),
                    ),
                    UnitState::Done { took } if took.is_zero() => {
                        (RowState::Done, "Done".to_owned())
                    }
                    UnitState::Done { took } => {
                        (RowState::Done, format!("Done in {}", seconds(*took)))
                    }
                    UnitState::Failed(_) => (RowState::Failed, "Failed".to_owned()),
                    UnitState::Stopped => (RowState::Stopped, "Stopped".to_owned()),
                    UnitState::Skipped => (RowState::Skipped, "Not started".to_owned()),
                };
                RunRow {
                    id: format!("run-{unit:?}").to_lowercase(),
                    unit: *unit,
                    title: unit_title(*unit),
                    state: row,
                    text,
                    detail: matches!(state, UnitState::Running { .. })
                        .then(|| words::unit_doing(*unit, *service)),
                    problem: match state {
                        UnitState::Failed(problem) => Some(problem.clone()),
                        _ => None,
                    },
                }
            })
            .collect();
        let failed: Vec<Unit> = units
            .iter()
            .filter(|(_, _, s)| matches!(s, UnitState::Failed(_)))
            .map(|(u, _, _)| *u)
            .collect();
        let stopped = units
            .iter()
            .any(|(_, _, s)| matches!(s, UnitState::Stopped));
        if going {
            let left = time_left(&units, now);
            return Some(RunView {
                heading: format!("Generating for {name}"),
                status: if stopping {
                    "Stopping after this step…".to_owned()
                } else {
                    let left = words::minutes_left(left);
                    let mut chars = left.chars();
                    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
                    format!("{}{} left", first.unwrap_or_default(), chars.as_str())
                },
                rows,
                kept: None,
                stop: (!stopping).then(|| Button::new("Stop", None)),
                dismiss: None,
                hide: Some("Hide"),
            });
        }
        let body_done = units
            .iter()
            .any(|(u, _, s)| *u == Unit::Body && matches!(s, UnitState::Done { .. }));
        let layers_done = units
            .iter()
            .any(|(u, _, s)| *u == Unit::Face && matches!(s, UnitState::Done { .. }));
        let kept = match failed.first() {
            Some(Unit::Face) if body_done => Some(
                "The body layers are kept, so trying again starts at the face layers.".to_owned(),
            ),
            Some(Unit::Face | Unit::Body) => None,
            Some(_) => {
                let names: Vec<String> = failed
                    .iter()
                    .map(|u| unit_title(*u).to_lowercase())
                    .collect();
                let what = if layers_done {
                    "The layers and every finished picture are kept"
                } else {
                    "Every finished picture is kept"
                };
                Some(format!(
                    "{what}. Generate the {} again when you are ready.",
                    words::listed(&names)
                ))
            }
            None if stopped => Some("Finished steps are kept.".to_owned()),
            None => None,
        };
        let status = match (failed.len(), stopped) {
            (0, false) => "Done.".to_owned(),
            (0, true) => "Stopped.".to_owned(),
            (1, _) => "One step did not finish.".to_owned(),
            (n, _) => format!("{n} steps did not finish."),
        };
        Some(RunView {
            heading: if failed.is_empty() && !stopped {
                format!("Generated for {name}")
            } else {
                format!("Generating for {name} stopped")
            },
            status,
            rows,
            kept: kept.map(|kept| ("Nothing is lost.", kept)),
            stop: None,
            dismiss: Some("Dismiss"),
            hide: None,
        })
    }

    fn tuning_view(&self) -> TuningView {
        let form = &self.form;
        let filter = form.filter.trim().to_lowercase();
        let changed = form
            .tuning
            .iter()
            .filter(|(key, text)| matches!(tuning_value(key, text), Ok(Some(_))))
            .count();
        let rows = if form.show_tuning {
            tuning_keys()
                .into_iter()
                .filter(|key| {
                    filter.is_empty()
                        || key.key.contains(&filter)
                        || key.doc.to_lowercase().contains(&filter)
                })
                .map(|key| {
                    let value = form.text(key.key).to_owned();
                    let parsed = tuning_value(key.key, &value);
                    let changed = matches!(parsed, Ok(Some(_)));
                    TuningRow {
                        id: format!("tuning-{}", key.key),
                        key: key.key,
                        doc: (!key.doc.is_empty()).then_some(key.doc),
                        default: key.default.to_string(),
                        range: range(key.range),
                        limits: range(key.range).map_or_else(
                            || format!("default {}", key.default),
                            |range| format!("default {} · {range}", key.default),
                        ),
                        placeholder: key.default.to_string(),
                        changed,
                        changed_mark: changed.then_some("changed"),
                        // The key is beside the field already.
                        invalid: parsed.err().map(|why| {
                            why.strip_prefix(&format!("{}: ", key.key))
                                .map_or_else(|| why.clone(), str::to_owned)
                        }),
                        reset: (!value.is_empty()).then_some("Reset"),
                        value,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let count = tuning_keys().len();
        let mut summary = plural(count, "value", "values");
        if changed > 0 {
            summary.push_str(&format!(" · {changed} changed"));
        }
        TuningView {
            label: "Tuning",
            summary,
            shown: form.show_tuning,
            changed: (changed > 0).then(|| format!("{changed} changed")),
            filter_label: "Filter",
            filter: form.filter.clone(),
            rows,
        }
    }

    /// What the rig is made from, one line each.
    fn rig_inputs(&self) -> Vec<RigInput> {
        let Some(loaded) = self.loaded_job() else {
            return Vec::new();
        };
        let files = loaded.job.files();
        let layers = files
            .iter()
            .filter(|f| f.key.starts_with(LAYERS) && f.key != LAYER_INFO && f.current.is_some())
            .count();
        let mut inputs = vec![RigInput {
            target: Target::Layers,
            label: words::file_title(LAYERS),
            state: if layers > 0 {
                plural(layers, "layer", "layers")
            } else {
                "Not given yet".to_owned()
            },
            given: layers > 0,
            picture: self.job_picture(|pictures| pictures.summary.clone()),
        }];
        for (key, missing) in [
            (MOUTH_SHEET, "Not given yet"),
            (CLOSED_EYES, "Not given yet"),
            (HEAD_GRAPH, "Not given: the head keeps its usual motion"),
        ] {
            let file = files.iter().find(|f| f.key == key);
            let state = file.filter(|f| f.current.is_some()).map(|f| f.state);
            inputs.push(RigInput {
                target: Target::file(key),
                label: words::file_title(key),
                state: state.map_or(missing, badge).to_owned(),
                given: state.is_some(),
                picture: None,
            });
        }
        inputs
    }

    fn rig_status(&self, wall: SystemTime) -> Option<String> {
        if self.form.rigging {
            return Some("Rigging…".to_owned());
        }
        let rigged = self.loaded_job()?.job.rigged()?;
        Some(format!("Rigged {}", words::ago(rigged, wall)))
    }

    fn rig_view(&self, wall: SystemTime) -> RigView {
        let reason = match self.loaded_job() {
            Some(loaded) => loaded.job.can_rig().err(),
            None => Some("Choose or start a character first.".to_owned()),
        };
        let enabled = reason.is_none() && !self.form.rigging;
        RigView {
            enabled: reason.is_none(),
            reason,
            inputs_title: "Made from",
            inputs: self.rig_inputs(),
            name_label: "Name",
            name: self.form.name.clone(),
            steps_title: "Rig details",
            steps: RigStep::ALL
                .into_iter()
                .map(|step| {
                    let (label, note) = rig_text(step);
                    let mut options = self.form.options;
                    RigSwitch {
                        step,
                        label,
                        note,
                        on: *step.on(&mut options),
                        enabled,
                    }
                })
                .collect(),
            tuning: self.tuning_view(),
            // A model was made from this job already: another is a new tab.
            create: Button::new(
                if self.loaded_job().is_some_and(|l| l.job.rigged().is_some()) {
                    "Create character again"
                } else {
                    "Create character"
                },
                self.rig_blocked(),
            ),
            status: self.rig_status(wall),
            error: self.form.error.clone(),
        }
    }

    fn confirm_view(&self) -> Option<ConfirmView> {
        let id = self.confirm.as_ref()?;
        let unreadable = self.unreadable.iter().any(|job| &job.id == id);
        if unreadable {
            return Some(ConfirmView {
                title: "Delete this character's folder?".to_owned(),
                text: "Its record cannot be read, so Catchlight cannot tell what it holds.",
                warning: Some("Anything that was paid for to make it is gone for good."),
                cancel: "Keep it",
                confirm: "Delete",
            });
        }
        let summary = self.list.iter().find(|summary| &summary.id == id);
        let name = summary.map_or("this character", |summary| summary.name.as_str());
        let paid = summary.is_some_and(|summary| summary.paid);
        Some(ConfirmView {
            title: format!("Delete {name}?"),
            text: "Its drawing, layers, pictures and every version of them are removed from \
                   this computer.",
            warning: paid.then_some("What was paid for to generate them is gone for good."),
            cancel: "Keep it",
            confirm: "Delete",
        })
    }

    /// What the panel shows now, with times as of `now` and dates as of
    /// `wall`.
    #[must_use]
    pub fn view(&self, now: Instant, wall: SystemTime) -> JobPanelView {
        let no_store = self.store_missing().then_some(super::NO_STORE);
        let assets = AssetsView {
            run: self.run_view(now),
            body: if no_store.is_some() {
                PreviewBody::Empty(super::NO_STORE)
            } else {
                self.body(wall)
            },
        };
        let rig = self.rig_view(wall);
        JobPanelView {
            title: "Create a character",
            subtitle: self.subtitle(),
            close: if self.run.is_some() { "Hide" } else { "Close" },
            error: self.error.clone(),
            no_store,
            busy: self.busy().then_some(READING),
            browse: Button::new("Browse past jobs", None),
            steps: self.steps_view(),
            step: self.step,
            files_title: "Files",
            files: self.files_view(),
            footer: self.footer(&assets, &rig),
            assets,
            rig,
            confirm: self.confirm_view(),
        }
    }

    /// The pinned row for the step shown: its status, then its buttons,
    /// one of them primary at most.
    fn footer(&self, assets: &AssetsView, rig: &RigView) -> Footer {
        let close = if self.run.is_some() { "Hide" } else { "Close" };
        if self.step == JobStep::Rig {
            let (status, failed) = match &rig.error {
                Some(error) => (Some(error.clone()), true),
                None => (rig.status.clone(), false),
            };
            return Footer {
                status,
                failed,
                close: None,
                buttons: vec![
                    FooterButton {
                        action: FooterAction::Back,
                        button: Button::new("Back", None),
                        primary: false,
                    },
                    FooterButton {
                        action: FooterAction::Create,
                        button: rig.create.clone(),
                        primary: true,
                    },
                ],
            };
        }
        let next = Button::new("Next", self.rig_blocker());
        let ready = next.enabled;
        let mut buttons = Vec::new();
        let status = match (&assets.run, &assets.body) {
            (Some(run), _) if run.dismiss.is_none() => {
                let stop = run.stop.clone().unwrap_or_else(|| {
                    Button::new("Stop", Some("Stopping after this step…".to_owned()))
                });
                buttons.push(FooterButton {
                    action: FooterAction::Stop,
                    button: stop,
                    primary: false,
                });
                Some(run.status.clone())
            }
            (_, PreviewBody::Generate(generate)) => {
                buttons.push(FooterButton {
                    action: FooterAction::Generate,
                    button: generate.generate.clone(),
                    primary: !ready,
                });
                Some(generate.total.clone())
            }
            _ if self.checks > 0 => Some(super::CHECKING.to_owned()),
            _ => self.busy().then(|| READING.to_owned()),
        };
        buttons.push(FooterButton {
            action: FooterAction::Next,
            button: next,
            primary: ready,
        });
        Footer {
            status,
            failed: false,
            close: Some(close),
            buttons,
        }
    }

    /// The chip that stands for the hidden panel while a run goes or after
    /// one failed.
    #[must_use]
    pub fn chip(&self, now: Instant) -> Option<JobChip> {
        if self.open {
            return None;
        }
        if let Some(run) = &self.run {
            let units = records_of(&run.units);
            let step = units.iter().find_map(|(unit, _, state)| {
                matches!(state, UnitState::Running { .. }).then(|| match unit {
                    Unit::Body | Unit::Face => unit_title(*unit),
                    _ => "Pictures",
                })
            });
            let left = time_left(&units, now);
            let left = if left < 60 {
                "less than a minute left".to_owned()
            } else {
                format!("{} min left", words::minutes(left))
            };
            let text = match step {
                Some(step) => format!("Generating {} · {step} · {left}", run.name),
                None => format!("Generating {} · {left}", run.name),
            };
            return Some(JobChip {
                text,
                failed: false,
            });
        }
        let ran = self.ran.as_ref().filter(|ran| ran.failed())?;
        Some(JobChip {
            text: format!("Generating {} stopped", ran.name),
            failed: true,
        })
    }
}

impl Workbench {
    /// What the character jobs panel shows now; `None` while it is hidden.
    #[must_use]
    pub fn job_panel_view(&self) -> Option<JobPanelView> {
        self.character_jobs.is_open().then(|| {
            self.character_jobs
                .view(self.clock.now(), SystemTime::now())
        })
    }

    /// The past jobs' own dialog; `None` while it is closed.
    #[must_use]
    pub fn past_jobs_view(&self) -> Option<PastJobsView> {
        self.character_jobs
            .is_past_open()
            .then(|| self.character_jobs.past_view(SystemTime::now()))
    }

    /// The chip in the top bar while the panel is hidden and a run goes or
    /// failed.
    #[must_use]
    pub fn job_chip(&self) -> Option<JobChip> {
        self.character_jobs.chip(self.clock.now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_running_together_count_once_in_the_time_left() {
        let now = Instant::now();
        let units = [
            (
                Unit::Body,
                ImageService::Gemini,
                UnitState::Done {
                    took: Duration::from_secs(120),
                },
            ),
            (
                Unit::Face,
                ImageService::Gemini,
                UnitState::Running {
                    since: now - Duration::from_secs(20),
                },
            ),
            (Unit::MouthSheet, ImageService::OpenAi, UnitState::Waiting),
            (Unit::ClosedEyes, ImageService::OpenAi, UnitState::Waiting),
        ];
        assert_eq!(time_left(&units, now), 50 + 45);
        // The face running late: never less than it usually takes.
        let late = [(
            Unit::Face,
            ImageService::Gemini,
            UnitState::Running {
                since: now - Duration::from_secs(150),
            },
        )];
        assert_eq!(time_left(&late, now), 70);
        assert_eq!(seconds(Duration::from_secs(125)), "2 min 5 s");
        assert_eq!(range((0.0, 1.0)).as_deref(), Some("0 to 1"));
        assert_eq!(range((f64::MIN, f64::MAX)), None);
    }
}
