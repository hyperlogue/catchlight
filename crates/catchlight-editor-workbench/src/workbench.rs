//! [`Workbench`]: the native Editor's state on its UI thread.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use catchlight_editor_protocol::{
    Command, DEFAULT_WEBP_QUALITY, ErrorCode, Event, ExportTextures, NodeId, ReadOnly, Reply,
    ResponseBody, SessionId, SessionInfo,
};
use catchlight_editor_server::{Editor, EditorError, OnLaunch, Subscription};

use crate::changes::Changes;
use crate::clock::Clock;
use crate::host::{Grants, grant_file, timed};
use crate::inbox::{Completion, Inbox, Message, Waker};
use crate::jobs::{Job, JobId, JobKind, Jobs};
use crate::modes::Guarded;
use crate::notices::{Notice, NoticeId, NoticeLevel, Notices};
use crate::prompts::{Answer, AnswerError, Prompt, PromptId, PromptKind, Prompts, Then};
use crate::replica::Replica;

/// Why the host, or the workbench, refused something.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Refusal {
    /// What a caller branches on.
    pub code: ErrorCode,
    /// For a person.
    pub message: String,
}

impl Refusal {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn no_replica(session: SessionId) -> Self {
        Self::new(
            ErrorCode::NoSession,
            format!("session {} is not open in the workbench", session.0),
        )
    }

    pub(crate) fn io(error: &std::io::Error) -> Self {
        Self::new(ErrorCode::Io, error.to_string())
    }
}

impl From<EditorError> for Refusal {
    fn from(error: EditorError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

/// What the host answered a command with.
#[derive(Debug, Clone)]
pub struct Done {
    /// The addressed session's revision after the command.
    pub rev: Option<u64>,
    pub body: ResponseBody,
}

/// One of the host's sessions, as a tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub session: SessionId,
    pub title: String,
    /// The storage key it was opened from or is kept in: an absolute path.
    pub file: Option<String>,
    /// For a session kept in a Project, set only until its edits are saved,
    /// which happens on its own within about a second; for one kept nowhere,
    /// set once it has any edit.
    pub dirty: bool,
    /// Why it takes no edits, when it is not a version on show.
    pub read_only: Option<ReadOnly>,
    /// Why its Project's last save failed; saves are tried again.
    pub save_problem: Option<String>,
    /// What reading an older file changed to open it.
    pub warnings: Vec<String>,
}

impl Tab {
    /// Kept in a `.clp` Project, which saves it as it is edited.
    #[must_use]
    pub fn in_project(&self) -> bool {
        self.file.as_deref().is_some_and(is_project)
    }

    /// Edits that are nowhere but in this editor: a session kept nowhere
    /// that has some, or one whose Project will not take them.
    #[must_use]
    pub fn unsaved(&self) -> bool {
        self.read_only.is_none()
            && (self.save_problem.is_some() || (self.dirty && !self.in_project()))
    }
}

/// Whether a storage key or path names a `.clp` Project.
fn is_project(key: &str) -> bool {
    Path::new(key)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("clp"))
}

/// What a document is called: its own title, unless that is the
/// `untitled-N` a new session is given, then its file's name.
#[must_use]
pub fn document_name(title: &str, file: Option<&str>) -> String {
    let placeholder = title.strip_prefix("untitled").is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    });
    let stem = file
        .and_then(|file| Path::new(file).file_stem())
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.trim().is_empty());
    match stem {
        Some(stem) if placeholder || title.trim().is_empty() => stem,
        _ => title.to_owned(),
    }
}

impl From<SessionInfo> for Tab {
    fn from(info: SessionInfo) -> Self {
        Self {
            session: info.session,
            title: document_name(&info.title, info.file.as_deref()),
            file: info.file,
            dirty: info.dirty,
            read_only: info.read_only,
            save_problem: info.save_problem,
            warnings: info.warnings,
        }
    }
}

/// Host events not yet applied, gathered while the inbox drains.
#[derive(Debug, Default)]
struct Heard {
    models: HashSet<SessionId>,
    sessions: bool,
}

/// The native Editor's state. It lives on the UI thread; every method is
/// called there. See the crate docs for the threads around it.
///
/// [`Self::changes`] moves whenever something a view shows may have
/// changed, so the embedding app knows when to redraw.
pub struct Workbench {
    host: Arc<Editor>,
    grants: Arc<dyn Grants>,
    inbox: Arc<Inbox>,
    _events: Subscription,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) changes: Changes,
    /// The host's sessions, in the order it lists them, without read-only
    /// version views.
    tabs: Vec<Tab>,
    pub(crate) replicas: HashMap<SessionId, Replica>,
    active: Option<SessionId>,
    jobs: Jobs,
    prompts: Prompts,
    notices: Notices,
    /// Sessions whose migration warnings have been shown.
    warned: HashSet<SessionId>,
    /// The `.clm` file each copy made to edit was copied from, which
    /// saving it starts beside.
    copied_from: HashMap<SessionId, String>,
    /// A guarded action the UI runs itself, let through by an answer.
    pub(crate) resumed: Option<Guarded>,
    /// The person at this Editor, as review comments and versions sign them.
    pub(crate) reviewer: Option<crate::panels::review::Reviewer>,
    /// Character jobs, which make sessions rather than working in one.
    pub(crate) character_jobs: crate::panels::character_job::JobPanel,
    pub(crate) brief: crate::panels::brief::BriefPanel,
    /// The command palette is open.
    pub(crate) palette: bool,
    /// The window's tabs and focus mode.
    pub(crate) chosen: crate::modes::workspace::Chosen,
    /// Manual mode and the review room's choices.
    pub(crate) room: crate::room::Room,
    /// The shown mode the dock last followed.
    pub(crate) followed: crate::Mode,
    /// The canvas tool and the grid, the window's as the tabs are.
    pub(crate) tool: crate::Tool,
    pub(crate) grid: bool,
    next_request: u64,
    /// A later launch, or a click on a notification, asked for the window
    /// to come to the front.
    pub(crate) raise: bool,
    /// The person asked to quit, and has not called it off.
    pub(crate) quitting: bool,
}

impl std::fmt::Debug for Workbench {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workbench")
            .field("tabs", &self.tabs)
            .field("active", &self.active)
            .field("jobs", &self.jobs)
            .finish_non_exhaustive()
    }
}

impl Workbench {
    /// Works with `host`, whose storage `grants` widens. `waker` is called
    /// from any thread whenever [`Self::pump`] has something to apply.
    pub fn new(
        host: Arc<Editor>,
        grants: Arc<dyn Grants>,
        clock: Arc<dyn Clock>,
        waker: Waker,
    ) -> Self {
        host.allow_runs();
        let inbox = Arc::new(Inbox::new(waker));
        let heard = inbox.clone();
        // Runs inside `Editor::handle`, on whichever thread sent the command.
        let events = host.subscribe(Box::new(move |event| {
            // A person's presence, this window's own included, shows nothing
            // here; only an agent's is followed.
            if let Event::PresenceChanged { presence, .. } = event
                && presence.agent.is_none()
            {
                return;
            }
            heard.push(Message::Host(event.clone()));
        }));
        let mut workbench = Self {
            host,
            grants,
            inbox,
            _events: events,
            clock,
            changes: Changes::default(),
            tabs: Vec::new(),
            replicas: HashMap::new(),
            active: None,
            jobs: Jobs::default(),
            prompts: Prompts::default(),
            palette: false,
            chosen: crate::modes::workspace::Chosen::default(),
            room: crate::room::Room::default(),
            followed: crate::Mode::Arrange,
            tool: crate::Tool::Select,
            grid: false,
            notices: Notices::default(),
            warned: HashSet::new(),
            copied_from: HashMap::new(),
            resumed: None,
            reviewer: None,
            character_jobs: crate::panels::character_job::JobPanel::default(),
            brief: crate::panels::brief::BriefPanel::default(),
            next_request: 1,
            raise: false,
            quitting: false,
        };
        workbench.refresh_tabs();
        workbench
    }

    /// For the doors that serve agents, which call it on their own threads.
    #[must_use]
    pub const fn host(&self) -> &Arc<Editor> {
        &self.host
    }

    /// What the agents' door calls when a later launch hands over to this
    /// Editor, from the thread serving it.
    #[must_use]
    pub fn on_launch(&self) -> OnLaunch {
        let inbox = self.inbox.clone();
        OnLaunch(Arc::new(move |session| {
            inbox.push(Message::Launched(session));
        }))
    }

    /// Whether a later launch asked for the window to come to the front
    /// since this was last asked.
    pub const fn take_raise(&mut self) -> bool {
        std::mem::replace(&mut self.raise, false)
    }

    fn launched(&mut self, session: Option<SessionId>) {
        if let Some(session) = session
            && let Err(refusal) = self.switch_to(session)
        {
            tracing::debug!(session = session.0, %refusal, "could not show the launched tab");
        }
        self.raise = true;
        self.changes.bump();
    }

    /// Moves whenever something a view shows may have changed.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.changes.get()
    }

    /// Applies what has arrived: other clients' edits and session changes,
    /// and finished jobs. Then publishes any presence that is due. Returns
    /// whether anything changed.
    pub fn pump(&mut self) -> bool {
        let before = self.changes.get();
        let mut heard = Heard::default();
        for message in self.inbox.drain() {
            match message {
                Message::Host(Event::ModelChanged { session, .. }) => {
                    heard.models.insert(session);
                    // A save flips a tab's `dirty` without an edit.
                    heard.sessions = true;
                }
                Message::Host(Event::CastsChanged { .. }) => {
                    self.changes.bump();
                    heard.sessions = true;
                }
                Message::Host(Event::SessionsChanged) => {
                    heard.sessions = true;
                }
                Message::Host(Event::ReviewChanged { session }) => {
                    self.review_changed(session);
                    self.heard_rounds(session);
                    // The brief's budget is kept with the review.
                    self.how_changed(session);
                    self.changes.bump();
                }
                Message::Host(Event::VersionsChanged { session }) => {
                    self.versions_changed(session);
                    self.heard_rounds(session);
                    self.changes.bump();
                }
                Message::Host(Event::CharacterJobChanged { session }) => {
                    self.character_job_changed(session);
                    self.brief_changed(session);
                    self.drawing_changed(session);
                    self.how_changed(session);
                }
                Message::Host(Event::PresenceChanged { session, presence }) => {
                    if let Some(replica) = self.replicas.get_mut(&session) {
                        replica.hear_presence(&presence);
                    }
                }
                Message::Job(id, completion) => {
                    // A completion sees every event that came before it.
                    self.apply(&mut heard);
                    self.jobs.finish(id);
                    self.changes.bump();
                    completion(self);
                }
                Message::Launched(session) => {
                    // The launch opened its session before handing over.
                    self.apply(&mut heard);
                    self.launched(session);
                }
            }
        }
        self.apply(&mut heard);
        for replica in self.replicas.values_mut() {
            replica.hear_frame();
            for shown in replica.version_replicas_mut() {
                shown.hear_frame();
            }
            replica.check_sweep();
        }
        self.start_thumbnails();
        self.post_recording_stops();
        self.publish_due_presence();
        self.poll_review();
        self.follow_clips();
        self.follow_nudge();
        self.follow_spots();
        self.follow_history();
        self.follow_mode();
        self.follow_rounds();
        self.follow_usage();
        self.job_panel_tick();
        self.changes.get() != before
    }

    /// When [`Self::pump`] next has timed work: a presence send coming due,
    /// thumbnails waiting to be decoded, a review to read again while an
    /// agent listens, or a character run's times to move. A running sweep
    /// needs none: the render thread poses it.
    #[must_use]
    pub fn next_wake(&self) -> Option<Instant> {
        self.replicas
            .values()
            .flat_map(|replica| {
                let thumbnails = replica.thumbnails_asked().then(|| self.clock.now());
                [replica.presence.due(), thumbnails]
            })
            .flatten()
            .chain(self.review_wake())
            .chain(self.job_panel_wake())
            .chain(self.alerts_wake())
            .min()
    }

    fn apply(&mut self, heard: &mut Heard) {
        let mut models = std::mem::take(&mut heard.models);
        if std::mem::take(&mut heard.sessions) {
            self.refresh_tabs();
            for replica in self.replicas.values_mut() {
                replica.panels.scene = Default::default();
            }
            // A Project's save flips `dirty` and `save_problem` with no
            // model change: the session list is all that tells of it.
            models.extend(self.replicas.keys().copied());
        }
        for session in models {
            let Some(replica) = self.replicas.get_mut(&session) else {
                continue;
            };
            if let Err(refusal) = replica.install(&self.host) {
                // Closed meanwhile; the session list will say so.
                tracing::debug!(session = session.0, %refusal, "could not install");
            }
        }
    }

    #[must_use]
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    #[must_use]
    pub const fn active(&self) -> Option<SessionId> {
        self.active
    }

    #[must_use]
    pub fn replica(&self, session: SessionId) -> Option<&Replica> {
        self.replicas.get(&session)
    }

    pub fn replica_mut(&mut self, session: SessionId) -> Option<&mut Replica> {
        self.replicas.get_mut(&session)
    }

    #[must_use]
    pub fn active_replica(&self) -> Option<&Replica> {
        self.replica(self.active?)
    }

    pub fn active_replica_mut(&mut self) -> Option<&mut Replica> {
        self.replica_mut(self.active?)
    }

    /// Sends one quick command to the host on this thread and installs what
    /// it changed before returning. A refusal is also posted as a notice.
    pub fn send(&mut self, command: Command) -> Result<Done, Refusal> {
        let session = command.session();
        self.send_quiet(command).inspect_err(|refusal| {
            self.notices
                .post(NoticeLevel::Error, session, refusal.message.clone());
            self.changes.bump();
        })
    }

    /// [`Self::send`] without the notice, for a caller that reports a
    /// refusal its own way.
    pub fn send_quiet(&mut self, command: Command) -> Result<Done, Refusal> {
        let manual = self.manual_note(&command);
        let session = command.session();
        let reply = self.call(command);
        self.pump();
        match reply {
            Reply::Ok { rev, body, .. } => {
                if let (Some(touches), Some(session)) = (manual, session) {
                    self.draft_manual(session, touches);
                }
                Ok(Done { rev, body })
            }
            Reply::Err { code, message, .. } => Err(Refusal::new(code, message)),
            Reply::Event(_) => Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host answered with an event",
            )),
        }
    }

    /// The host's answer, with nothing installed.
    fn call(&mut self, command: Command) -> Reply {
        let id = self.next_request();
        let host = self.host.clone();
        timed(command.tag(), move || {
            host.handle(crate::host::by_person(id, command))
        })
    }

    /// Starts a new, empty session in a new tab and shows it, without asking
    /// about a mesh draft in the active tab, which stays in its tab. The UI
    /// calls [`Self::new_tab`], which asks first.
    pub fn new_session(&mut self) -> Result<SessionId, Refusal> {
        let done = self.send(Command::SessionNew {
            name: None,
            source: None,
        })?;
        let ResponseBody::Session { session, .. } = done.body else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host did not answer with a session",
            ));
        };
        self.show(session)?;
        Ok(session)
    }

    /// Shows the tab, attaching its session first if it is not yet, without
    /// asking about a mesh draft; the UI calls the guarded
    /// [`Self::switch_to`].
    pub(crate) fn show(&mut self, session: SessionId) -> Result<(), Refusal> {
        if !self.tabs.iter().any(|tab| tab.session == session) {
            return Err(Refusal::new(
                ErrorCode::NoSession,
                format!("session {} has no tab", session.0),
            ));
        }
        self.attach(session)?;
        if self.active != Some(session) {
            self.active = Some(session);
            self.changes.bump();
            self.follow_mode();
        }
        Ok(())
    }

    fn attach(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.replicas.contains_key(&session) {
            return Ok(());
        }
        let mut replica = Replica::attach(
            &self.host,
            session,
            self.clock.clone(),
            self.changes.clone(),
        )?;
        if let Reply::Ok {
            body: ResponseBody::Presence {
                presence: Some(presence),
            },
            ..
        } = self.call(Command::PresenceGet { session })
        {
            replica.adopt(presence);
        }
        self.show_view_on(&mut replica);
        self.replicas.insert(session, replica);
        self.review_changed(session);
        if let Some(tab) = self.tabs.iter().find(|tab| tab.session == session)
            && !tab.warnings.is_empty()
            && self.warned.insert(session)
        {
            let text = format!(
                "{} was made by an older version, and opening it changed it: {}",
                tab.title,
                tab.warnings.join("; ")
            );
            self.notices.post(NoticeLevel::Warning, Some(session), text);
        }
        self.changes.bump();
        Ok(())
    }

    /// Re-reads the host's sessions, letting go of what has closed.
    fn refresh_tabs(&mut self) {
        let sessions = match self.call(Command::SessionList) {
            Reply::Ok {
                body: ResponseBody::Sessions { sessions, .. },
                ..
            } => sessions,
            other => {
                tracing::error!(?other, "the host would not list its sessions");
                return;
            }
        };
        let tabs: Vec<Tab> = sessions
            .into_iter()
            .filter(|info| info.viewing.is_none())
            .map(Tab::from)
            .collect();
        if tabs == self.tabs {
            return;
        }
        let was_at = self
            .active
            .and_then(|active| self.tabs.iter().position(|tab| tab.session == active));
        self.tabs = tabs;
        self.changes.bump();

        let open: HashSet<SessionId> = self.tabs.iter().map(|tab| tab.session).collect();
        self.replicas.retain(|session, _| open.contains(session));
        self.warned.retain(|session| open.contains(session));
        self.copied_from.retain(|session, _| open.contains(session));
        self.prompts
            .retain_sessions(|session| open.contains(&session));
        self.character_job_sessions_open(&open);
        if self.active.is_some_and(|active| !open.contains(&active)) {
            self.active = None;
            self.follow_mode();
        }
        if self.active.is_none() && !self.tabs.is_empty() {
            let at = was_at.unwrap_or(0).min(self.tabs.len() - 1);
            let next = self.tabs[at].session;
            if let Err(refusal) = self.show(next) {
                tracing::debug!(session = next.0, %refusal, "could not show the next tab");
            }
        }
    }

    /// Opens a `.clp` Project or a `.clm` model the person handed over,
    /// granting its folder, on a job, then runs `then` with the session it
    /// is shown in. A file already open in a tab is shown instead; then no
    /// job runs, and a Project another program writes asks again whether
    /// to take it over. Unguarded; the UI calls [`Self::open_file`].
    pub(crate) fn open_now(
        &mut self,
        path: &Path,
        then: impl FnOnce(&mut Self, SessionId) + Send + 'static,
    ) -> Result<Option<JobId>, Refusal> {
        let key = self.grant(None, path)?;
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.file.as_deref() == Some(key.as_str()))
        {
            let session = tab.session;
            self.show(session)?;
            self.offer_take_over(session, false);
            then(self, session);
            return Ok(None);
        }
        Ok(Some(self.start_open(key, false, then)))
    }

    /// Opens the Project at `path` to edit here although another program
    /// has it open to write, on a job; tabs here that only read it close.
    /// If both programs go on editing, one of them is refused a save.
    pub fn open_unlocked(&mut self, path: &Path) -> Result<JobId, Refusal> {
        let key = self.grant(None, path)?;
        if !is_project(&key) {
            let refusal = Refusal::new(
                ErrorCode::BadRequest,
                format!("{} is not a .clp project", display_name(&key)),
            );
            self.notify(NoticeLevel::Error, None, refusal.message.clone());
            return Err(refusal);
        }
        Ok(self.start_open(key, true, |_, _| {}))
    }

    /// Opens `key` on a job, then runs `then` with the session shown.
    fn start_open(
        &mut self,
        key: String,
        unlocked: bool,
        then: impl FnOnce(&mut Self, SessionId) + Send + 'static,
    ) -> JobId {
        let label = format!("Opening {}", display_name(&key));
        let id = self.next_request();
        self.spawn_job(
            JobKind::Open,
            label,
            None,
            move |host| {
                host.handle(crate::host::by_person(
                    id,
                    Command::SessionOpen {
                        path: key,
                        unlocked,
                    },
                ))
            },
            move |workbench, reply| {
                if let Some(session) = workbench.opened(reply) {
                    then(workbench, session);
                }
            },
        )
    }

    fn opened(&mut self, reply: Reply) -> Option<SessionId> {
        match reply {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => match self.show(session) {
                Ok(()) => {
                    self.remember_tab(session);
                    self.offer_take_over(session, true);
                    Some(session)
                }
                Err(refusal) => {
                    self.notices
                        .post(NoticeLevel::Error, Some(session), refusal.message);
                    None
                }
            },
            Reply::Err { message, .. } => {
                self.notices.post(NoticeLevel::Error, None, message);
                None
            }
            other => {
                tracing::error!(?other, "an open answered with something else");
                None
            }
        }
    }

    /// Puts the tab's project first among the recent projects, if it is
    /// kept in one.
    fn remember_tab(&mut self, session: SessionId) {
        let Ok(tab) = self.tab(session) else {
            return;
        };
        if let Some(file) = tab.file.clone().filter(|file| is_project(file)) {
            let title = tab.title.clone();
            self.remember_project(&file, &title);
        }
    }

    /// For a Project another program has open to write: says so, when
    /// `tell`, and asks whether to take it over.
    fn offer_take_over(&mut self, session: SessionId, tell: bool) {
        let Ok(tab) = self.tab(session) else {
            return;
        };
        let Some(ReadOnly::OpenElsewhere { holder }) = &tab.read_only else {
            return;
        };
        let (title, holder) = (tab.title.clone(), holder.clone());
        if tell {
            self.notices.post(
                NoticeLevel::Warning,
                Some(session),
                format!(
                    "“{title}” is open in {}, so it is read-only here.",
                    holder_name(&holder)
                ),
            );
        }
        self.prompts.ask(
            PromptKind::OpenElsewhere {
                session,
                title,
                holder,
            },
            Then::Nothing,
        );
        self.changes.bump();
    }

    /// Shows an editable copy of a `.clm` model's read-only tab in its
    /// place, and closes that tab. The copy is kept nowhere until it is
    /// saved.
    pub fn edit_copy(&mut self, session: SessionId) -> Result<SessionId, Refusal> {
        let tab = self.tab(session)?;
        if tab.read_only != Some(ReadOnly::Model) {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                format!("“{}” is not a .clm model shown read-only", tab.title),
            ));
        }
        let origin = tab.file.clone();
        // A model shown read-only never moves from its first revision.
        let if_rev = self.replica(session).map_or(0, Replica::rev);
        let done = self.send(Command::SessionFork {
            session,
            if_rev,
            name: None,
        })?;
        let ResponseBody::SessionFork { session: copy, .. } = done.body else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host did not answer with a session",
            ));
        };
        if let Some(origin) = origin {
            self.copied_from.insert(copy, origin);
        }
        self.show(copy)?;
        self.send(Command::SessionClose {
            session,
            force: false,
        })?;
        Ok(copy)
    }

    /// Makes sure the session's edits are saved: a session kept in a Project
    /// waits on a job for its saves to land, one kept nowhere asks where to
    /// keep it first, and then no job runs yet. A read-only session is
    /// refused. Unguarded; the UI calls [`Self::save`].
    pub(crate) fn save_now(&mut self, session: SessionId) -> Result<Option<JobId>, Refusal> {
        self.save_then(session, Then::Nothing)
    }

    /// Keeps the session in a new `.clp` Project at `path`, granting its
    /// folder, on a job; `.clp` is added to a path with no extension, and
    /// any other extension is refused. From then on it is saved as it is
    /// edited. Unguarded; the UI calls [`Self::save_as`].
    pub(crate) fn save_as_now(
        &mut self,
        session: SessionId,
        path: &Path,
    ) -> Result<JobId, Refusal> {
        self.save_to(session, path, Then::Nothing)
    }

    fn save_then(&mut self, session: SessionId, then: Then) -> Result<Option<JobId>, Refusal> {
        let tab = self.tab(session)?;
        if let Some(why) = &tab.read_only {
            let refusal = Refusal::new(ErrorCode::ReadOnly, read_only_text(&tab.title, why));
            self.notify(NoticeLevel::Warning, Some(session), refusal.message.clone());
            return Err(refusal);
        }
        if !tab.in_project() {
            let title = tab.title.clone();
            self.prompts
                .ask(PromptKind::SaveLocation { session, title }, then);
            self.changes.bump();
            return Ok(None);
        }
        Ok(Some(self.start_save(session, None, then)))
    }

    fn save_to(&mut self, session: SessionId, path: &Path, then: Then) -> Result<JobId, Refusal> {
        self.tab(session)?;
        let path = self.named(Some(session), path, "clp", |name| {
            format!(
                "Save as keeps the model in a .clp project, and “{name}” is not one. \
                 Export Model writes a .clm."
            )
        })?;
        let key = self.grant(Some(session), &path)?;
        Ok(self.start_save(session, Some(key), then))
    }

    /// [`with_extension`], telling a refusal as a notice.
    fn named(
        &mut self,
        session: Option<SessionId>,
        path: &Path,
        extension: &str,
        wrong: impl FnOnce(&str) -> String,
    ) -> Result<std::path::PathBuf, Refusal> {
        with_extension(path, extension, wrong).inspect_err(|refusal| {
            self.notify(NoticeLevel::Error, session, refusal.message.clone());
        })
    }

    /// With a `key`, the session moves to a new Project there; without one,
    /// this waits for its Project to hold every edit, which it would do in
    /// a moment anyway, so only a failure is told.
    fn start_save(&mut self, session: SessionId, key: Option<String>, then: Then) -> JobId {
        let title = self.title_of(session);
        let id = self.next_request();
        let moved = key.is_some();
        self.spawn_job(
            JobKind::Save,
            format!("Saving {title}"),
            Some(session),
            move |host| {
                host.handle(crate::host::by_person(
                    id,
                    Command::Save { session, path: key },
                ))
            },
            move |workbench, reply| workbench.saved(session, &title, moved, reply, then),
        )
    }

    fn saved(&mut self, session: SessionId, title: &str, moved: bool, reply: Reply, then: Then) {
        match reply {
            Reply::Ok {
                body: ResponseBody::Saved { path },
                ..
            } => {
                if moved {
                    self.notices.post(
                        NoticeLevel::Info,
                        Some(session),
                        format!("Saved {}", display_name(&path)),
                    );
                    self.remember_project(&path, title);
                }
                if then == Then::Close {
                    self.close(session).ok();
                }
            }
            Reply::Err { message, .. } => {
                let kept = !moved && self.tab(session).is_ok_and(Tab::in_project);
                if kept && then != Then::Nothing {
                    // Closing or quitting goes ahead only if the person says
                    // to lose what would not save.
                    self.prompts.ask(
                        PromptKind::SaveFailed {
                            session,
                            title: title.to_owned(),
                            problem: message,
                        },
                        then,
                    );
                    self.changes.bump();
                    return;
                }
                self.notices.post(
                    NoticeLevel::Error,
                    Some(session),
                    format!("Could not save {title}: {message}"),
                );
                self.call_off_quit();
            }
            other => tracing::error!(?other, "a save answered with something else"),
        }
    }

    /// Writes the version the person accepted as a `.clm` at `path`, or
    /// the live model when none is accepted. Unguarded; the UI calls
    /// [`Self::export_clm`].
    pub(crate) fn export_clm_now(
        &mut self,
        session: SessionId,
        path: &Path,
    ) -> Result<JobId, Refusal> {
        self.export_now(session, self.accepted_version(session), path)
    }

    /// Writes the saved `version`, or without one the live model, as a
    /// `.clm` at `path`, granting its folder, on a job, its textures as
    /// WebP while [`Self::compress_exports`] is on. `.clm` is added to a
    /// path with no extension, and any other extension is refused. Where
    /// the session is kept does not change. Unguarded; the UI calls
    /// [`Self::export_clm`] or [`Self::export_live_clm`].
    pub(crate) fn export_now(
        &mut self,
        session: SessionId,
        version: Option<u64>,
        path: &Path,
    ) -> Result<JobId, Refusal> {
        let what = match version {
            Some(version) => format!("v{version}"),
            None => self.tab(session)?.title.clone(),
        };
        let path = self.named(Some(session), path, "clm", |name| {
            format!(
                "Export Model writes a .clm model, and “{name}” is not one. \
                 Save as keeps a .clp project."
            )
        })?;
        let key = self.grant(Some(session), &path)?;
        let id = self.next_request();
        let compress = self.compress_exports();
        let command = Command::ExportClm {
            session,
            path: key,
            textures: if compress {
                ExportTextures::Webp {
                    quality: DEFAULT_WEBP_QUALITY,
                }
            } else {
                ExportTextures::Original
            },
            version,
        };
        Ok(self.spawn_job(
            JobKind::ExportModel,
            format!("Exporting {what}"),
            Some(session),
            move |host| host.handle(crate::host::by_person(id, command)),
            move |workbench, reply| match reply {
                Reply::Ok {
                    body: ResponseBody::Saved { path },
                    ..
                } => {
                    let name = display_name(&path);
                    let mut text = match version {
                        Some(version) => format!("Exported v{version} as {name}"),
                        None => format!("Exported {name}"),
                    };
                    if compress {
                        text.push_str(" with compressed textures");
                    }
                    workbench.notify(NoticeLevel::Info, Some(session), text);
                }
                Reply::Err { message, .. } => {
                    workbench.notify(
                        NoticeLevel::Error,
                        Some(session),
                        format!("Could not export {what}: {message}"),
                    );
                }
                other => tracing::error!(?other, "an export answered with something else"),
            },
        ))
    }

    /// Closes the tab's session, first asking what to do with the changes
    /// of one kept nowhere, if it has any, but not about a mesh draft; the
    /// UI calls the guarded [`Self::close`].
    pub(crate) fn close_now(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.ask_unsaved(session, Then::Close)? {
            return Ok(());
        }
        let tab = self.tab(session)?;
        let kept = tab.in_project() && tab.read_only.is_none();
        let title = tab.title.clone();
        match self.send_quiet(Command::SessionClose {
            session,
            force: false,
        }) {
            Ok(_) => Ok(()),
            // Its Project would not take its last edits.
            Err(refusal) if kept && refusal.code != ErrorCode::NoSession => {
                self.prompts.ask(
                    PromptKind::SaveFailed {
                        session,
                        title,
                        problem: refusal.message,
                    },
                    Then::Close,
                );
                self.changes.bump();
                Ok(())
            }
            Err(refusal) => {
                self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
                Err(refusal)
            }
        }
    }

    /// Asks what to do with the changes of a session kept nowhere, if it
    /// has any, and carries on with `then` once they are saved or
    /// discarded. Whether it asked. A session kept in a Project is saved as
    /// it goes, and a read-only one has nothing to lose.
    pub(crate) fn ask_unsaved(&mut self, session: SessionId, then: Then) -> Result<bool, Refusal> {
        let tab = self.tab(session)?;
        let ask = tab.read_only.is_none() && !tab.in_project() && tab.dirty;
        if ask {
            let title = tab.title.clone();
            self.prompts
                .ask(PromptKind::UnsavedChanges { session, title }, then);
            self.changes.bump();
        }
        Ok(ask)
    }

    /// What a quit does for one tab: a session kept in a Project with edits
    /// not yet in it waits for them on a job, and asks to quit anyway if
    /// they will not go; one kept nowhere asks about its changes.
    pub(crate) fn quit_tab(&mut self, session: SessionId) {
        let Ok(tab) = self.tab(session) else {
            return;
        };
        if tab.in_project() && tab.read_only.is_none() && (tab.dirty || tab.save_problem.is_some())
        {
            self.start_save(session, None, Then::Quit);
            return;
        }
        self.ask_unsaved(session, Then::Quit).ok();
    }

    /// Asks the host to undo the session's last edit, at the revision the
    /// replica holds; refused if the session has moved past it. In mesh
    /// mode it steps the draft's own history instead, and the session's is
    /// untouched. During a viewport drag it only cancels the drag, as does
    /// [`Self::redo`].
    pub fn undo(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.cancel_drag(session) {
            return Ok(());
        }
        self.not_viewing(session)?;
        self.not_busy(session)?;
        if let Some(replica) = self.replicas.get_mut(&session)
            && replica.mesh().is_some()
        {
            replica.undo_mesh();
            return Ok(());
        }
        self.stop_recording_for_history(session);
        let if_rev = self.held_rev(session)?;
        self.send(Command::Undo { session, if_rev }).map(drop)
    }

    pub fn redo(&mut self, session: SessionId) -> Result<(), Refusal> {
        if self.cancel_drag(session) {
            return Ok(());
        }
        self.not_viewing(session)?;
        self.not_busy(session)?;
        if let Some(replica) = self.replicas.get_mut(&session)
            && replica.mesh().is_some()
        {
            replica.redo_mesh();
            return Ok(());
        }
        self.stop_recording_for_history(session);
        let if_rev = self.held_rev(session)?;
        self.send(Command::Redo { session, if_rev }).map(drop)
    }

    /// Selects a node, or nothing, and publishes it at once.
    pub fn select(&mut self, session: SessionId, node: Option<NodeId>) -> Result<(), Refusal> {
        self.replicas
            .get_mut(&session)
            .ok_or_else(|| Refusal::no_replica(session))?
            .set_selection(node);
        self.publish_due_presence();
        Ok(())
    }

    fn publish_due_presence(&mut self) {
        let now = self.clock.now();
        let mut due = Vec::new();
        for (&session, replica) in &mut self.replicas {
            if !replica.presence.take_due(now) {
                continue;
            }
            let presence = replica.presence_now();
            if replica.presence.changed(&presence) {
                due.push((session, presence));
            }
        }
        for (session, presence) in due {
            // Presence is a courtesy; a refused publish fails nothing.
            if let Reply::Err { message, .. } =
                self.call(Command::PresenceSet { session, presence })
            {
                tracing::debug!(session = session.0, message, "presence not published");
            }
        }
    }

    /// Runs `work` against the host on a job thread; `done` runs with its
    /// result on the UI thread during a later [`Self::pump`]. A job that
    /// panics, or whose thread cannot start, is reported as a notice
    /// instead.
    pub fn spawn_job<R: Send + 'static>(
        &mut self,
        kind: JobKind,
        label: impl Into<String>,
        session: Option<SessionId>,
        work: impl FnOnce(&Editor) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R) + Send + 'static,
    ) -> JobId {
        self.spawn_job_or(
            kind,
            label,
            session,
            work,
            done,
            move |workbench, failure| {
                workbench.notices.post(NoticeLevel::Error, session, failure);
            },
        )
    }

    /// As [`Self::spawn_job`], but a job that panics or cannot start runs
    /// `failed` with what went wrong, on the UI thread during a later
    /// [`Self::pump`] as `done` would, so its caller can let go of what it
    /// set up for the job.
    pub fn spawn_job_or<R: Send + 'static>(
        &mut self,
        kind: JobKind,
        label: impl Into<String>,
        session: Option<SessionId>,
        work: impl FnOnce(&Editor) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R) + Send + 'static,
        failed: impl FnOnce(&mut Self, String) + Send + 'static,
    ) -> JobId {
        let label = label.into();
        let id = self
            .jobs
            .start(kind, label.clone(), session, self.clock.now());
        self.changes.bump();
        let host = self.host.clone();
        let inbox = self.inbox.clone();
        let failure = Arc::new(Mutex::new(Some(failed)));
        let on_panic = failure.clone();
        let stopped = label.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("workbench: {label}"))
            .spawn(move || {
                let completion: Completion =
                    match std::panic::catch_unwind(AssertUnwindSafe(|| work(&host))) {
                        Ok(result) => Box::new(move |workbench| done(workbench, result)),
                        Err(panic) => {
                            let text = panic_text(&*panic);
                            let failed = take(&on_panic);
                            Box::new(move |workbench: &mut Self| {
                                if let Some(failed) = failed {
                                    failed(
                                        workbench,
                                        format!("{stopped} stopped unexpectedly: {text}"),
                                    );
                                }
                            })
                        }
                    };
                inbox.push(Message::Job(id, completion));
            });
        if let Err(error) = spawned {
            // As a completion, so it runs after the caller has set up what
            // it lets go of.
            let failed = take(&failure);
            let text = format!("{label} could not start: {error}");
            self.inbox.push(Message::Job(
                id,
                Box::new(move |workbench: &mut Self| {
                    if let Some(failed) = failed {
                        failed(workbench, text);
                    }
                }),
            ));
        }
        id
    }

    /// Running, oldest first.
    #[must_use]
    pub fn jobs(&self) -> &[Job] {
        self.jobs.running()
    }

    /// Unanswered, oldest first; a UI shows the first.
    pub fn prompts(&self) -> impl Iterator<Item = &Prompt> {
        self.prompts.pending()
    }

    /// Answers a prompt and carries on with what asked it.
    pub fn answer(&mut self, prompt: PromptId, answer: Answer) -> Result<(), AnswerError> {
        if answer == Answer::Apply
            && let Some(asked) = self.prompts.get(prompt)
            && let Some(session) = asked.kind.session()
            && self
                .replicas
                .get(&session)
                .and_then(Replica::mesh)
                .is_some_and(crate::MeshMode::stale)
        {
            return Err(AnswerError::NotAnAnswer);
        }
        let (asked, then) = self.prompts.take(prompt, &answer)?;
        self.changes.bump();
        if let PromptKind::CharacterLocation { start, .. } = asked.kind {
            if let Answer::Location(path) = answer {
                // A failure is shown in the panel.
                self.start_character(&path, start).ok();
            }
            return Ok(());
        }
        let Some(session) = asked.kind.session() else {
            return Ok(());
        };
        if matches!(answer, Answer::KeepEditing | Answer::Cancel)
            && !matches!(asked.kind, PromptKind::Panel { .. })
        {
            self.call_off_quit();
        }
        if matches!(asked.kind, PromptKind::OpenElsewhere { .. }) {
            if answer == Answer::TakeOver
                && let Some(file) = self.tab(session).ok().and_then(|tab| tab.file.clone())
            {
                self.open_unlocked(Path::new(&file)).ok();
            }
            return Ok(());
        }
        // Closing what would not save loses its last edits.
        let force = matches!(asked.kind, PromptKind::SaveFailed { .. });
        if let PromptKind::MeshDraft { action, .. } = asked.kind {
            self.answer_guard(session, action, &answer);
            return Ok(());
        }
        if let PromptKind::Panel { question, .. } = asked.kind {
            self.carry_on(session, question, answer);
            return Ok(());
        }
        // A failure below is already a notice.
        match answer {
            Answer::Save => {
                if self.save_then(session, then).is_err() {
                    self.call_off_quit();
                }
            }
            Answer::Discard if then == Then::Quit => {}
            Answer::Discard => {
                self.send(Command::SessionClose { session, force }).ok();
            }
            Answer::Location(path) => {
                if self.save_to(session, &path, then).is_err() {
                    self.call_off_quit();
                }
            }
            Answer::KeepEditing
            | Answer::Cancel
            | Answer::Apply
            | Answer::Keep
            | Answer::Replace
            | Answer::TakeOver => {}
        }
        Ok(())
    }

    /// Asks the person a panel's question.
    pub(crate) fn ask(
        &mut self,
        session: SessionId,
        question: crate::panels::Question,
    ) -> PromptId {
        self.changes.bump();
        self.prompts
            .ask(PromptKind::Panel { session, question }, Then::Nothing)
    }

    #[must_use]
    pub fn notices(&self) -> &[Notice] {
        self.notices.shown()
    }

    pub fn dismiss(&mut self, notice: NoticeId) {
        if self.notices.dismiss(notice) {
            self.changes.bump();
        }
    }

    pub fn notify(
        &mut self,
        level: NoticeLevel,
        session: Option<SessionId>,
        text: impl Into<String>,
    ) -> NoticeId {
        self.changes.bump();
        self.notices.post(level, session, text)
    }

    pub(crate) fn prompts_mut(&mut self) -> &mut Prompts {
        self.changes.bump();
        &mut self.prompts
    }

    pub(crate) fn tab(&self, session: SessionId) -> Result<&Tab, Refusal> {
        self.tabs
            .iter()
            .find(|tab| tab.session == session)
            .ok_or_else(|| Refusal::no_replica(session))
    }

    /// The `.clm` file a copy made to edit was copied from.
    pub(crate) fn copied_from(&self, session: SessionId) -> Option<&str> {
        self.copied_from.get(&session).map(String::as_str)
    }

    fn title_of(&self, session: SessionId) -> String {
        self.tab(session).map_or_else(
            |_| format!("session {}", session.0),
            |tab| tab.title.clone(),
        )
    }

    fn held_rev(&self, session: SessionId) -> Result<u64, Refusal> {
        self.replicas
            .get(&session)
            .map(Replica::rev)
            .ok_or_else(|| Refusal::no_replica(session))
    }

    fn grant(&mut self, session: Option<SessionId>, path: &Path) -> Result<String, Refusal> {
        self.granted(path).inspect_err(|refusal| {
            self.notify(NoticeLevel::Error, session, refusal.message.clone());
        })
    }

    /// [`Self::grant`] without the notice, for a caller that shows a
    /// refusal its own way.
    pub(crate) fn granted(&self, path: &Path) -> Result<String, Refusal> {
        grant_file(&*self.grants, path).map_err(|error| Refusal::io(&error))
    }

    const fn next_request(&mut self) -> u64 {
        let id = self.next_request;
        self.next_request += 1;
        id
    }
}

/// `path`, with `extension` added if it has none; another extension is
/// refused with `wrong`'s words.
pub fn with_extension(
    path: &Path,
    extension: &str,
    wrong: impl FnOnce(&str) -> String,
) -> Result<std::path::PathBuf, Refusal> {
    match path.extension() {
        None => Ok(path.with_extension(extension)),
        Some(given) if given.eq_ignore_ascii_case(extension) => Ok(path.to_path_buf()),
        Some(_) => {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            Err(Refusal::new(ErrorCode::BadRequest, wrong(&name)))
        }
    }
}

/// What a holder of a Project's lock calls itself, for a person.
pub const fn holder_name(holder: &str) -> &str {
    if holder.is_empty() {
        "another program"
    } else {
        holder
    }
}

/// Why a read-only session takes no edits, for a person.
fn read_only_text(title: &str, why: &ReadOnly) -> String {
    match why {
        ReadOnly::Model => format!(
            "“{title}” is a .clm model, which opens read-only. Choose Edit a copy to change it."
        ),
        ReadOnly::OpenElsewhere { holder } => format!(
            "“{title}” is open in {}, so it is read-only here.",
            holder_name(holder)
        ),
    }
}

/// A storage key's last segment, for a person.
fn display_name(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

fn take<T>(held: &Mutex<Option<T>>) -> Option<T> {
    held.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// What a panic said, when it said it in words.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no reason given".to_owned())
}
