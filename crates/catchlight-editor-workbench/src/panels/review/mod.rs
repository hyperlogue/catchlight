//! The review panel: threads a person leaves on things in the model for a
//! listening agent. Comments stay unsent until the person sends the review;
//! an agent's replies arrive as the host's review events.
//!
//! The React editor's `review.tsx` and `image-markup.tsx` are the record of
//! what it shows and does.

mod draft;
pub mod markup;
pub(crate) mod view;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{
    BriefInfo, Command, ErrorCode, ParamPose, Reply, ResponseBody, Review, ReviewAuthor,
    ReviewPlace, ReviewTarget, ReviewThread, SessionId, ThreadId, ThreadStatus,
};
use catchlight_editor_server::{Attachments, Payload};

use self::markup::{Bake, Markup, MarkupFrame, MarkupTool, MarkupView};
use super::official::no_session;
use crate::host::timed;
use crate::jobs::{JobId, JobKind};
use crate::notices::NoticeLevel;
use crate::replica::Replica;
use crate::tools::PointerEvent;
use crate::workbench::{Done, Refusal, Workbench};

pub use draft::{
    Attachment, Draft, IMAGE_EXTENSIONS, MAX_COMMENT_IMAGES, NOT_AN_IMAGE, picture, sniff, too_many,
};
pub use view::{
    AgentDot, AgentLine, AgentPhase, AttachmentStrip, AttachmentView, ClipLink, CommentButton,
    CommentRow, ComposerView, Counts, ImageCell, KeptNote, NewComment, ReplyView, ReviewBadge,
    ReviewMarks, ReviewPanel, ReviewStatus, SendButton, TargetChoice, TargetLabel, ThreadCard,
    ThreadTab, VersionChip, clip_links,
};

/// While an agent listens the review is read again this often, so it is
/// seen to stop. From `REVIEW_LISTENING_POLL_MS` in the web's
/// `packages/editor-core/src/session.ts`.
pub const LISTENING_POLL: Duration = Duration::from_secs(4);

/// The request id of commands this panel sends itself; replies are matched
/// by call, not by id.
const REQUEST: u64 = 0;

const MARKUP_UNSAVED: &str = "The marked-up image could not be saved.";

/// Why Send waits: the last send is still on its way.
pub const SENDING: &str = "The review is still being sent.";

/// Rewording a comment not yet sent: keep the new words, or leave it be.
pub const EDIT_SAVE: &str = "Save";
pub const EDIT_CANCEL: &str = "Cancel";

/// The person at this Editor, as the app knows them. Comments and versions
/// they write carry it; without one, every comment from a person reads as
/// theirs.
pub type Reviewer = catchlight_editor_view::room::Viewer;

/// Which comment being written: the new thread's, or a reply on a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DraftAt {
    Composer,
    Reply(ThreadId),
}

/// A comment form just opened, for the panel to bring into view with its
/// field focused; `count` moves each time one opens, the same form again
/// too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reveal {
    pub at: DraftAt,
    pub count: u64,
}

/// A comment image's bytes, fetched from the host on a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageState {
    NotLoaded,
    Loading,
    Ready(Arc<[u8]>),
    Unavailable,
}

/// The review panel's working state on a replica.
#[derive(Debug)]
pub struct State {
    /// The host's review as last read, read again when it changes.
    read: RefCell<Option<Read>>,
    /// Counts the reads, so a view built from the review knows it moved.
    reads: Cell<u64>,
    /// The brief as last read, and whether the model has a character job.
    pub(crate) brief: RefCell<Option<(Option<BriefInfo>, bool)>>,
    pub(crate) tab: ThreadStatus,
    pub(crate) focused: Option<ThreadId>,
    /// What the new comment is aimed at, and its images; `None` while the
    /// composer is closed.
    pub(crate) composing: Option<(ReviewTarget, Draft)>,
    /// Where in a clip the new comment is about, while the composer holds
    /// a place.
    pub(crate) placing: Option<ReviewPlace>,
    /// The reply forms open, in the order opened.
    pub(crate) replies: Vec<(ThreadId, Draft)>,
    pub(crate) marking: Option<Marking>,
    pub(crate) images: HashMap<u64, ImageState>,
    /// The form opened last, to bring into view.
    pub(crate) reveal: Option<Reveal>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            read: RefCell::default(),
            brief: RefCell::default(),
            reads: Cell::new(0),
            tab: ThreadStatus::Open,
            focused: None,
            composing: None,
            placing: None,
            replies: Vec::new(),
            marking: None,
            images: HashMap::new(),
            reveal: None,
        }
    }
}

#[derive(Debug)]
struct Read {
    review: Arc<Review>,
    at: Instant,
}

impl Read {
    fn fresh(&self, now: Instant) -> bool {
        !self.review.agents.iter().any(|a| a.listening) || now < self.at + LISTENING_POLL
    }
}

/// An attachment being marked up.
#[derive(Debug)]
pub(crate) struct Marking {
    pub at: DraftAt,
    pub index: usize,
    pub markup: Markup,
}

impl State {
    pub(crate) fn draft(&self, at: DraftAt) -> Option<&Draft> {
        match at {
            DraftAt::Composer => self.composing.as_ref().map(|(_, draft)| draft),
            DraftAt::Reply(thread) => self
                .replies
                .iter()
                .find(|(t, _)| *t == thread)
                .map(|(_, d)| d),
        }
    }

    fn draft_mut(&mut self, at: DraftAt) -> Option<&mut Draft> {
        match at {
            DraftAt::Composer => self.composing.as_mut().map(|(_, draft)| draft),
            DraftAt::Reply(thread) => self
                .replies
                .iter_mut()
                .find(|(t, _)| *t == thread)
                .map(|(_, d)| d),
        }
    }

    /// `at` just opened: the panel brings it into view.
    pub(crate) fn reveal(&mut self, at: DraftAt) {
        let count = self.reveal.map_or(1, |r| r.count + 1);
        self.reveal = Some(Reveal { at, count });
    }

    /// Closes a comment being written, and its markup.
    fn close(&mut self, at: DraftAt) {
        match at {
            DraftAt::Composer => {
                self.composing = None;
                self.placing = None;
            }
            DraftAt::Reply(thread) => self.replies.retain(|(t, _)| *t != thread),
        }
        if self.marking.as_ref().is_some_and(|m| m.at == at) {
            self.marking = None;
        }
    }
}

pub use catchlight_editor_view::room::is_viewer;
pub(crate) use catchlight_editor_view::room::{agent_spoke_last, is_unsent};

/// A slot's thread counts toward its node, so a tree row shows it.
fn is_about(thread: &ReviewThread, target: &ReviewTarget) -> bool {
    thread.target == *target
        || matches!(
            (target, &thread.target),
            (ReviewTarget::Node { node }, ReviewTarget::Slot { node: of, .. }) if node == of
        )
}

fn not_found(what: &str) -> Refusal {
    Refusal::new(ErrorCode::BadRequest, format!("{what} is not open"))
}

impl Workbench {
    /// Signs what this Editor writes from now on.
    pub fn set_reviewer(&mut self, reviewer: Option<Reviewer>) {
        self.reviewer = reviewer;
        self.changes.bump();
    }

    /// Who signs this Editor's comments and versions.
    #[must_use]
    pub const fn reviewer(&self) -> Option<&Reviewer> {
        self.reviewer.as_ref()
    }

    pub(crate) fn author(&self) -> ReviewAuthor {
        ReviewAuthor::Human {
            id: self.reviewer.as_ref().map(|r| r.id.clone()),
            name: self.reviewer.as_ref().map(|r| r.name.clone()),
        }
    }

    /// Reads the review again, so the replica holds it for the views that
    /// cannot reach the host: the workspace and the rows' marks.
    pub(crate) fn review_changed(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels.review.read.get_mut().take();
            replica.panels.review.brief.get_mut().take();
            replica.panels.timeline.review_changed();
        }
        self.review_of(session);
    }

    /// When a review read while an agent listened is due to be read again.
    pub(crate) fn review_wake(&self) -> Option<Instant> {
        self.tabs()
            .iter()
            .filter_map(|tab| {
                let replica = self.replica(tab.session)?;
                let read = replica.panels.review.read.borrow();
                let read = read.as_ref()?;
                read.review
                    .agents
                    .iter()
                    .any(|a| a.listening)
                    .then_some(read.at + LISTENING_POLL)
            })
            .min()
    }

    /// Forgets reviews due to be read again, so the next view reads them.
    pub(crate) fn poll_review(&mut self) {
        let now = self.clock.now();
        let mut due = Vec::new();
        for tab in self.tabs() {
            if let Some(replica) = self.replica(tab.session)
                && replica
                    .panels
                    .review
                    .read
                    .borrow()
                    .as_ref()
                    .is_some_and(|read| !read.fresh(now))
            {
                due.push(tab.session);
            }
        }
        for session in &due {
            self.review_changed(*session);
        }
        if !due.is_empty() {
            self.changes.bump();
        }
    }

    /// The session's review, read from the host unless the last read is
    /// still good. Empty for a session not open here.
    pub(crate) fn review_of(&self, session: SessionId) -> Arc<Review> {
        let Some(replica) = self.replica(session) else {
            return Arc::default();
        };
        let now = self.clock.now();
        let state = &replica.panels.review;
        if let Some(read) = &*state.read.borrow()
            && read.fresh(now)
        {
            return read.review.clone();
        }
        let host = self.host().clone();
        let reply = timed("review_get", || {
            host.handle(crate::host::by_person(
                REQUEST,
                Command::ReviewGet { session },
            ))
        });
        let review = match reply {
            Reply::Ok {
                body: ResponseBody::Review { review },
                ..
            } => Arc::new(review),
            other => {
                tracing::debug!(?other, "the host would not give the review");
                Arc::default()
            }
        };
        *state.read.borrow_mut() = Some(Read {
            review: review.clone(),
            at: now,
        });
        state.reads.set(state.reads.get() + 1);
        review
    }

    fn thread(&self, session: SessionId, thread: ThreadId) -> Result<ReviewThread, Refusal> {
        self.review_of(session)
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .cloned()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, format!("no thread {}", thread.0)))
    }

    fn review_state(&mut self, session: SessionId) -> Result<&mut State, Refusal> {
        Ok(&mut self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?
            .panels_mut()
            .review)
    }

    /// A command with bytes attached, sent as [`Self::send_quiet`] sends
    /// one, with its payload.
    pub(crate) fn send_with_quiet(
        &mut self,
        command: Command,
        attachments: Attachments,
    ) -> Result<(Done, Option<Payload>), Refusal> {
        let host = self.host().clone();
        let tag = command.tag();
        let (reply, payload) = timed(tag, || {
            host.handle_with(crate::host::by_person(REQUEST, command), attachments)
        });
        self.pump();
        match reply {
            Reply::Ok { rev, body, .. } => Ok((Done { rev, body }, payload)),
            Reply::Err { code, message, .. } => Err(Refusal::new(code, message)),
            Reply::Event(_) => Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host answered with an event",
            )),
        }
    }

    /// Aims the composer at `target`, opening it and showing the review
    /// tab, or closes it with `None`. The images it holds stay when only
    /// the target changes.
    pub fn compose(
        &mut self,
        session: SessionId,
        target: Option<ReviewTarget>,
    ) -> Result<(), Refusal> {
        let state = self.review_state(session)?;
        match target {
            Some(target) => match &mut state.composing {
                Some((aim, _)) => *aim = target,
                None => {
                    state.composing = Some((target, Draft::default()));
                    state.reveal(DraftAt::Composer);
                }
            },
            None => {
                state.close(DraftAt::Composer);
                return Ok(());
            }
        }
        self.show_review_tab(session);
        Ok(())
    }

    /// Opens the composer on the node selected on the view shown, or on the
    /// whole model; in the review room, with a review clip held, at the
    /// playhead.
    pub fn comment_on_selection(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.replica(session).ok_or_else(|| no_session(session))?;
        if !self.manual_mode()
            && self.room.instrument == crate::room::Instrument::Clip
            && self.holds_review_clip(session)
        {
            return self.comment_at_playhead(session);
        }
        let target = self.shown_target(session);
        self.compose(session, Some(target))?;
        self.review_state(session)?.reveal(DraftAt::Composer);
        Ok(())
    }

    /// Shows the open or the resolved threads.
    pub fn set_review_tab(&mut self, session: SessionId, tab: ThreadStatus) -> Result<(), Refusal> {
        self.review_state(session)?.tab = tab;
        Ok(())
    }

    /// Marks a thread as the one being read, showing the review tab and
    /// the thread's tab within it.
    pub fn focus_thread(
        &mut self,
        session: SessionId,
        thread: Option<ThreadId>,
    ) -> Result<(), Refusal> {
        let status = thread.and_then(|thread| {
            self.review_of(session)
                .threads
                .iter()
                .find(|t| t.thread == thread)
                .map(|t| t.status)
        });
        let state = self.review_state(session)?;
        state.focused = thread;
        if let Some(status) = status {
            state.tab = status;
        }
        if thread.is_some() {
            self.show_review_tab(session);
        }
        Ok(())
    }

    /// Aiming the composer or focusing a thread asks for the review tab
    /// (`onAttention` in `review.tsx`).
    fn show_review_tab(&mut self, session: SessionId) {
        if self.replica(session).is_some() {
            self.show_review();
        }
    }

    /// Hands each image to the host for the comment about to be written.
    fn upload(&mut self, session: SessionId, at: DraftAt) -> Result<Vec<u64>, Refusal> {
        let images: Vec<Attachment> = self
            .replica(session)
            .and_then(|r| r.panels.review.draft(at))
            .map_or_default(|d| d.attachments.clone());
        let mut ids = Vec::new();
        for image in images {
            let mut attachments = Attachments::none();
            attachments.insert("image", image.bytes.to_vec());
            let sent = self.send_with_quiet(Command::ReviewImageAdd { session }, attachments);
            match sent {
                Ok((
                    Done {
                        body: ResponseBody::ReviewImage { image },
                        ..
                    },
                    _,
                )) => ids.push(image.image),
                Ok(_) => {
                    return Err(self.refuse(session, "the host did not hold the image"));
                }
                Err(refusal) => {
                    self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
                    return Err(refusal);
                }
            }
        }
        Ok(ids)
    }

    pub(crate) fn refuse(&mut self, session: SessionId, message: &str) -> Refusal {
        self.notify(NoticeLevel::Error, Some(session), message);
        Refusal::new(ErrorCode::BadRequest, message)
    }

    fn empty_comment(
        &mut self,
        session: SessionId,
        at: DraftAt,
        body: &str,
    ) -> Result<(), Refusal> {
        let images = self
            .replica(session)
            .and_then(|r| r.panels.review.draft(at))
            .is_some_and(|d| !d.attachments.is_empty());
        let nudged = at == DraftAt::Composer
            && self
                .replica(session)
                .and_then(|r| r.panels.review.placing.as_ref())
                .is_some_and(|place| place.nudge.is_some());
        if body.trim().is_empty() && !images && !nudged {
            return Err(self.refuse(session, "Write a comment or attach an image."));
        }
        Ok(())
    }

    /// Opens a thread on the composer's target with `body` and its images,
    /// at the pose shown now. The composer closes and the new thread is
    /// focused.
    pub fn submit_comment(&mut self, session: SessionId, body: &str) -> Result<ThreadId, Refusal> {
        let target = self
            .replica(session)
            .and_then(|r| r.panels.review.composing.as_ref())
            .map(|(target, _)| target.clone())
            .ok_or_else(|| not_found("the composer"))?;
        self.empty_comment(session, DraftAt::Composer, body)?;
        let pose = self
            .shown(session)
            .map_or_default(|r| r.presence_now().pose);
        let place = self
            .replica(session)
            .and_then(|r| r.panels.review.placing.clone());
        let version = self.viewing(session).map(|v| v.version.version);
        let images = self.upload(session, DraftAt::Composer)?;
        let done = self.send(Command::ReviewThreadAdd {
            session,
            target,
            author: self.author(),
            body: body.trim().to_owned(),
            pose,
            images,
            key: None,
            version,
            place,
            options: Vec::new(),
        })?;
        let ResponseBody::ReviewThread { thread } = done.body else {
            return Err(self.refuse(session, "the host did not answer with a thread"));
        };
        let spot = thread
            .comments
            .first()
            .and_then(|c| c.place.as_ref())
            .and_then(|place| place.spot.as_ref());
        self.spot_posted(session, spot);
        if thread
            .comments
            .first()
            .and_then(|c| c.place.as_ref())
            .is_some_and(|place| place.nudge.is_some())
            && let Some(shown) = self.shown_mut(session)
        {
            // The thread holds it now.
            shown.drop_nudge();
        }
        let state = self.review_state(session)?;
        state.close(DraftAt::Composer);
        state.focused = Some(thread.thread);
        state.tab = ThreadStatus::Open;
        Ok(thread.thread)
    }

    /// Opens the reply form on a thread.
    pub fn open_reply(&mut self, session: SessionId, thread: ThreadId) -> Result<(), Refusal> {
        let state = self.review_state(session)?;
        if !state.replies.iter().any(|(t, _)| *t == thread) {
            state.replies.push((thread, Draft::default()));
        }
        state.reveal(DraftAt::Reply(thread));
        Ok(())
    }

    pub fn close_reply(&mut self, session: SessionId, thread: ThreadId) -> Result<(), Refusal> {
        self.review_state(session)?.close(DraftAt::Reply(thread));
        Ok(())
    }

    /// Replies on a thread with `body` and the reply form's images; the
    /// form closes.
    pub fn submit_reply(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        body: &str,
    ) -> Result<(), Refusal> {
        let at = DraftAt::Reply(thread);
        if self
            .replica(session)
            .and_then(|r| r.panels.review.draft(at))
            .is_none()
        {
            return Err(not_found("that reply"));
        }
        self.empty_comment(session, at, body)?;
        let images = self.upload(session, at)?;
        self.send(Command::ReviewCommentAdd {
            session,
            thread,
            author: self.author(),
            body: body.trim().to_owned(),
            images,
            key: None,
            version: None,
            place: None,
            options: Vec::new(),
        })?;
        self.review_state(session)?.close(at);
        Ok(())
    }

    /// Resolves a thread, or reopens it.
    pub fn set_thread_status(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        status: ThreadStatus,
    ) -> Result<(), Refusal> {
        self.send(Command::ReviewThreadSet {
            session,
            thread,
            status,
        })
        .map(drop)
    }

    pub fn delete_thread(&mut self, session: SessionId, thread: ThreadId) -> Result<(), Refusal> {
        self.send(Command::ReviewThreadDelete { session, thread })?;
        let state = self.review_state(session)?;
        state.close(DraftAt::Reply(thread));
        if state.focused == Some(thread) {
            state.focused = None;
        }
        Ok(())
    }

    /// Deletes a comment not yet sent; deleting a thread's only comment
    /// deletes the thread.
    pub fn delete_comment(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        comment: u64,
    ) -> Result<(), Refusal> {
        self.send(Command::ReviewCommentDelete {
            session,
            thread,
            comment,
        })
        .map(drop)
    }

    /// Rewords the viewer's own comment not yet sent, such as the draft a
    /// manual edit wrote.
    pub fn edit_comment(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        comment: u64,
        body: &str,
    ) -> Result<(), Refusal> {
        self.send(Command::ReviewCommentEdit {
            session,
            thread,
            comment,
            body: body.trim().to_owned(),
            images: Vec::new(),
        })
        .map(drop)
    }

    /// Sends the new comments to the agent, on a job: first each comment at
    /// a moment of a review clip takes the frame the person saw, each at a
    /// span a review sheet of it, and each with a nudge the nudge beside
    /// the frame it was made on. Refused while a send for the
    /// session is still running.
    pub fn send_review(&mut self, session: SessionId) -> Result<JobId, Refusal> {
        self.review_state(session)?;
        if self.review_sending(session) {
            return Err(Refusal::new(ErrorCode::BadRequest, SENDING));
        }
        let frames = self.frames_to_send(session);
        Ok(self.spawn_job(
            JobKind::ReviewSend,
            "Sending the review",
            Some(session),
            move |host| {
                let problems = crate::room::places::attach_frames(host, session, frames);
                let reply = host.handle(crate::host::by_person(
                    REQUEST,
                    Command::ReviewSubmit { session },
                ));
                (reply, problems)
            },
            move |workbench, (reply, problems)| {
                for problem in problems {
                    workbench.notify(NoticeLevel::Warning, Some(session), problem);
                }
                if let Reply::Err { message, .. } = reply {
                    workbench.notify(NoticeLevel::Error, Some(session), message);
                }
                workbench.review_changed(session);
            },
        ))
    }

    /// A send of the session's review is running.
    pub(crate) fn review_sending(&self, session: SessionId) -> bool {
        self.jobs()
            .iter()
            .any(|job| job.kind == JobKind::ReviewSend && job.session == Some(session))
    }

    /// Focuses a thread and selects what it is about: its node, or its
    /// param. A thread whose target is gone is only focused.
    pub fn locate_thread(&mut self, session: SessionId, thread: ThreadId) -> Result<(), Refusal> {
        let found = self.thread(session, thread)?;
        self.focus_thread(session, Some(thread))?;
        if found.target_missing {
            return Ok(());
        }
        match found.target {
            ReviewTarget::Node { node } | ReviewTarget::Slot { node, .. } => {
                self.select(session, Some(node))
            }
            ReviewTarget::Param { param } => {
                if let Some(replica) = self.replica_mut(session) {
                    replica.select_param(Some(param));
                }
                Ok(())
            }
            ReviewTarget::Model | ReviewTarget::Texture { .. } => Ok(()),
        }
    }

    /// Poses the model as it was when the thread was opened. Posing, never
    /// an edit.
    pub fn restore_thread_pose(
        &mut self,
        session: SessionId,
        thread: ThreadId,
    ) -> Result<(), Refusal> {
        let found = self.thread(session, thread)?;
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        for ParamPose { param, value } in &found.pose {
            replica.set_param(param, *value);
        }
        Ok(())
    }

    /// Attaches images the person picked to a comment being written,
    /// reading them on a job. What is not an image, or does not fit, is a
    /// notice.
    pub fn attach_files(
        &mut self,
        session: SessionId,
        at: DraftAt,
        paths: Vec<PathBuf>,
    ) -> Result<JobId, Refusal> {
        if self
            .replica(session)
            .and_then(|r| r.panels.review.draft(at))
            .is_none()
        {
            return Err(not_found("that comment"));
        }
        Ok(self.spawn_job(
            JobKind::ReviewImages,
            "Reading images",
            Some(session),
            move |_| {
                paths
                    .iter()
                    .map(|path| std::fs::read(path).ok().and_then(Attachment::read))
                    .collect::<Vec<_>>()
            },
            move |workbench, images| workbench.attached(session, at, images),
        ))
    }

    /// Attaches an image's bytes, pasted or captured from the viewport, to a
    /// comment being written.
    pub fn attach_image(
        &mut self,
        session: SessionId,
        at: DraftAt,
        bytes: Vec<u8>,
    ) -> Result<(), Refusal> {
        if self
            .replica(session)
            .and_then(|r| r.panels.review.draft(at))
            .is_none()
        {
            return Err(not_found("that comment"));
        }
        self.attached(session, at, vec![Attachment::read(bytes)]);
        Ok(())
    }

    fn attached(&mut self, session: SessionId, at: DraftAt, images: Vec<Option<Attachment>>) {
        let Some(draft) = self
            .replica_mut(session)
            .and_then(|r| r.panels_mut().review.draft_mut(at))
        else {
            // The comment was sent or cancelled meanwhile.
            return;
        };
        for problem in draft.add(images) {
            self.notify(NoticeLevel::Error, Some(session), problem);
        }
    }

    /// Fetches a comment image's bytes on a job, unless they are here or on
    /// their way. The job, when one starts.
    pub fn load_review_image(&mut self, session: SessionId, image: u64) -> Option<JobId> {
        let state = &mut self.replica_mut(session)?.panels_mut().review;
        if matches!(
            state.images.get(&image),
            Some(ImageState::Loading | ImageState::Ready(_))
        ) {
            return None;
        }
        state.images.insert(image, ImageState::Loading);
        Some(self.spawn_job(
            JobKind::ReviewImages,
            "Reading an image",
            Some(session),
            move |host| {
                let (reply, payload) = host.handle_with(
                    crate::host::by_person(REQUEST, Command::ReviewImageGet { session, image }),
                    Attachments::none(),
                );
                match (reply, payload) {
                    (Reply::Ok { .. }, Some(payload)) => Some(payload.bytes),
                    _ => None,
                }
            },
            move |workbench, bytes| {
                if let Some(replica) = workbench.replica_mut(session) {
                    let state =
                        bytes.map_or(ImageState::Unavailable, |b| ImageState::Ready(b.into()));
                    replica.panels_mut().review.images.insert(image, state);
                }
            },
        ))
    }

    /// Bakes the markup into a new PNG on a job, then puts it in place of
    /// the attachment as [`Self::finish_markup`] does.
    pub fn bake_markup(&mut self, session: SessionId) -> Result<JobId, Refusal> {
        let replica = self
            .replica(session)
            .ok_or_else(|| Refusal::new(ErrorCode::NoSession, "the session is not open"))?;
        let (image, _) = replica.markup().ok_or_else(|| not_found("a markup"))?;
        let bake = replica.markup_bake().ok_or_else(|| not_found("a markup"))?;
        Ok(self.spawn_job(
            JobKind::ReviewImages,
            "Saving the marked-up image",
            Some(session),
            move |_| bake.render(&image.bytes),
            move |workbench, png| match png {
                Some(png) => drop(workbench.finish_markup(session, png)),
                None => drop(workbench.refuse(session, MARKUP_UNSAVED)),
            },
        ))
    }

    /// Replaces the attachment being marked up with the app's baked PNG of
    /// [`Replica::markup_bake`], and closes the markup.
    pub fn finish_markup(&mut self, session: SessionId, png: Vec<u8>) -> Result<(), Refusal> {
        let Some(image) = Attachment::read(png) else {
            return Err(self.refuse(session, MARKUP_UNSAVED));
        };
        let state = self.review_state(session)?;
        let marking = state.marking.take().ok_or_else(|| not_found("a markup"))?;
        if let Some(slot) = state
            .draft_mut(marking.at)
            .and_then(|d| d.attachments.get_mut(marking.index))
        {
            *slot = image;
        }
        Ok(())
    }
}

impl Replica {
    /// The review as last read; empty until the workbench has read it.
    pub(crate) fn review(&self) -> Arc<Review> {
        self.panels
            .review
            .read
            .borrow()
            .as_ref()
            .map_or_default(|read| read.review.clone())
    }

    /// Moves whenever the review is read again.
    pub(crate) const fn review_reads(&self) -> u64 {
        self.panels.review.reads.get()
    }

    /// Takes an image off a comment being written.
    pub fn remove_attachment(&mut self, at: DraftAt, index: usize) -> bool {
        let state = &mut self.panels_mut().review;
        let Some(draft) = state.draft_mut(at) else {
            return false;
        };
        if index >= draft.attachments.len() {
            return false;
        }
        draft.attachments.remove(index);
        if let Some(marking) = &state.marking
            && marking.at == at
        {
            if marking.index == index {
                state.marking = None;
            } else if let Some(marking) = state.marking.as_mut().filter(|m| m.index > index) {
                marking.index -= 1;
            }
        }
        true
    }

    /// Opens an attachment of a comment being written for markup.
    pub fn open_markup(&mut self, at: DraftAt, index: usize) -> bool {
        let state = &mut self.panels_mut().review;
        let Some(size) = state
            .draft(at)
            .and_then(|d| d.attachments.get(index))
            .map(|a| a.size)
        else {
            return false;
        };
        state.marking = Some(Marking {
            at,
            index,
            markup: Markup::new(size),
        });
        true
    }

    /// Closes the markup, keeping the image as it was.
    pub fn cancel_markup(&mut self) {
        self.panels_mut().review.marking = None;
    }

    /// The attachment being marked up, and what to show over it.
    #[must_use]
    pub fn markup(&self) -> Option<(Attachment, MarkupView)> {
        let state = &self.panels.review;
        let marking = state.marking.as_ref()?;
        let image = state.draft(marking.at)?.attachments.get(marking.index)?;
        Some((image.clone(), marking.markup.view()))
    }

    /// What the finished image holds, for the app to draw and hand to
    /// [`Workbench::finish_markup`].
    #[must_use]
    pub fn markup_bake(&self) -> Option<Bake> {
        Some(self.panels.review.marking.as_ref()?.markup.bake())
    }

    fn marking(&mut self, change: impl FnOnce(&mut Markup) -> bool) -> bool {
        let Some(marking) = self.panels.review.marking.as_mut() else {
            return false;
        };
        let changed = change(&mut marking.markup);
        if changed {
            self.changed();
        }
        changed
    }

    pub fn set_markup_tool(&mut self, tool: MarkupTool) -> bool {
        self.marking(|m| {
            m.set_tool(tool);
            true
        })
    }

    pub fn markup_undo(&mut self) -> bool {
        self.marking(Markup::undo)
    }

    /// A press on the markup surface, `frame` being where the image is
    /// shown. Returns whether a mark began.
    pub fn markup_pointer_down(&mut self, frame: &MarkupFrame, event: &PointerEvent) -> bool {
        self.marking(|m| m.press(frame, event))
    }

    pub fn markup_pointer_move(&mut self, frame: &MarkupFrame, event: &PointerEvent) -> bool {
        self.marking(|m| m.drag(frame, event.position))
    }

    /// Returns whether a mark was kept.
    pub fn markup_pointer_up(&mut self) -> bool {
        // A mark dropped as a slip still changes what is shown.
        let kept = self.marking(Markup::release);
        self.changed();
        kept
    }

    pub fn markup_pointer_cancel(&mut self) {
        self.marking(|m| {
            m.cancel_stroke();
            true
        });
    }
}
