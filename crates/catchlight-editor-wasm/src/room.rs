//! The review room's rules for the browser: one JSON call in, one JSON
//! answer out, over [`catchlight_editor_view::room`], which the native
//! Editor shows through as well. The page reads the facts from its host and
//! keeps the room's working state; this only works out what they show.

use std::collections::HashMap;

use catchlight_editor_protocol::{
    Camera, CheckProblem, CheckRun, EditHistoryEntry, NodeId, Review, ReviewAuthor, ReviewClipInfo,
    SessionId, ThreadId, VersionInfo,
};
use catchlight_editor_server::MAX_COMMENT_IMAGES;
use catchlight_editor_view::room::changes::{self, Changed, RawChanges, WhatChanged};
use catchlight_editor_view::room::checks::{self, CheckContext, RoundChecks};
use catchlight_editor_view::room::clips::{
    self, Animation, ClipRef, HeldClip, Playhead, Settings, Timeline,
};
use catchlight_editor_view::room::connect::{self, ConnectCard};
use catchlight_editor_view::room::places::{self, FrameAsk, FrameDraw, PlaceChip};
use catchlight_editor_view::room::round::{self, RoundCard, Verdict};
use catchlight_editor_view::room::rounds::{self, RoundsStrip};
use catchlight_editor_view::room::view::{self, CompareBar, Comparing, Side, ViewMode, ViewSwitch};
use catchlight_editor_view::room::{Facts, Viewer};
use serde::{Deserialize, Serialize};

/// The labels the host gave versions it saved on its own before it marked
/// them, for projects saved then.
const AUTOMATIC_LABELS: &[&str] = &[catchlight_editor_server::character_job::BEFORE_RERIG];

/// What the host last listed, which every answer is worked out from.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Known {
    #[serde(default)]
    versions: Vec<VersionInfo>,
    #[serde(default)]
    accepted: Option<u64>,
    review: Review,
    #[serde(default)]
    clips: Vec<ReviewClipInfo>,
    #[serde(default)]
    viewer: Option<Viewer>,
}

impl Known {
    fn facts(&self) -> Facts<'_> {
        Facts {
            versions: &self.versions,
            accepted: self.accepted,
            review: &self.review,
            clips: &self.clips,
            viewer: self.viewer.as_ref(),
            automatic_labels: AUTOMATIC_LABELS,
        }
    }
}

/// What changed in the round on the card, as the page read it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangedRead {
    /// The two versions it was read between.
    from: u64,
    to: u64,
    /// The diff's lines for the agent, and for the person; with `notes`,
    /// the read's result.
    #[serde(default)]
    summary: Vec<String>,
    #[serde(default)]
    plain: Vec<String>,
    #[serde(default)]
    notes: Vec<(Option<ReviewAuthor>, String)>,
    /// Why it could not be read.
    #[serde(default)]
    error: Option<String>,
    /// Still reading.
    #[serde(default)]
    reading: bool,
}

/// The room's working state, as the page keeps it.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Working {
    animations: Vec<Animation>,
    held: Option<HeldClip>,
    at: Option<Playhead>,
    settings: Settings,
    /// The option on show: its question's comment and its version.
    looking: Option<(u64, u64)>,
    focused: Option<ThreadId>,
    manual: bool,
    /// The version held on show.
    shown: Option<u64>,
    compare: Option<Comparing>,
    /// Edits since the newest version, for Live's label.
    live_edits: Option<usize>,
    changed: Option<ChangedRead>,
    all_changes: bool,
    checks: Option<CheckRun>,
    /// The round whose checks show under their line.
    checks_open: Option<u64>,
    /// The round whose detail the person opened or closed, and which.
    detail: Option<(u64, bool)>,
    /// The character job has a drawing to compare with.
    drawing: bool,
    /// Part names, for the chips of comments with a spot and the checks.
    names: HashMap<NodeId, String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "want", rename_all = "snake_case", deny_unknown_fields)]
enum Ask {
    /// Everything the room shows.
    Show {
        known: Known,
        #[serde(default)]
        working: Box<Working>,
    },
    /// The frames Send draws for the unsent comments at a moment or span.
    Frames {
        known: Known,
        session: SessionId,
        viewport: [u32; 2],
    },
    Verdict {
        known: Known,
        clip: u64,
        verdict: Verdict,
    },
    /// The two versions an option of a question is compared on.
    Option {
        options: Vec<u64>,
        version: u64,
        before: Option<u64>,
    },
    /// The notes of the edits between two revisions.
    Notes {
        entries: Vec<EditHistoryEntry>,
        from: u64,
        to: u64,
    },
    EditsSince {
        entries: Vec<EditHistoryEntry>,
        current: u64,
        rev: u64,
    },
    CompareDefault {
        known: Known,
        unchanged: bool,
    },
    /// The seconds playing loops over, for a clip ending at `end`.
    LoopRange {
        settings: Settings,
        end: f32,
    },
    /// Where playing starts from `time`.
    PlayFrom {
        time: f32,
        looping: Option<(f32, f32)>,
        end: f32,
        timestep: f32,
    },
    DraggedSpan {
        start: f32,
        seconds: f32,
        end: f32,
        timestep: f32,
    },
    Connect {
        title: Option<String>,
        preferences: Option<String>,
    },
    /// The reply that picks `version` of a question's options.
    Pick {
        version: u64,
    },
    /// Two versions dragged together, older first and Live last.
    InOrder {
        one: Side,
        other: Side,
    },
    /// Problem `index` of a run of checks, with where showing it goes.
    Check {
        run: Box<CheckRun>,
        index: usize,
    },
    /// Where comparing with the drawing looks first, from the round's
    /// checks; the drawing's middle without them.
    RestCenter {
        run: Option<Box<CheckRun>>,
    },
}

/// A problem a check found, and how to show it.
#[derive(Debug, Serialize)]
struct CheckShown<'a> {
    problem: &'a CheckProblem,
    /// The clip it was found on, held paused at its time; `None` for a pose.
    clip: Option<ClipRef>,
    /// The view framed on its box.
    camera: Camera,
}

/// A comment's place, as a chip on it.
#[derive(Debug, Serialize)]
struct PlaceOn {
    thread: ThreadId,
    comment: u64,
    chip: PlaceChip,
}

#[derive(Debug, Serialize)]
struct Show {
    strip: RoundsStrip,
    card: Option<RoundCard>,
    /// The round on the card and the version its changes count from.
    round_pair: Option<(u64, u64)>,
    /// The round's changes item by item, as the agent reads them.
    raw_changes: Option<RawChanges>,
    timeline: Timeline,
    /// `None` in manual mode, which shows Live.
    switch: Option<ViewSwitch>,
    mode: ViewMode,
    compare: Option<CompareBar>,
    places: Vec<PlaceOn>,
}

#[derive(Debug, Serialize)]
struct Frames {
    ask: FrameAsk,
    draws: Vec<FrameDraw>,
    /// What a notice says when they could not be attached, before why.
    problem: String,
}

fn show(known: &Known, working: &Working) -> Show {
    let facts = known.facts();
    let mode = if working.compare.is_some() {
        ViewMode::Compare
    } else if working.shown.is_some() {
        ViewMode::Version
    } else {
        ViewMode::Live
    };
    let round_pair = changes::round_pair(&facts);
    let read = round_pair.and_then(|(from, to)| {
        working
            .changed
            .as_ref()
            .filter(|r| (r.from, r.to) == (from, to) && !r.reading)
    });
    let held = read.map(|r| Changed {
        summary: r.summary.clone(),
        plain: r.plain.clone(),
        notes: r.notes.clone(),
    });
    let raw_changes = round_pair
        .zip(
            held.as_ref()
                .filter(|_| read.is_some_and(|r| r.error.is_none())),
        )
        .map(|(pair, changed)| changes::raw_changes(pair, changed));
    let changed: Option<WhatChanged> = round_pair.map(|(from, _)| {
        let result = match (read.and_then(|r| r.error.as_deref()), &held) {
            (Some(why), _) => Some(Err(why)),
            (None, Some(changed)) => Some(Ok(changed)),
            (None, None) => None,
        };
        changes::what_changed(from, result, working.all_changes, facts.viewer)
    });
    let round_checks: Option<RoundChecks> = working.checks.as_ref().map(|run| {
        let open = facts
            .round_card_version()
            .is_some_and(|v| working.checks_open == Some(v.version));
        checks::round_checks(
            run,
            CheckContext {
                names: &working.names,
                clips: &known.clips,
                drawing: working.drawing,
                open,
            },
        )
    });
    let held_review = working.held.as_ref().and_then(|h| match h.clip {
        ClipRef::Review(clip) => Some(clip),
        ClipRef::Animation(_) => None,
    });
    let transport = working
        .held
        .as_ref()
        .zip(working.at.as_ref())
        .map(|(held, at)| {
            let markers = match held.clip {
                ClipRef::Review(clip) => {
                    clips::markers(&known.review.threads, clip, held.end, working.focused)
                }
                ClipRef::Animation(_) => Vec::new(),
            };
            clips::transport(held, at, &working.settings, markers)
        });
    let name = |node: &NodeId| {
        working
            .names
            .get(node)
            .cloned()
            .unwrap_or_else(|| node.to_string())
    };
    let places = known
        .review
        .threads
        .iter()
        .flat_map(|thread| {
            thread.comments.iter().filter_map(|comment| {
                let agent = matches!(comment.author, ReviewAuthor::Agent { .. });
                let chip = places::chip(&facts, comment.place.as_ref()?, agent, name)?;
                Some(PlaceOn {
                    thread: thread.thread,
                    comment: comment.comment,
                    chip,
                })
            })
        })
        .collect();
    Show {
        strip: rounds::strip(&facts, working.shown, working.compare.map(|c| (c.a, c.b))),
        card: round::card(
            &facts,
            held_review,
            working.looking,
            changed,
            round_checks,
            working.detail,
        ),
        round_pair,
        raw_changes,
        timeline: Timeline {
            list: clips::list(
                &facts,
                working.held.as_ref().map(|h| &h.clip),
                &working.animations,
            ),
            pick: transport.is_none().then_some(clips::PICK_A_CLIP),
            transport,
        },
        switch: (!working.manual).then(|| view::switch(mode, !known.versions.is_empty())),
        mode,
        compare: working
            .compare
            .as_ref()
            .map(|compare| view::compare_bar(&facts, compare, working.live_edits, working.drawing)),
        places,
    }
}

/// Answers one JSON ask with JSON, or says why it could not.
pub fn room(request: &str) -> Result<String, String> {
    let ask: Ask = serde_json::from_str(request).map_err(|e| format!("a room ask: {e}"))?;
    let answer =
        match ask {
            Ask::Show { known, working } => serde_json::to_value(show(&known, &working)),
            Ask::Frames {
                known,
                session,
                viewport,
            } => serde_json::to_value(
                places::frames_to_send(&known.facts(), viewport, MAX_COMMENT_IMAGES)
                    .into_iter()
                    .map(|ask| Frames {
                        draws: ask.draws(session),
                        problem: ask.problem_lead(),
                        ask,
                    })
                    .collect::<Vec<_>>(),
            ),
            Ask::Verdict {
                known,
                clip,
                verdict,
            } => serde_json::to_value(
                round::verdict_write(&known.facts(), clip, verdict).ok_or(round::NO_SUCH_CLIP)?,
            ),
            Ask::Option {
                options,
                version,
                before,
            } => {
                if !options.contains(&version) {
                    return Err(round::not_offered(version));
                }
                serde_json::to_value(round::option_sides(&options, version, before))
            }
            Ask::Notes { entries, from, to } => {
                serde_json::to_value(changes::notes_between(&entries, from, to))
            }
            Ask::EditsSince {
                entries,
                current,
                rev,
            } => serde_json::to_value(view::edits_since(&entries, current, rev)),
            Ask::CompareDefault { known, unchanged } => {
                serde_json::to_value(view::compare_default(&known.facts(), unchanged))
            }
            Ask::LoopRange { settings, end } => serde_json::to_value(settings.loop_range(end)),
            Ask::PlayFrom {
                time,
                looping,
                end,
                timestep,
            } => serde_json::to_value(clips::play_from(time, looping, end, timestep)),
            Ask::DraggedSpan {
                start,
                seconds,
                end,
                timestep,
            } => serde_json::to_value(clips::dragged_span(start, seconds, end, timestep)),
            Ask::Pick { version } => serde_json::to_value(round::pick_body(version)),
            Ask::InOrder { one, other } => serde_json::to_value(view::in_order(one, other)),
            Ask::Check { run, index } => {
                let problem =
                    checks::problem(&run, index).ok_or("The checks found no such problem.")?;
                serde_json::to_value(CheckShown {
                    problem,
                    clip: checks::clip_of(problem),
                    camera: checks::framing(problem),
                })
            }
            Ask::RestCenter { run } => serde_json::to_value(
                run.and_then(|run| checks::rest_center(&run))
                    .unwrap_or([0.0, 0.0]),
            ),
            Ask::Connect { title, preferences } => serde_json::to_value::<ConnectCard>(
                connect::card(title.as_deref(), None, preferences.as_deref()),
            ),
        };
    answer
        .map(|value| value.to_string())
        .map_err(|e| format!("a room answer: {e}"))
}
