//! How much manual mode is used, per project and overall: how often the
//! person switched it on, for how long, the edits they made by hand in it
//! by kind, and the rounds agents presented meanwhile. Kept in
//! [`USAGE_FILE`] in the user's state directory, on this computer only;
//! settings show it and `catchlight-editor-cli usage show` prints it.

use std::io;
use std::path::PathBuf;
use std::time::Instant;

use catchlight_editor_protocol::{ManualUsage, SessionId, USAGE_FILE, UsageCounts};

use crate::workbench::Workbench;

/// Where the counts are kept.
#[derive(Debug, Clone)]
pub struct UsageFile {
    dir: PathBuf,
}

impl UsageFile {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// This user's, in the state directory `CATCHLIGHT_STATE_DIR` names
    /// when it is set; `None` when the environment names none.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        catchlight_editor_server::user_state_dir(|name| std::env::var_os(name)).map(Self::in_dir)
    }

    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(USAGE_FILE)
    }

    /// The counts so far; none for a file that is missing or unreadable.
    #[must_use]
    pub fn read(&self) -> ManualUsage {
        std::fs::read(self.path())
            .ok()
            .and_then(|bytes| ManualUsage::parse(&bytes))
            .unwrap_or_default()
    }

    pub fn write(&self, usage: &ManualUsage) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(usage).map_err(io::Error::other)?;
        super::memory::keep(&self.dir, USAGE_FILE, &bytes)
    }
}

/// The project a count goes to: its file, else its title.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Project {
    key: String,
    title: String,
}

#[derive(Debug, Default)]
pub struct Usage {
    file: Option<UsageFile>,
    counts: ManualUsage,
    /// Since when manual mode has been on uncounted, and the tab it was on
    /// for meanwhile.
    on: Option<(Instant, Option<Project>)>,
}

fn add(counts: &mut ManualUsage, project: Option<&Project>, change: impl Fn(&mut UsageCounts)) {
    change(&mut counts.overall);
    if let Some(project) = project {
        let entry = counts.projects.entry(project.key.clone()).or_default();
        entry.title.clone_from(&project.title);
        change(&mut entry.counts);
    }
}

impl Usage {
    /// Counts the time manual mode has been on so far, starting again from
    /// `now` on `project` while it stays on.
    fn take_time(&mut self, now: Instant, project: Option<Project>) {
        let Some((since, on)) = self.on.take() else {
            return;
        };
        let millis =
            u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(u64::MAX);
        add(&mut self.counts, on.as_ref(), |c| {
            c.millis_on = c.millis_on.saturating_add(millis);
        });
        self.on = Some((now, project));
    }

    fn save(&self) {
        if let Some(file) = &self.file
            && let Err(error) = file.write(&self.counts)
        {
            tracing::warn!(%error, "manual mode use could not be kept");
        }
    }
}

impl Workbench {
    /// Where manual mode use is counted; `None` counts it for this run
    /// only.
    pub fn set_usage_file(&mut self, file: Option<UsageFile>) {
        let usage = &mut self.room.usage;
        usage.counts = file.as_ref().map_or_default(UsageFile::read);
        usage.file = file;
        let project = self.active_project();
        let now = self.clock.now();
        let usage = &mut self.room.usage;
        usage.on = self.room.manual.then_some((now, project));
        self.changes.bump();
    }

    /// Where the counts are kept, for settings to say.
    #[must_use]
    pub fn usage_path(&self) -> Option<PathBuf> {
        self.room.usage.file.as_ref().map(UsageFile::path)
    }

    fn project_of(&self, session: SessionId) -> Option<Project> {
        let tab = self.tab(session).ok()?;
        if tab.read_only.is_some() {
            return None;
        }
        Some(Project {
            key: tab.file.clone().unwrap_or_else(|| tab.title.clone()),
            title: tab.title.clone(),
        })
    }

    fn active_project(&self) -> Option<Project> {
        self.active().and_then(|session| self.project_of(session))
    }

    pub(crate) fn manual_switched(&mut self, on: bool, by_person: bool) {
        let now = self.clock.now();
        let project = self.active_project();
        let usage = &mut self.room.usage;
        if on {
            if by_person {
                add(&mut usage.counts, project.as_ref(), |c| c.switched_on += 1);
            }
            usage.on = Some((now, project));
        } else {
            usage.take_time(now, None);
            usage.on = None;
        }
        usage.save();
    }

    /// Counts an edit by hand on `session`, under each kind once.
    pub(crate) fn count_manual_edit(&mut self, session: SessionId, kinds: &[String]) {
        let now = self.clock.now();
        let project = self.project_of(session);
        let active = self.active_project();
        let usage = &mut self.room.usage;
        usage.take_time(now, active);
        add(&mut usage.counts, project.as_ref(), |c| {
            c.edits += 1;
            for kind in kinds {
                *c.edits_by_kind.entry(kind.clone()).or_default() += 1;
            }
        });
        usage.save();
        self.changes.bump();
    }

    /// Counts a round an agent presented on `session`.
    pub(crate) fn count_round(&mut self, session: SessionId) {
        let now = self.clock.now();
        let project = self.project_of(session);
        let active = self.active_project();
        let usage = &mut self.room.usage;
        usage.take_time(now, active);
        add(&mut usage.counts, project.as_ref(), |c| c.rounds += 1);
        usage.save();
        self.changes.bump();
    }

    /// While manual mode is on, moves its time to the tab now shown.
    pub(crate) fn follow_usage(&mut self) {
        let Some((_, on)) = &self.room.usage.on else {
            return;
        };
        let project = self.active_project();
        if *on != project {
            let now = self.clock.now();
            self.room.usage.take_time(now, project);
            self.room.usage.save();
        }
    }

    /// Keeps the time manual mode has been on so far, as the window
    /// closes.
    pub fn flush_usage(&mut self) {
        let now = self.clock.now();
        let project = self.active_project();
        self.room.usage.take_time(now, project);
        self.room.usage.save();
    }

    /// The counts, the time manual mode has been on until now included.
    #[must_use]
    pub fn manual_usage(&self) -> ManualUsage {
        let usage = &self.room.usage;
        let mut counts = usage.counts.clone();
        if let Some((since, project)) = &usage.on {
            let millis = u64::try_from(
                self.clock
                    .now()
                    .saturating_duration_since(*since)
                    .as_millis(),
            )
            .unwrap_or(u64::MAX);
            add(&mut counts, project.as_ref(), |c| {
                c.millis_on = c.millis_on.saturating_add(millis);
            });
        }
        counts
    }

    /// Forgets every count, here and in the file.
    pub fn clear_usage(&mut self) {
        let now = self.clock.now();
        let usage = &mut self.room.usage;
        usage.counts = ManualUsage::default();
        if let Some((_, project)) = usage.on.take() {
            usage.on = Some((now, project));
        }
        usage.save();
        self.changes.bump();
    }
}
