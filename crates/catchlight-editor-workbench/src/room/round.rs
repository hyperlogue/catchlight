//! The round card atop the conversation: the newest version an agent saved,
//! with its summary, what changed since the round before, the review clips
//! written for it in order, a verdict on each, and the agent's questions
//! with their options. A verdict is a short comment of the person's on the
//! clip's own thread, opened on first use over the whole clip. Choosing an
//! option shows its version against another in Compare, playing the
//! question's clip; Pick then answers with a reply pointing at the version
//! picked. Both go to the agent with the next Send.

use catchlight_editor_protocol::{Command, ErrorCode, ReviewTarget, SessionId, ThreadId};
use catchlight_editor_view::room::round::{self, VerdictWrite};
pub use catchlight_editor_view::room::round::{
    NO_SUCH_CLIP, OptionButton, PickButton, QuestionView, RoundCard, RoundClip, Verdict,
    VerdictButton, VerdictFrom,
};

use super::clips::{ClipRef, Looping};
use super::view::{CompareLayout, Side};
use crate::workbench::{Refusal, Workbench};

/// The round card's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The option on show: its question's comment and its version.
    looking: Option<(u64, u64)>,
    /// The round whose checks show under their line.
    pub(crate) checks_open: Option<u64>,
    /// The round whose detail the person opened or closed, and which.
    detail: Option<(u64, bool)>,
}

impl Workbench {
    /// The version the round card shows: the newest round an agent saved.
    pub(crate) fn round_card_version(&self, session: SessionId) -> Option<u64> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        self.room_facts(&list, &review, &clips)
            .round_card_version()
            .map(|v| v.version)
    }

    /// Opens or closes the round card's summary, changes and checks.
    pub fn show_round_detail(&mut self, session: SessionId, open: bool) {
        let round = self.round_card_version(session);
        if let (Some(round), Some(replica)) = (round, self.replica_mut(session)) {
            replica.panels_mut().round.detail = Some((round, open));
            self.changes.bump();
        }
    }

    /// The card for the newest version an agent saved; `None` before one.
    #[must_use]
    pub fn round_card(&self, session: SessionId) -> Option<RoundCard> {
        let saved = self.round_card_version(session)?;
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        let held = self
            .replica(session)
            .and_then(|r| r.panels.timeline.held.as_ref())
            .and_then(|h| match h.clip {
                ClipRef::Review(clip) => Some(clip),
                ClipRef::Animation(_) => None,
            });
        let round = self.replica(session).map(|r| &r.panels.round);
        round::card(
            &self.room_facts(&list, &review, &clips),
            held,
            round.and_then(|r| r.looking),
            self.what_changed(session, saved),
            self.round_checks(session, saved),
            round.and_then(|r| r.detail),
        )
    }

    /// Says `verdict` of review clip `clip`: a short comment on the clip's
    /// own thread, opened over the whole clip the first time. Unsent until
    /// the person sends.
    pub fn set_verdict(
        &mut self,
        session: SessionId,
        clip: u64,
        verdict: Verdict,
    ) -> Result<ThreadId, Refusal> {
        let list = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        let write = round::verdict_write(&self.room_facts(&list, &review, &clips), clip, verdict)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_SUCH_CLIP))?;
        match write {
            VerdictWrite::Reply { thread, body } => {
                self.send(Command::ReviewCommentAdd {
                    session,
                    thread,
                    author: self.author(),
                    body: body.to_owned(),
                    images: Vec::new(),
                    key: None,
                    version: None,
                    place: None,
                    options: Vec::new(),
                })?;
                Ok(thread)
            }
            VerdictWrite::Open { place, body } => {
                let done = self.send(Command::ReviewThreadAdd {
                    session,
                    target: ReviewTarget::Model,
                    author: self.author(),
                    body: body.to_owned(),
                    pose: Vec::new(),
                    images: Vec::new(),
                    key: None,
                    version: None,
                    place: Some(place),
                    options: Vec::new(),
                })?;
                match done.body {
                    catchlight_editor_protocol::ResponseBody::ReviewThread { thread } => {
                        Ok(thread.thread)
                    }
                    _ => Err(self.refuse(session, "the host did not answer with a thread")),
                }
            }
        }
    }

    /// Picks `version` of those a question offers: a reply pointing at it.
    pub fn pick_option(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        version: u64,
    ) -> Result<(), Refusal> {
        if !round::offered(&self.review_of(session).threads, thread, version) {
            return Err(self.refuse(session, &round::not_offered(version)));
        }
        self.send(Command::ReviewCommentAdd {
            session,
            thread,
            author: self.author(),
            body: round::pick_body(version),
            images: Vec::new(),
            key: None,
            version: Some(version),
            place: None,
            options: Vec::new(),
        })
        .map(drop)
    }

    /// Shows option `version` of the question in comment `comment` against
    /// another of its options in Compare, A and B in the options' order:
    /// the option shown before, else the first other one. The question's
    /// clip plays on both, looping its span, or from its moment.
    pub fn look_at_option(
        &mut self,
        session: SessionId,
        comment: u64,
        version: u64,
    ) -> Result<(), Refusal> {
        let question = round::question(&self.review_of(session).threads, comment)
            .cloned()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, round::ASKS_NOTHING))?;
        let options = &question.options;
        if !options.contains(&version) {
            return Err(self.refuse(session, &round::not_offered(version)));
        }
        let before = self
            .replica(session)
            .and_then(|r| r.panels.round.looking)
            .filter(|&(c, _)| c == comment)
            .map(|(_, v)| v);
        match round::option_sides(options, version, before) {
            Some((a, b, chosen)) => {
                let layout = self
                    .comparing_state(session)
                    .map_or_else(CompareLayout::default, |c| c.layout);
                self.compare(session, Side::Version(a), Side::Version(b), layout)?;
                if let Some(compare) = self.comparing_mut(session) {
                    compare.focus = chosen;
                    compare.flip = chosen;
                }
                self.lay_out_view(session);
            }
            None => drop(self.hold(session, version)?),
        }
        if let Some(replica) = self.replica_mut(session) {
            replica.panels_mut().round.looking = Some((comment, version));
        }
        if let Some(place) = question.place.as_ref().filter(|p| p.moment.is_some()) {
            self.play_place(session, place)?;
            if place.moment.is_some_and(|m| m.to.is_none()) {
                self.set_clip_loop(session, Looping::Whole)?;
                self.play_clip(session)?;
            }
        }
        self.changes.bump();
        Ok(())
    }

    /// Plays one of the round's clips in the timeline from its start.
    pub fn play_round_clip(&mut self, session: SessionId, clip: u64) -> Result<(), Refusal> {
        self.hold_clip(session, ClipRef::Review(clip))?;
        self.play_clip(session)
    }
}
