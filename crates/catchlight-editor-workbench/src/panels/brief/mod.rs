//! The brief: what the person gives a new character, and reads back on a
//! character an agent makes. Outside manual mode it is the whole way a
//! character starts: the drawing or layers and a few words. It is kept
//! with the review in the model's Project, never in the model. Agents read
//! it before they work.

pub mod how;

use std::path::{Path, PathBuf};

use catchlight_editor_protocol::{BriefInfo, Command, ErrorCode, Reply, ResponseBody, SessionId};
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
pub const UNCHANGED: &str = "Nothing changed yet.";

/// The words of a new character's brief, kept while the person is asked
/// where its project goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBrief {
    pub words: String,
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
    /// The brief as the host keeps it, for a character's.
    kept: Option<BriefInfo>,
    /// The character's model has a character job.
    has_job: bool,
    saving: bool,
    error: Option<String>,
    pub(crate) how: how::How,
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
    /// As in "From girl.png".
    pub art: Option<String>,
    /// "Edit brief", or "Write a brief" while there is none.
    pub edit: &'static str,
    /// "How it was made", for a character with a character job.
    pub how: Option<&'static str>,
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
                art: None,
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
            art: brief.art_name.as_ref().map(|name| format!("From {name}")),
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
        if self
            .kept
            .as_ref()
            .is_some_and(|kept| kept.words == self.words.trim())
        {
            return Some(UNCHANGED.to_owned());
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
        BriefView {
            title: if new { "New character" } else { "Brief" },
            subtitle: name,
            intro: if new {
                "Give your agent the art and a few words. It makes the character, and you \
                 review it here."
            } else {
                "What this character is made from. Your agent reads it before it works."
            },
            art,
            words: WordsView {
                heading: "In a few words",
                placeholder: "Shy, lively hair, a soft smile…",
                text: self.words.clone(),
                hint: "Your agent reads these before it works.",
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
    /// words.
    pub fn open_brief(&mut self, session: SessionId) {
        let kept = kept_brief(self.host(), session);
        let has_job = self.host().character_jobs().has(session).unwrap_or(false);
        let how = std::mem::take(&mut self.brief.how);
        *self.brief_panel() = BriefPanel {
            open: true,
            session: Some(session),
            words: kept.as_ref().map_or_else(String::new, |k| k.words.clone()),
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

    /// Starts the new character the brief describes, asking first where its
    /// project goes; or keeps a character's changed brief. `None` while the
    /// person is asked.
    pub fn submit_brief(&mut self) -> Result<Option<JobId>, Refusal> {
        if let Some(why) = self.brief.blocked() {
            return Err(Refusal::new(ErrorCode::BadRequest, why));
        }
        let brief = NewBrief {
            words: self.brief.words.trim().to_owned(),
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
