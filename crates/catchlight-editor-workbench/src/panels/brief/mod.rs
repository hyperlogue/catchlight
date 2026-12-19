//! The brief: what the person gives a new character, and reads back on a
//! character an agent makes. Outside manual mode it is the whole way a
//! character starts: the drawing or layers, a few words, what the
//! character is for and a budget of paid image requests. It is kept with
//! the review in the model's Project, never in the model. Agents read it
//! before they work, and the host refuses a paid run past its budget until
//! the person raises it here.

pub mod how;

use std::path::{Path, PathBuf};

use catchlight_editor_protocol::{
    BriefInfo, CharacterUse, Command, ErrorCode, Reply, ResponseBody, SessionId,
};
use catchlight_editor_server::Unit;
use catchlight_editor_server::character_job::{DRAWING, LAYERS};

use crate::host::{by_person, timed};
use crate::jobs::{JobId, JobKind};
use crate::panels::character_job::{
    DRAWING_EXTENSIONS, Start, Target, Want, opens_drawing, opens_layers, source_name,
};
use crate::workbench::{Refusal, Workbench};

pub use how::{HowRow, HowUnit, HowView};

pub const NOT_ART: &str = "A brief's art is one drawing (PNG, JPG or WebP), a See-through PSD or a folder of layers \
     with info.json or layers.json.";
pub const NO_ART: &str = "Drop a drawing or layers first.";
pub const NO_BUDGET: &str = "Set a budget. At 0 your agent asks you before any paid image request.";
pub const NOT_A_BUDGET: &str = "A budget is a whole number of paid image requests, 0 or more.";
pub const UNCHANGED: &str = "Nothing changed yet.";

/// The words, use and budget of a new character's brief, kept while the
/// person is asked where its project goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBrief {
    pub words: String,
    pub purpose: Option<CharacterUse>,
    pub budget: u32,
}

impl NewBrief {
    /// Sets this brief on `session`, handing over the art its job holds
    /// as `target`.
    pub(crate) fn command(&self, session: SessionId, target: &Target) -> Command {
        Command::BriefSet {
            session,
            art: Some(match target {
                Target::Layers => LAYERS.to_owned(),
                Target::File(key) => key.clone(),
            }),
            art_version: None,
            words: Some(self.words.clone()),
            purpose: self.purpose,
            budget: Some(self.budget),
        }
    }
}

/// A new character's art as dropped or chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Art {
    target: Target,
    paths: Vec<PathBuf>,
    name: String,
}

/// The brief panel's state: a new character's brief, or the brief kept
/// on a character's model.
#[derive(Debug, Default)]
pub struct BriefPanel {
    open: bool,
    /// The character whose brief shows; `None` while it is a new one's.
    session: Option<SessionId>,
    art: Option<Art>,
    words: String,
    purpose: Option<CharacterUse>,
    budget: String,
    /// The brief as the host keeps it, for a character's.
    kept: Option<BriefInfo>,
    /// The character's model has a character job.
    has_job: bool,
    saving: bool,
    error: Option<String>,
    pub(crate) how: how::How,
}

/// One of the uses a character may be for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UseChoice {
    pub purpose: CharacterUse,
    pub label: &'static str,
    pub chosen: bool,
}

/// A button that opens a file dialog; what is chosen goes to
/// [`Workbench::set_brief_art`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChooseArt {
    pub label: &'static str,
    /// The file dialog's title.
    pub dialog: &'static str,
    pub want: Want,
}

/// The brief's art: dropped or chosen for a new character, only read for
/// a kept one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtView {
    pub heading: &'static str,
    /// The file or folder given, while one is.
    pub given: Option<String>,
    /// "Drawing" or "Layers".
    pub kind: Option<&'static str>,
    /// Where a new character's art is dropped; `None` once it is kept.
    pub drop: Option<DropZone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropZone {
    pub title: &'static str,
    pub text: &'static str,
    pub choose: [ChooseArt; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordsView {
    pub heading: &'static str,
    pub placeholder: &'static str,
    pub text: String,
    pub hint: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetView {
    pub heading: &'static str,
    pub placeholder: &'static str,
    pub text: String,
    pub hint: String,
    /// What the kept budget has spent and leaves.
    pub spent: Option<String>,
    /// Nothing of a kept budget is left.
    pub spent_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefButton {
    pub label: &'static str,
    pub enabled: bool,
    /// Why it is off.
    pub reason: Option<String>,
}

/// What the brief panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefView {
    pub title: &'static str,
    /// The character's name, for a kept brief.
    pub subtitle: Option<String>,
    pub intro: &'static str,
    pub art: ArtView,
    pub words: WordsView,
    pub uses_heading: &'static str,
    pub uses: Vec<UseChoice>,
    pub budget: BudgetView,
    /// Start a new character, or save a kept brief.
    pub submit: BriefButton,
    /// "How it was made", for a character with a character job.
    pub how: Option<&'static str>,
    pub close: &'static str,
    pub error: Option<String>,
}

/// The brief as the review room shows it, above the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefLine {
    /// Its words, or that there are none.
    pub words: String,
    /// As in "For streaming".
    pub purpose: Option<String>,
    /// As in "From girl.png".
    pub art: Option<String>,
    /// As in "Budget 5 paid image requests · 2 left".
    pub budget: String,
    pub spent_out: bool,
    /// "Edit brief", or "Write a brief" while there is none.
    pub edit: &'static str,
    /// "How it was made", for a character with a character job.
    pub how: Option<&'static str>,
}

#[must_use]
pub const fn use_label(purpose: CharacterUse) -> &'static str {
    match purpose {
        CharacterUse::Streaming => "Streaming",
        CharacterUse::Game => "Game",
        CharacterUse::Video => "Video",
        CharacterUse::Other => "Other",
    }
}

const fn use_words(purpose: CharacterUse) -> &'static str {
    match purpose {
        CharacterUse::Streaming => "streaming",
        CharacterUse::Game => "a game",
        CharacterUse::Video => "video",
        CharacterUse::Other => "something the words say",
    }
}

/// "1 paid image request", "5 paid image requests".
#[must_use]
pub fn requests(count: u32) -> String {
    if count == 1 {
        "1 paid image request".to_owned()
    } else {
        format!("{count} paid image requests")
    }
}

/// The paid requests a whole character asks for: every unit from a
/// drawing; from layers, only the pictures.
fn whole(target: Option<&Target>) -> usize {
    let layered = |unit: &Unit| matches!(unit, Unit::Body | Unit::Face);
    match target {
        Some(Target::Layers) => Unit::ALL.iter().filter(|u| !layered(u)).count(),
        _ => Unit::ALL.len(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Reads the brief kept on `session`; `None` when it has none or cannot be
/// read.
pub(crate) fn kept_brief(
    host: &catchlight_editor_server::Editor,
    session: SessionId,
) -> Option<BriefInfo> {
    let reply = timed("brief_get", || {
        host.handle(by_person(0, Command::BriefGet { session }))
    });
    match reply {
        Reply::Ok {
            body: ResponseBody::Brief { brief },
            ..
        } => brief,
        other => {
            tracing::debug!(?other, "the host would not give the brief");
            None
        }
    }
}

impl BriefLine {
    pub(crate) fn of(brief: Option<&BriefInfo>, has_job: bool) -> Option<Self> {
        if brief.is_none() && !has_job {
            return None;
        }
        let how = has_job.then_some("How it was made");
        let Some(brief) = brief else {
            return Some(Self {
                words: "No brief yet".to_owned(),
                purpose: None,
                art: None,
                budget: "No budget: paid image requests are not held back".to_owned(),
                spent_out: false,
                edit: "Write a brief",
                how,
            });
        };
        Some(Self {
            words: if brief.words.is_empty() {
                "No words yet".to_owned()
            } else {
                brief.words.clone()
            },
            purpose: brief
                .purpose
                .map(|purpose| format!("For {}", use_words(purpose))),
            art: brief.art_name.as_ref().map(|name| format!("From {name}")),
            budget: format!("Budget {} · {} left", requests(brief.budget), brief.left()),
            spent_out: brief.left() == 0,
            edit: "Edit brief",
            how,
        })
    }
}

impl BriefPanel {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The character whose brief shows; `None` for a new one.
    #[must_use]
    pub const fn session(&self) -> Option<SessionId> {
        self.session
    }

    fn budget(&self) -> Result<u32, &'static str> {
        let text = self.budget.trim();
        if text.is_empty() {
            return Err(NO_BUDGET);
        }
        text.parse().map_err(|_| NOT_A_BUDGET)
    }

    fn words_too_long(&self) -> Option<String> {
        (self.words.trim().len() > BriefInfo::MAX_WORDS).then(|| {
            format!(
                "Keep it to a few words: at most {} characters.",
                BriefInfo::MAX_WORDS
            )
        })
    }

    /// Why the brief cannot be started or saved now.
    fn blocked(&self) -> Option<String> {
        if self.saving {
            return Some("Saving the brief…".to_owned());
        }
        if self.session.is_none() && self.art.is_none() {
            return Some(NO_ART.to_owned());
        }
        if let Some(why) = self.words_too_long() {
            return Some(why);
        }
        let budget = match self.budget() {
            Ok(budget) => budget,
            Err(why) => return Some(why.to_owned()),
        };
        if let Some(kept) = &self.kept {
            let same = kept.words == self.words.trim()
                && kept.purpose == self.purpose
                && kept.budget == budget;
            if same {
                return Some(UNCHANGED.to_owned());
            }
        }
        None
    }

    fn view(&self, name: Option<String>) -> BriefView {
        let new = self.session.is_none();
        let target = self.art.as_ref().map(|art| &art.target);
        let kind = |target: &Target| match target {
            Target::Layers => "Layers",
            Target::File(_) => "Drawing",
        };
        let art = if new {
            ArtView {
                heading: "Art",
                given: self.art.as_ref().map(|art| art.name.clone()),
                kind: target.map(kind),
                drop: Some(DropZone {
                    title: "Drop a drawing or layers here",
                    text: "One drawing (PNG, JPG or WebP), a See-through PSD, or a folder \
                           of layers with See-through's info.json or a layers.json.",
                    choose: [
                        ChooseArt {
                            label: "Choose a drawing…",
                            dialog: "Choose the character's drawing",
                            want: Want::File(&DRAWING_EXTENSIONS),
                        },
                        ChooseArt {
                            label: "Choose layers…",
                            dialog: "Choose a folder of layers",
                            want: Want::Folder,
                        },
                    ],
                }),
            }
        } else {
            let art = self.kept.as_ref().and_then(|kept| kept.art.as_ref());
            ArtView {
                heading: "Art",
                given: self
                    .kept
                    .as_ref()
                    .and_then(|kept| kept.art_name.clone())
                    .or_else(|| art.map(|art| art.key.clone())),
                kind: art.map(|art| {
                    if art.key == DRAWING {
                        "Drawing"
                    } else {
                        "Layers"
                    }
                }),
                drop: None,
            }
        };
        let blocked = self.blocked();
        let budget_hint = if new {
            format!(
                "Paid image requests your agent may make for this character: a whole one \
                 takes {} from a drawing, {} from layers. At 0 it asks you before any.",
                whole(None),
                whole(Some(&Target::Layers))
            )
        } else {
            "Raise it to let your agent ask for more paid images; it asks you before it \
             goes past it."
                .to_owned()
        };
        BriefView {
            title: if new { "New character" } else { "Brief" },
            subtitle: name,
            intro: if new {
                "Give your agent the art and a few words. It makes the character, and you \
                 review it here."
            } else {
                "What this character is made from and for. Your agent reads it before it works."
            },
            art,
            words: WordsView {
                heading: "In a few words",
                placeholder: "Shy, lively hair, a soft smile…",
                text: self.words.clone(),
                hint: "Your agent reads these before it works.",
            },
            uses_heading: "For",
            uses: CharacterUse::ALL
                .into_iter()
                .map(|purpose| UseChoice {
                    purpose,
                    label: use_label(purpose),
                    chosen: self.purpose == Some(purpose),
                })
                .collect(),
            budget: BudgetView {
                heading: "Budget",
                placeholder: "Paid image requests, such as 5",
                text: self.budget.clone(),
                hint: budget_hint,
                spent: self
                    .kept
                    .as_ref()
                    .map(|kept| format!("{} spent, {} left", kept.spent, kept.left())),
                spent_out: self.kept.as_ref().is_some_and(|kept| kept.left() == 0),
            },
            submit: BriefButton {
                label: if new { "Start" } else { "Save brief" },
                enabled: blocked.is_none(),
                reason: blocked,
            },
            how: (!new && self.has_job).then_some("How it was made"),
            close: "Close",
            error: self.error.clone(),
        }
    }
}

impl Workbench {
    fn brief_panel(&mut self) -> &mut BriefPanel {
        self.changes.bump();
        &mut self.brief
    }

    #[must_use]
    pub const fn brief(&self) -> &BriefPanel {
        &self.brief
    }

    /// Opens an empty brief for a new character, as the File menu, the
    /// welcome card and the palette do outside manual mode.
    pub fn open_new_brief(&mut self) {
        let how = std::mem::take(&mut self.brief.how);
        *self.brief_panel() = BriefPanel {
            open: true,
            how,
            ..BriefPanel::default()
        };
    }

    /// Opens a new character's brief on the drawing or layers among
    /// `paths`, as a drop does outside manual mode.
    pub fn open_new_brief_with(&mut self, paths: Vec<PathBuf>) -> Result<(), Refusal> {
        self.open_new_brief();
        self.set_brief_art(paths)
    }

    /// Opens the brief kept on `session`'s model, to read it or change its
    /// words, use and budget.
    pub fn open_brief(&mut self, session: SessionId) {
        let kept = kept_brief(self.host(), session);
        let has_job = self.host().character_jobs().has(session).unwrap_or(false);
        let how = std::mem::take(&mut self.brief.how);
        *self.brief_panel() = BriefPanel {
            open: true,
            session: Some(session),
            words: kept.as_ref().map_or_else(String::new, |k| k.words.clone()),
            purpose: kept.as_ref().and_then(|k| k.purpose),
            budget: kept
                .as_ref()
                .map_or_else(String::new, |k| k.budget.to_string()),
            kept,
            has_job,
            how,
            ..BriefPanel::default()
        };
    }

    pub fn close_brief(&mut self) {
        if self.brief.open {
            let panel = self.brief_panel();
            panel.open = false;
            panel.error = None;
        }
    }

    /// Takes a new character's drawing or layers, from a drop or a file
    /// dialog.
    pub fn set_brief_art(&mut self, paths: Vec<PathBuf>) -> Result<(), Refusal> {
        if self.brief.session.is_some() {
            let why = "A kept brief's art is the character job's; drop new art in Manual mode.";
            self.brief_panel().error = Some(why.to_owned());
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let art = if let Some(drawing) = opens_drawing(&paths) {
            Art {
                target: Target::File(DRAWING.to_owned()),
                name: file_name(drawing),
                paths: vec![drawing.to_path_buf()],
            }
        } else if opens_layers(&paths) {
            Art {
                target: Target::Layers,
                name: source_name(&paths),
                paths,
            }
        } else {
            self.brief_panel().error = Some(NOT_ART.to_owned());
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_ART));
        };
        let panel = self.brief_panel();
        panel.art = Some(art);
        panel.error = None;
        Ok(())
    }

    /// Takes files dropped anywhere while the brief shows.
    pub fn drop_on_brief(&mut self, paths: Vec<PathBuf>) {
        // The refusal is shown in the panel.
        self.set_brief_art(paths).ok();
    }

    pub fn set_brief_words(&mut self, text: &str) {
        if self.brief.words != text {
            text.clone_into(&mut self.brief_panel().words);
        }
    }

    pub fn choose_brief_use(&mut self, purpose: CharacterUse) {
        self.brief_panel().purpose = Some(purpose);
    }

    pub fn set_brief_budget(&mut self, text: &str) {
        if self.brief.budget != text {
            text.clone_into(&mut self.brief_panel().budget);
        }
    }

    /// Starts the new character the brief describes, asking first where its
    /// project goes; or keeps a character's changed brief. `None` while the
    /// person is asked.
    pub fn submit_brief(&mut self) -> Result<Option<JobId>, Refusal> {
        if let Some(why) = self.brief.blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let budget = self.brief.budget().unwrap_or_default();
        let brief = NewBrief {
            words: self.brief.words.trim().to_owned(),
            purpose: self.brief.purpose,
            budget,
        };
        let Some(session) = self.brief.session else {
            let Some(art) = self.brief.art.clone() else {
                return Err(Refusal::new(ErrorCode::BadRequest, NO_ART));
            };
            self.ask_character_location(Start::Files {
                target: art.target,
                paths: art.paths,
                brief: Some(brief),
            });
            return Ok(None);
        };
        let panel = self.brief_panel();
        panel.saving = true;
        panel.error = None;
        let command = Command::BriefSet {
            session,
            art: None,
            art_version: None,
            words: Some(brief.words),
            purpose: brief.purpose,
            budget: Some(brief.budget),
        };
        Ok(Some(self.spawn_job_or(
            JobKind::Brief,
            "Saving the brief",
            Some(session),
            move |host| match host.handle(by_person(0, command)) {
                Reply::Ok {
                    body: ResponseBody::Brief { brief },
                    ..
                } => Ok(brief),
                Reply::Err { message, .. } => Err(message),
                other => Err(format!("the host answered {other:?}")),
            },
            move |workbench, saved| {
                let panel = workbench.brief_panel();
                panel.saving = false;
                match saved {
                    Ok(_) if panel.session == Some(session) => panel.open = false,
                    Ok(_) => {}
                    Err(error) => panel.error = Some(error),
                }
                workbench.review_changed(session);
            },
            move |workbench, failure| {
                let panel = workbench.brief_panel();
                panel.saving = false;
                panel.error = Some(failure);
            },
        )))
    }

    /// A new character the brief started is made: the brief has done its
    /// part.
    pub(crate) fn brief_started(&mut self) {
        if self.brief.open && self.brief.session.is_none() {
            self.close_brief();
        }
    }

    /// Making the new character the brief describes failed.
    pub(crate) fn brief_failed(&mut self, error: &str) {
        if self.brief.open && self.brief.session.is_none() {
            self.brief_panel().error = Some(error.to_owned());
        }
    }

    /// The brief panel, while it is open.
    #[must_use]
    pub fn brief_view(&self) -> Option<BriefView> {
        let panel = &self.brief;
        if !panel.open {
            return None;
        }
        let name = panel
            .session
            .and_then(|session| self.tab(session).ok())
            .map(|tab| tab.title.clone());
        Some(panel.view(name))
    }

    /// The brief kept on `session`'s model, and whether the model has a
    /// character job, read again once either changes.
    pub(crate) fn brief_of(&self, session: SessionId) -> (Option<BriefInfo>, bool) {
        let Some(replica) = self.replica(session) else {
            return (None, false);
        };
        let cache = &replica.panels.review.brief;
        if let Some(read) = &*cache.borrow() {
            return read.clone();
        }
        let has_job = timed("character_job_has", || {
            self.host().character_jobs().has(session).unwrap_or(false)
        });
        let read = (kept_brief(self.host(), session), has_job);
        *cache.borrow_mut() = Some(read.clone());
        read
    }

    /// A character job started or ended on `session`'s model.
    pub(crate) fn brief_changed(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels.review.brief.get_mut().take();
        }
    }

    /// The brief of `session`'s model as the review room shows it; `None`
    /// for a model with neither a brief nor a character job.
    #[must_use]
    pub fn brief_line(&self, session: SessionId) -> Option<BriefLine> {
        let (brief, has_job) = self.brief_of(session);
        BriefLine::of(brief.as_ref(), has_job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_character_asks_for_every_unit_from_a_drawing_and_the_pictures_from_layers() {
        assert_eq!(whole(Some(&Target::File(DRAWING.to_owned()))), 5);
        assert_eq!(whole(Some(&Target::Layers)), 3);
    }
}
