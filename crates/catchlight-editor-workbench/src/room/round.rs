//! The round card atop the conversation: the newest version an agent saved,
//! with its summary, the review clips written for it in order, a verdict
//! on each, and the agent's questions with their options. A verdict is a
//! short comment of the person's on the clip's own thread, opened on first
//! use over the whole clip; a pick is a reply pointing at the version
//! picked. Both go to the agent with the next Send.

use catchlight_editor_protocol::{
    ClipMoment, Command, ErrorCode, ReviewAuthor, ReviewClipInfo, ReviewPlace, ReviewTarget,
    ReviewThread, SessionId, ThreadId, ThreadStatus,
};

use super::clips::{ClipRef, seconds};
use super::history::WhatChanged;
use crate::panels::review::Reviewer;
use crate::panels::versions::version_name;
use crate::workbench::{Refusal, Workbench};

/// What the person says of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Right,
    NeedsWork,
}

impl Verdict {
    /// The comment a verdict writes, and reads back.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Right => "Right",
            Self::NeedsWork => "Needs work",
        }
    }

    fn of(body: &str) -> Option<Self> {
        [Self::Right, Self::NeedsWork]
            .into_iter()
            .find(|v| body.trim().eq_ignore_ascii_case(v.word()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictButton {
    pub verdict: Verdict,
    pub label: &'static str,
    pub title: String,
    /// The verdict given last.
    pub active: bool,
}

/// One of the round's clips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundClip {
    pub clip: u64,
    /// Its place in the round, from 1.
    pub number: usize,
    pub title: String,
    /// As in "4.00 s".
    pub length_text: String,
    pub verdict: Option<Verdict>,
    pub buttons: [VerdictButton; 2],
    /// It is held in the timeline.
    pub playing: bool,
    /// The title of the clip's own button, which plays it.
    pub play: String,
}

/// One version a question offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionButton {
    pub version: u64,
    /// As in "A · v7 · less bounce".
    pub label: String,
    pub title: String,
    pub picked: bool,
}

/// An agent's comment offering versions to pick from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    pub thread: ThreadId,
    pub comment: u64,
    pub author: String,
    pub body: String,
    pub options: Vec<OptionButton>,
    /// The version the person picked last.
    pub picked: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundCard {
    pub version: u64,
    /// As in "Round · v7 · 3 clips".
    pub heading: String,
    /// Who saved it, as in "Saved by Claude".
    pub by: String,
    pub summary: Option<String>,
    /// What changed since the round before, while there was one.
    pub changed: Option<WhatChanged>,
    pub clips: Vec<RoundClip>,
    /// Said while the round has no clip.
    pub no_clips: Option<&'static str>,
    pub questions: Vec<QuestionView>,
}

/// Why a verdict waits.
pub const NO_SUCH_CLIP: &str = "That clip is not among the review's clips.";

const NO_ROUND_CLIPS: &str = "No clips were written for this round.";

/// Seconds from a review clip's start to its last frame.
fn end_of(info: &ReviewClipInfo) -> f32 {
    info.length.saturating_sub(1) as f32 * info.timestep
}

/// The whole clip, as a verdict's thread is placed.
fn whole(info: &ReviewClipInfo) -> ReviewPlace {
    ReviewPlace {
        moment: Some(ClipMoment {
            clip: info.clip,
            revision: info.revision,
            from: 0.0,
            to: Some(end_of(info)),
        }),
        camera: None,
        spot: None,
        compare: None,
    }
}

/// The clip's own thread: opened by the person over the whole clip.
fn verdict_thread<'a>(
    threads: &'a [ReviewThread],
    info: &ReviewClipInfo,
) -> Option<&'a ReviewThread> {
    let end = end_of(info);
    threads.iter().find(|thread| {
        thread.comments.first().is_some_and(|first| {
            matches!(first.author, ReviewAuthor::Human { .. })
                && first
                    .place
                    .as_ref()
                    .and_then(|p| p.moment)
                    .is_some_and(|m| {
                        m.clip == info.clip
                            && m.from.abs() < 1e-3
                            && m.to.is_some_and(|to| (to - end).abs() < 1e-3)
                    })
        })
    })
}

fn verdict_of(thread: &ReviewThread) -> Option<Verdict> {
    thread
        .comments
        .iter()
        .rev()
        .filter(|c| matches!(c.author, ReviewAuthor::Human { .. }))
        .find_map(|c| Verdict::of(&c.body))
}

fn name_of(author: &ReviewAuthor, reviewer: Option<&Reviewer>) -> String {
    match author {
        ReviewAuthor::Agent { name, .. } => name.clone(),
        ReviewAuthor::Human { name, .. } => name
            .clone()
            .or_else(|| reviewer.map(|r| r.name.clone()))
            .unwrap_or_else(|| "you".to_owned()),
    }
}

impl Workbench {
    /// The card for the newest version an agent saved; `None` before one.
    #[must_use]
    pub fn round_card(&self, session: SessionId) -> Option<RoundCard> {
        let versions = self.versions_of(session);
        let saved = versions
            .versions
            .iter()
            .rev()
            .find(|v| matches!(v.author, ReviewAuthor::Agent { .. }))?;
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        let held = self
            .replica(session)
            .and_then(|r| r.panels.timeline.held.as_ref())
            .map(|h| h.clip.clone());
        let round: Vec<RoundClip> = clips
            .iter()
            .filter(|c| c.version == Some(saved.version))
            .enumerate()
            .map(|(at, info)| {
                let verdict = verdict_thread(&review.threads, info).and_then(verdict_of);
                let button = |v: Verdict| VerdictButton {
                    verdict: v,
                    label: v.word(),
                    title: format!("{} “{}”", v.word(), info.title),
                    active: verdict == Some(v),
                };
                RoundClip {
                    clip: info.clip,
                    number: at + 1,
                    title: info.title.clone(),
                    length_text: seconds(end_of(info)),
                    verdict,
                    buttons: [button(Verdict::Right), button(Verdict::NeedsWork)],
                    playing: held == Some(ClipRef::Review(info.clip)),
                    play: format!("Play “{}”", info.title),
                }
            })
            .collect();
        let named = |version: u64| {
            versions
                .versions
                .iter()
                .find(|v| v.version == version)
                .map_or_else(|| format!("v{version}"), version_name)
        };
        let mut questions = Vec::new();
        for thread in review
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Open)
        {
            for (at, comment) in thread.comments.iter().enumerate() {
                if comment.options.is_empty()
                    || !matches!(comment.author, ReviewAuthor::Agent { .. })
                {
                    continue;
                }
                let picked = thread.comments[at + 1..]
                    .iter()
                    .rev()
                    .filter(|c| matches!(c.author, ReviewAuthor::Human { .. }))
                    .find_map(|c| c.version.filter(|v| comment.options.contains(v)));
                questions.push(QuestionView {
                    thread: thread.thread,
                    comment: comment.comment,
                    author: name_of(&comment.author, self.reviewer()),
                    body: comment.body.clone(),
                    options: comment
                        .options
                        .iter()
                        .enumerate()
                        .map(|(i, &version)| {
                            let letter = char::from(b'A' + (i % 26) as u8);
                            OptionButton {
                                version,
                                label: format!("{letter} · {}", named(version)),
                                title: format!("Pick v{version}"),
                                picked: picked == Some(version),
                            }
                        })
                        .collect(),
                    picked,
                });
            }
        }
        Some(RoundCard {
            version: saved.version,
            heading: format!(
                "Round · v{} · {}",
                saved.version,
                crate::panels::official::plural(round.len(), "clip")
            ),
            by: format!("Saved by {}", name_of(&saved.author, self.reviewer())),
            summary: saved
                .summary
                .clone()
                .or_else(|| saved.label.clone())
                .filter(|s| !s.trim().is_empty()),
            changed: self.what_changed(session, saved.version),
            no_clips: round.is_empty().then_some(NO_ROUND_CLIPS),
            clips: round,
            questions,
        })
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
        let clips = self.review_clips(session);
        let info = clips
            .iter()
            .find(|c| c.clip == clip)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_SUCH_CLIP))?;
        let review = self.review_of(session);
        if let Some(thread) = verdict_thread(&review.threads, info) {
            let thread = thread.thread;
            self.send(Command::ReviewCommentAdd {
                session,
                thread,
                author: self.author(),
                body: verdict.word().to_owned(),
                images: Vec::new(),
                key: None,
                version: None,
                place: None,
                options: Vec::new(),
            })?;
            return Ok(thread);
        }
        let done = self.send(Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author: self.author(),
            body: verdict.word().to_owned(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place: Some(whole(info)),
            options: Vec::new(),
        })?;
        match done.body {
            catchlight_editor_protocol::ResponseBody::ReviewThread { thread } => Ok(thread.thread),
            _ => Err(self.refuse(session, "the host did not answer with a thread")),
        }
    }

    /// Picks `version` of those a question offers: a reply pointing at it.
    pub fn pick_option(
        &mut self,
        session: SessionId,
        thread: ThreadId,
        version: u64,
    ) -> Result<(), Refusal> {
        let offered = self
            .review_of(session)
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .is_some_and(|t| t.comments.iter().any(|c| c.options.contains(&version)));
        if !offered {
            let message = format!("v{version} is not among the options asked about.");
            return Err(self.refuse(session, &message));
        }
        self.send(Command::ReviewCommentAdd {
            session,
            thread,
            author: self.author(),
            body: format!("Pick v{version}"),
            images: Vec::new(),
            key: None,
            version: Some(version),
            place: None,
            options: Vec::new(),
        })
        .map(drop)
    }

    /// Plays one of the round's clips in the timeline from its start.
    pub fn play_round_clip(&mut self, session: SessionId, clip: u64) -> Result<(), Refusal> {
        self.hold_clip(session, ClipRef::Review(clip))?;
        self.play_clip(session)
    }
}
