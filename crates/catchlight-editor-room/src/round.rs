//! The round card atop the conversation: the newest version an agent saved,
//! with its summary, what changed since the round before, the review clips
//! written for it in order, a verdict on each, and the agent's questions
//! with their options. A verdict is a short comment of the person's on the
//! clip's own thread, opened on first use over the whole clip. Choosing an
//! option shows its version against another in Compare, playing the
//! question's clip; Pick then answers with a reply pointing at the version
//! picked. Both go to the agent with the next Send.

use catchlight_editor_protocol::{
    ClipMoment, Review, ReviewAuthor, ReviewClipInfo, ReviewComment, ReviewPlace, ReviewThread,
    ThreadId, ThreadStatus,
};
use serde::{Deserialize, Serialize};

use super::changes::WhatChanged;
use super::checks::RoundChecks;
use super::clips::end_of;
use super::view::Which;
use super::{Facts, name_of, plural, seconds, span_text};

/// What the person says of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// Where a clip's verdict comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictFrom {
    /// The person pressed Right or Needs work.
    Hand,
    /// The person's threads on the clip: one still open, or all resolved.
    Threads,
    /// The person accepted the round's version.
    Accepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerdictButton {
    pub verdict: Verdict,
    pub label: &'static str,
    pub title: String,
    /// The verdict given last.
    pub active: bool,
}

/// One of the round's clips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundClip {
    pub clip: u64,
    /// Its place in the round, from 1.
    pub number: usize,
    pub title: String,
    /// As in "4.00 s".
    pub length_text: String,
    pub verdict: Option<Verdict>,
    pub from: Option<VerdictFrom>,
    /// Why it shows that verdict, as in "Set by hand" or "Your comment on
    /// it is open".
    pub why: Option<&'static str>,
    pub buttons: [VerdictButton; 2],
    /// It is held in the timeline.
    pub playing: bool,
    /// The title of the clip's own button, which plays it.
    pub play: String,
}

/// One version a question offers. Choosing it shows it in Compare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionButton {
    pub version: u64,
    /// As in "A · v7 · less bounce".
    pub label: String,
    pub title: String,
    /// It shows in Compare now.
    pub looking: bool,
    pub picked: bool,
    /// Ticked: the option on show, else the one picked last, so a choice
    /// is ticked before Pick answers with it.
    pub ticked: bool,
}

/// The button that answers a question with the option on show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickButton {
    /// As in "Pick B · v8"; "Pick" before an option is chosen.
    pub label: String,
    pub title: &'static str,
    /// What it picks; `None` until an option is chosen, and once that
    /// one is picked.
    pub version: Option<u64>,
}

/// An agent's comment offering versions to pick from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestionView {
    pub thread: ThreadId,
    pub comment: u64,
    pub author: String,
    pub body: String,
    pub options: Vec<OptionButton>,
    /// As in "Each option plays “Hair in motion” 1.20–1.80 s".
    pub plays: Option<String>,
    pub pick: PickButton,
    /// The version the person picked last.
    pub picked: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundCard {
    pub version: u64,
    /// As in "Round · v7 · 3 clips".
    pub heading: String,
    /// Who saved it, as in "Saved by Claude".
    pub by: String,
    /// "Accepted" when the person accepted this round's version, as in
    /// "Accepted v8 · Calmer fringe" when another.
    pub accepted: Option<String>,
    pub summary: Option<String>,
    /// What changed since the round before, while there was one.
    pub changed: Option<WhatChanged>,
    pub clips: Vec<RoundClip>,
    /// Said while the round has no clip.
    pub no_clips: Option<&'static str>,
    pub questions: Vec<QuestionView>,
    /// What the agent's checks found, once it ran them for this version.
    pub checks: Option<RoundChecks>,
    /// The summary, what changed and the checks show. Closed by default
    /// once the person has opened the round, so their threads stay in
    /// view below it.
    pub detail: bool,
    /// "Show details" or "Hide details".
    pub detail_toggle: &'static str,
}

/// Why a verdict waits.
pub const NO_SUCH_CLIP: &str = "That clip is not among the review's clips.";

/// Why looking at an option waits.
pub const ASKS_NOTHING: &str = "That comment asks nothing.";

const NO_ROUND_CLIPS: &str = "No clips were written for this round.";

/// The whole clip, as a verdict's thread is placed.
#[must_use]
pub fn whole(info: &ReviewClipInfo) -> ReviewPlace {
    ReviewPlace {
        moment: Some(ClipMoment {
            clip: info.clip,
            revision: info.revision,
            from: 0.0,
            to: Some(end_of(info)),
        }),
        camera: None,
        spot: None,
        parts: Vec::new(),
        compare: None,
        nudge: None,
    }
}

/// The clip's own thread: opened by the person over the whole clip.
#[must_use]
pub fn verdict_thread<'a>(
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

/// The verdict the person's threads on the clip give, other than its own
/// thread: Needs work while one is open, Right once all are resolved; else
/// Right when the person accepted the round's version.
fn from_threads(
    threads: &[ReviewThread],
    info: &ReviewClipInfo,
    own: Option<ThreadId>,
    accepted: bool,
) -> Option<(Verdict, VerdictFrom)> {
    let on_clip = |thread: &&ReviewThread| {
        Some(thread.thread) != own
            && thread
                .comments
                .iter()
                .any(|c| matches!(c.author, ReviewAuthor::Human { .. }))
            && thread.comments.iter().any(|c| {
                c.place
                    .as_ref()
                    .and_then(|p| p.moment)
                    .is_some_and(|m| m.clip == info.clip)
            })
    };
    let mut theirs = threads.iter().filter(on_clip).peekable();
    if theirs.peek().is_some() {
        let open = theirs.any(|t| t.status == ThreadStatus::Open);
        return Some(if open {
            (Verdict::NeedsWork, VerdictFrom::Threads)
        } else {
            (Verdict::Right, VerdictFrom::Threads)
        });
    }
    accepted.then_some((Verdict::Right, VerdictFrom::Accepted))
}

const fn why(verdict: Verdict, from: VerdictFrom) -> &'static str {
    match (from, verdict) {
        (VerdictFrom::Hand, _) => "Set by hand",
        (VerdictFrom::Threads, Verdict::NeedsWork) => "Your comment on it is open",
        (VerdictFrom::Threads, Verdict::Right) => "Your comments on it are resolved",
        (VerdictFrom::Accepted, _) => "You accepted this round",
    }
}

/// The person has opened the round on `version`: commented on it, on one
/// of its clips, or pointed a comment at it.
#[must_use]
pub fn opened(review: &Review, clips: &[ReviewClipInfo], version: u64) -> bool {
    let round_clip = |clip: u64| {
        clips
            .iter()
            .any(|c| c.clip == clip && c.version == Some(version))
    };
    review
        .threads
        .iter()
        .flat_map(|t| &t.comments)
        .filter(|c| matches!(c.author, ReviewAuthor::Human { .. }))
        .any(|c| {
            c.version == Some(version)
                || c.place
                    .as_ref()
                    .and_then(|p| p.moment)
                    .is_some_and(|m| round_clip(m.clip))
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

/// Where a verdict on a clip goes: a reply on the clip's own thread, or a
/// new thread over the whole clip.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VerdictWrite {
    Reply {
        thread: ThreadId,
        body: &'static str,
    },
    Open {
        place: ReviewPlace,
        body: &'static str,
    },
}

/// Where `verdict` on review clip `clip` is written; `None` for a clip the
/// review no longer has.
#[must_use]
pub fn verdict_write(facts: &Facts<'_>, clip: u64, verdict: Verdict) -> Option<VerdictWrite> {
    let info = facts.clip(clip)?;
    let body = verdict.word();
    Some(match verdict_thread(&facts.review.threads, info) {
        Some(thread) => VerdictWrite::Reply {
            thread: thread.thread,
            body,
        },
        None => VerdictWrite::Open {
            place: whole(info),
            body,
        },
    })
}

/// The reply that picks `version`.
#[must_use]
pub fn pick_body(version: u64) -> String {
    format!("Pick v{version}")
}

/// Whether thread `thread` asks about `version`.
#[must_use]
pub fn offered(threads: &[ReviewThread], thread: ThreadId, version: u64) -> bool {
    threads
        .iter()
        .find(|t| t.thread == thread)
        .is_some_and(|t| t.comments.iter().any(|c| c.options.contains(&version)))
}

/// The question in comment `comment`.
#[must_use]
pub fn question(threads: &[ReviewThread], comment: u64) -> Option<&ReviewComment> {
    threads
        .iter()
        .flat_map(|t| &t.comments)
        .find(|c| c.comment == comment && !c.options.is_empty())
}

/// Why `version` cannot be looked at or picked.
#[must_use]
pub fn not_offered(version: u64) -> String {
    format!("v{version} is not among the options asked about.")
}

/// The two versions Compare shows for option `version` of `options`, A
/// and B in the options' order, against the option shown `before`, else
/// the first other one, and the side `version` is on. `None` when it is the
/// only option, which is held alone.
#[must_use]
pub fn option_sides(
    options: &[u64],
    version: u64,
    before: Option<u64>,
) -> Option<(u64, u64, Which)> {
    let at = options.iter().position(|&v| v == version)?;
    let before = before.filter(|&v| v != version && options.contains(&v));
    let other = before.or_else(|| options.iter().copied().find(|&v| v != version))?;
    let other_at = options.iter().position(|&v| v == other).unwrap_or(0);
    Some(if at < other_at {
        (version, other, Which::A)
    } else {
        (other, version, Which::B)
    })
}

/// The card for the newest round an agent saved; `None` before one.
/// `held` is the review clip held in the timeline, `looking` the option on
/// show as its question's comment and version, and `detail` the round
/// whose detail the person opened or closed, and which.
#[must_use]
pub fn card(
    facts: &Facts<'_>,
    held: Option<u64>,
    looking: Option<(u64, u64)>,
    changed: Option<WhatChanged>,
    checks: Option<RoundChecks>,
    detail: Option<(u64, bool)>,
) -> Option<RoundCard> {
    let saved = facts.round_card_version()?;
    let accepted = facts.accepted == Some(saved.version);
    let round: Vec<RoundClip> = facts
        .clips
        .iter()
        .filter(|c| c.version == Some(saved.version))
        .enumerate()
        .map(|(at, info)| {
            let own = verdict_thread(&facts.review.threads, info);
            let shown = own
                .and_then(verdict_of)
                .map(|v| (v, VerdictFrom::Hand))
                .or_else(|| {
                    from_threads(&facts.review.threads, info, own.map(|t| t.thread), accepted)
                });
            let verdict = shown.map(|(v, _)| v);
            let button = |v: Verdict| VerdictButton {
                verdict: v,
                label: v.word(),
                title: match shown {
                    Some((shown, from)) if shown == v => {
                        format!("{} “{}”: {}", v.word(), info.title, why(v, from))
                    }
                    _ => format!("{} “{}”", v.word(), info.title),
                },
                active: verdict == Some(v),
            };
            RoundClip {
                clip: info.clip,
                number: at + 1,
                title: info.title.clone(),
                length_text: seconds(end_of(info)),
                verdict,
                from: shown.map(|(_, from)| from),
                why: shown.map(|(v, from)| why(v, from)),
                buttons: [button(Verdict::Right), button(Verdict::NeedsWork)],
                playing: held == Some(info.clip),
                play: format!("Play “{}”", info.title),
            }
        })
        .collect();
    let mut questions = Vec::new();
    for thread in facts
        .review
        .threads
        .iter()
        .filter(|t| t.status == ThreadStatus::Open)
    {
        for (at, comment) in thread.comments.iter().enumerate() {
            if comment.options.is_empty() || !matches!(comment.author, ReviewAuthor::Agent { .. }) {
                continue;
            }
            let picked = thread.comments[at + 1..]
                .iter()
                .rev()
                .filter(|c| matches!(c.author, ReviewAuthor::Human { .. }))
                .find_map(|c| c.version.filter(|v| comment.options.contains(v)));
            let shown = looking
                .filter(|(at, v)| *at == comment.comment && comment.options.contains(v))
                .map(|(_, v)| v);
            let letter = |i: usize| char::from(b'A' + (i % 26) as u8);
            let options: Vec<OptionButton> = comment
                .options
                .iter()
                .enumerate()
                .map(|(i, &version)| OptionButton {
                    version,
                    label: format!("{} · {}", letter(i), facts.named(version)),
                    title: format!("See v{version} beside the other option"),
                    looking: shown == Some(version),
                    picked: picked == Some(version),
                    ticked: shown.or(picked) == Some(version),
                })
                .collect();
            let plays = comment.place.as_ref().and_then(|p| p.moment).and_then(|m| {
                let clip = facts.clip(m.clip)?;
                let when = m.to.map_or_else(
                    || format!("from {}", seconds(m.from)),
                    |to| span_text(m.from, to),
                );
                Some(format!("Each option plays “{}” {when}", clip.title))
            });
            questions.push(QuestionView {
                thread: thread.thread,
                comment: comment.comment,
                author: name_of(&comment.author, facts.viewer),
                body: comment.body.clone(),
                pick: PickButton {
                    label: shown
                        .and_then(|v| options.iter().find(|o| o.version == v))
                        .map_or_else(|| "Pick".to_owned(), |o| format!("Pick {}", o.label)),
                    title: match shown {
                        None => "Choose an option to see it first",
                        Some(_) if shown == picked => "Picked; it goes with your next Send",
                        Some(_) => "Answer with the option on show; it goes with your next Send",
                    },
                    version: shown.filter(|_| shown != picked),
                },
                options,
                plays,
                picked,
            });
        }
    }
    let detail = detail
        .filter(|(round, _)| *round == saved.version)
        .map_or_else(
            || !opened(facts.review, facts.clips, saved.version),
            |(_, open)| open,
        );
    Some(RoundCard {
        detail,
        detail_toggle: if detail {
            "Hide details"
        } else {
            "Show details"
        },
        version: saved.version,

        heading: format!(
            "Round · v{} · {}",
            saved.version,
            plural(round.len(), "clip")
        ),
        by: format!("Saved by {}", name_of(&saved.author, facts.viewer)),
        accepted: facts.accepted.map(|version| {
            if version == saved.version {
                "Accepted".to_owned()
            } else {
                format!("Accepted {}", facts.named(version))
            }
        }),
        summary: saved
            .summary
            .clone()
            .or_else(|| saved.label.clone())
            .filter(|s| !s.trim().is_empty()),
        changed,
        no_clips: round.is_empty().then_some(NO_ROUND_CLIPS),
        clips: round,
        questions,
        checks,
    })
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::VersionInfo;

    use super::*;

    fn agent() -> ReviewAuthor {
        ReviewAuthor::Agent {
            id: "claude:s1".into(),
            name: "Claude".into(),
        }
    }

    fn saved(version: u64, label: &str) -> VersionInfo {
        VersionInfo {
            version,
            label: Some(label.into()),
            summary: None,
            author: agent(),
            time: version,
            rev: version,
            byte_length: 0,
            sha256: String::new(),
            automatic: false,
        }
    }

    /// v7's round, with a clip; v8, a later take saved without one.
    fn accepted_on(accepted: Option<u64>) -> Option<String> {
        let versions = [saved(7, "Calmer fringe"), saved(8, "Brighter eyes")];
        let clips = [ReviewClipInfo {
            clip: 1,
            title: "Head sweep".into(),
            revision: 1,
            timestep: 1.0 / 60.0,
            length: 181,
            lanes: Vec::new(),
            camera: Vec::new(),
            sound: None,
            author: agent(),
            version: Some(7),
            note: None,
            replays: None,
            name: None,
        }];
        let review = Review::default();
        let facts = Facts {
            versions: &versions,
            accepted,
            review: &review,
            clips: &clips,
            viewer: None,
            automatic_labels: &[],
        };
        let card = card(&facts, None, None, None, None, None).expect("a round");
        assert_eq!(card.version, 7);
        card.accepted
    }

    #[test]
    fn the_card_says_which_version_the_person_accepted() {
        assert_eq!(accepted_on(Some(7)).as_deref(), Some("Accepted"));
        assert_eq!(
            accepted_on(Some(8)).as_deref(),
            Some("Accepted v8 · Brighter eyes")
        );
        assert_eq!(accepted_on(None), None);
    }
}
