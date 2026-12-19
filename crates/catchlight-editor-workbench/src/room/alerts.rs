//! Desktop notifications of what an agent presents while the window is in
//! the background: a round, once a version it saved has a comment pointing
//! at it or review clips written for it, and a question, a comment of its
//! offering options. The app posts each one the workbench hands it and
//! brings the window forward on it when the person clicks it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use catchlight_editor_protocol::{ReviewAuthor, SessionId};

use crate::workbench::Workbench;

/// How long a round waits for more of the agent's clips and comments,
/// after the last, before it is told of; so the note is the one it ends
/// with.
pub const SETTLE: Duration = Duration::from_secs(2);

/// The longest a round waits to be told of, however busy the agent stays.
pub const LONGEST: Duration = Duration::from_secs(20);

/// One notification for the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotification {
    /// Names what it tells of; [`Workbench::open_notified`] takes it back.
    pub tag: String,
    /// As in "Claude presented round 3 of Mika".
    pub title: String,
    /// The first line of the agent's note.
    pub body: String,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    version: u64,
    first: Instant,
    due: Instant,
}

/// What has been told of for one session, or was there before it opened.
#[derive(Debug, Default)]
struct Watched {
    /// The newest version an agent saved that needs no telling.
    told: u64,
    /// Agent comments offering options that need no telling.
    questions: HashSet<u64>,
    pending: Option<Pending>,
}

#[derive(Debug)]
pub struct Alerts {
    window_active: bool,
    watched: HashMap<SessionId, Watched>,
    /// Sessions whose versions or review changed since the last look.
    heard: HashSet<SessionId>,
    out: Vec<DesktopNotification>,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            window_active: true,
            watched: HashMap::new(),
            heard: HashSet::new(),
            out: Vec::new(),
        }
    }
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn agent_name(author: &ReviewAuthor) -> Option<&str> {
    match author {
        ReviewAuthor::Agent { name, .. } => Some(name),
        ReviewAuthor::Human { .. } => None,
    }
}

const ROUND: &str = "round";
const QUESTION: &str = "question";

impl Workbench {
    /// Whether the window has the focus; notifications wait for it not to.
    pub const fn set_window_active(&mut self, active: bool) {
        self.room.alerts.window_active = active;
    }

    /// A desktop notification tells of each round and question that lands
    /// while the window is in the background.
    #[must_use]
    pub const fn round_notifications(&self) -> bool {
        !self.room.quiet
    }

    /// Turns the notifications on or off, remembering it.
    pub fn set_round_notifications(&mut self, on: bool) {
        self.room.quiet = !on;
        self.remember_window();
        self.changes.bump();
    }

    /// The notifications to post since this was last asked.
    pub fn take_desktop_notifications(&mut self) -> Vec<DesktopNotification> {
        std::mem::take(&mut self.room.alerts.out)
    }

    /// Shows what a notification told of: its tab, with the review open,
    /// and asks for the window to come forward. `false` for a tag of no
    /// tab open now.
    pub fn open_notified(&mut self, tag: &str) -> bool {
        let mut parts = tag.split(':');
        let (Some(kind), Some(session)) = (parts.next(), parts.next()) else {
            return false;
        };
        let Ok(session) = session.parse::<u64>().map(SessionId) else {
            return false;
        };
        if ![ROUND, QUESTION].contains(&kind) || self.tab(session).is_err() {
            return false;
        }
        if let Err(refusal) = self.switch_to(session) {
            tracing::debug!(%refusal, "the notified tab would not show");
        }
        self.show_review();
        self.raise = true;
        self.changes.bump();
        true
    }

    /// The session's versions or review changed.
    pub(crate) fn heard_rounds(&mut self, session: SessionId) {
        self.room.alerts.heard.insert(session);
    }

    /// When a round waiting to settle is due.
    pub(crate) fn alerts_wake(&self) -> Option<Instant> {
        self.room
            .alerts
            .watched
            .values()
            .filter_map(|w| w.pending.map(|p| p.due))
            .min()
    }

    /// Takes what each session has, as it first shows here, as told of;
    /// looks at what changed for rounds and questions; and tells of rounds
    /// that have settled.
    pub(crate) fn follow_rounds(&mut self) {
        let open: Vec<SessionId> = self.tabs().iter().map(|t| t.session).collect();
        self.room
            .alerts
            .watched
            .retain(|session, _| open.contains(session));
        let heard = std::mem::take(&mut self.room.alerts.heard);
        for &session in &open {
            if self.room.alerts.watched.contains_key(&session) {
                if heard.contains(&session) {
                    self.look_for_rounds(session);
                }
            } else {
                let watched = self.already_there(session);
                self.room.alerts.watched.insert(session, watched);
            }
        }
        let now = self.clock.now();
        let due: Vec<(SessionId, u64)> = self
            .room
            .alerts
            .watched
            .iter_mut()
            .filter_map(|(&session, watched)| {
                let pending = watched.pending.filter(|p| p.due <= now)?;
                watched.pending = None;
                watched.told = watched.told.max(pending.version);
                Some((session, pending.version))
            })
            .collect();
        for (session, version) in due {
            self.count_round(session);
            if let Some(notification) = self.round_notification(session, version) {
                self.post(notification);
            }
        }
    }

    fn post(&mut self, notification: DesktopNotification) {
        let alerts = &self.room.alerts;
        if alerts.window_active || self.room.quiet {
            return;
        }
        self.room.alerts.out.push(notification);
    }

    fn already_there(&self, session: SessionId) -> Watched {
        let told = self
            .versions_of(session)
            .versions
            .iter()
            .filter(|v| agent_name(&v.author).is_some())
            .map(|v| v.version)
            .max()
            .unwrap_or(0);
        let questions = self
            .review_of(session)
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .filter(|c| !c.options.is_empty() && agent_name(&c.author).is_some())
            .map(|c| c.comment)
            .collect();
        Watched {
            told,
            questions,
            pending: None,
        }
    }

    fn look_for_rounds(&mut self, session: SessionId) {
        let versions = self.versions_of(session);
        let review = self.review_of(session);
        let clips = self.review_clips(session);
        let now = self.clock.now();
        let Some(watched) = self.room.alerts.watched.get_mut(&session) else {
            return;
        };
        let newest = versions
            .versions
            .iter()
            .filter(|v| agent_name(&v.author).is_some() && v.version > watched.told)
            .map(|v| v.version)
            .max();
        if let Some(version) = newest {
            let pointed_at = review
                .threads
                .iter()
                .flat_map(|t| &t.comments)
                .any(|c| c.version == Some(version) && agent_name(&c.author).is_some());
            let clipped = clips.iter().any(|c| c.version == Some(version));
            if pointed_at || clipped {
                let first = watched.pending.map_or(now, |p| p.first);
                watched.pending = Some(Pending {
                    version,
                    first,
                    due: (now + SETTLE).min(first + LONGEST),
                });
            }
        }
        let mut asked = Vec::new();
        for thread in &review.threads {
            for comment in &thread.comments {
                if comment.options.is_empty() || watched.questions.contains(&comment.comment) {
                    continue;
                }
                let Some(agent) = agent_name(&comment.author) else {
                    continue;
                };
                watched.questions.insert(comment.comment);
                asked.push((
                    format!("{QUESTION}:{}:{}", session.0, comment.comment),
                    agent.to_owned(),
                    first_line(&comment.body).unwrap_or_default().to_owned(),
                ));
            }
        }
        let character = self.title_of_tab(session);
        for (tag, agent, line) in asked {
            self.post(DesktopNotification {
                tag,
                title: format!("{agent} asks about {character}"),
                body: line,
            });
        }
    }

    fn title_of_tab(&self, session: SessionId) -> String {
        self.tab(session)
            .map_or_else(|_| "your character".to_owned(), |t| t.title.clone())
    }

    /// "Claude presented round 3 of Mika", with the first line of
    /// its note: a comment of the agent's pointing at the version, else the
    /// version's own summary.
    fn round_notification(&self, session: SessionId, version: u64) -> Option<DesktopNotification> {
        let versions = self.versions_of(session);
        let agent_versions: Vec<_> = versions
            .versions
            .iter()
            .filter(|v| agent_name(&v.author).is_some())
            .collect();
        let saved = agent_versions.iter().find(|v| v.version == version)?;
        let agent = agent_name(&saved.author)?;
        let round = agent_versions
            .iter()
            .filter(|v| v.version <= version)
            .count();
        let review = self.review_of(session);
        let pointed = review
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .filter(|c| c.version == Some(version) && agent_name(&c.author).is_some())
            .max_by_key(|c| c.comment)
            .and_then(|c| first_line(&c.body));
        let note = pointed
            .or_else(|| saved.summary.as_deref().and_then(first_line))
            .or_else(|| saved.label.as_deref().and_then(first_line));
        let body = note.map_or_else(
            || {
                let clips = self
                    .review_clips(session)
                    .iter()
                    .filter(|c| c.version == Some(version))
                    .count();
                format!(
                    "{} to review",
                    crate::panels::official::plural(clips, "clip")
                )
            },
            str::to_owned,
        );
        Some(DesktopNotification {
            tag: format!("{ROUND}:{}:{version}", session.0),
            title: format!(
                "{agent} presented round {round} of {}",
                self.title_of_tab(session)
            ),
            body,
        })
    }
}
