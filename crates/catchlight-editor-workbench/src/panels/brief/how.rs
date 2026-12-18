//! How it was made: a character job's units with the services and prompts
//! they ask with, its rig settings and tunings, and what it spent, read
//! only. Outside manual mode these are the agent's to choose; a setting
//! someone changed says who. In manual mode the character job's own panel
//! changes them.

use catchlight_editor_protocol::{
    BriefInfo, CharacterJobInfo, Command, JobFileState, JobUnit, Reply, ResponseBody, ReviewAuthor,
    SessionId,
};
use catchlight_editor_server::Unit;

use super::requests;
use crate::host::by_person;
use crate::jobs::JobKind;
use crate::panels::character_job::words::{service_name, unit_title};
use crate::workbench::Workbench;

/// The view's state: whose job shows, and the job as last read.
#[derive(Debug, Default)]
pub struct How {
    open: Option<SessionId>,
    /// Counts reads; only the latest one's is shown.
    loads: u64,
    read: Option<Read>,
    error: Option<String>,
    all_tunings: bool,
    /// The unit whose whole prompt shows.
    whole_prompt: Option<JobUnit>,
}

#[derive(Debug)]
struct Read {
    session: SessionId,
    job: Option<Box<CharacterJobInfo>>,
    brief: Option<BriefInfo>,
}

/// One unit of the job: what makes a part of the character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HowUnit {
    pub unit: JobUnit,
    pub title: &'static str,
    /// As in "Gemini · gemini-3-pro-image-preview".
    pub service: String,
    /// As in "Asked once", "Not asked yet".
    pub asked: String,
    /// Its prompt as one paragraph, cut short unless it shows whole.
    pub prompt: String,
    /// "Default prompt" or "Edited prompt".
    pub prompt_label: &'static str,
    /// "Show the whole prompt" or "Show less", when it is long.
    pub prompt_toggle: Option<&'static str>,
    pub prompt_whole: bool,
    /// Who chose its service or prompt, when someone did.
    pub by: Option<String>,
    /// An agent chose them.
    pub agent: bool,
}

/// A rig setting or a tuning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HowRow {
    pub label: String,
    pub value: String,
    /// What it is, for a tuning.
    pub doc: String,
    /// Not the rig's own default.
    pub changed: bool,
    pub by: Option<String>,
    pub agent: bool,
}

/// What "How it was made" shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HowView {
    pub title: &'static str,
    /// The character's name.
    pub subtitle: Option<String>,
    pub intro: &'static str,
    pub loading: bool,
    /// Said in place of the rest when there is no job to show.
    pub empty: Option<&'static str>,
    pub error: Option<String>,
    pub units_heading: &'static str,
    pub units: Vec<HowUnit>,
    pub rig_heading: &'static str,
    pub rig: Vec<HowRow>,
    /// As in "Tunings · 2 of 61 changed".
    pub tunings_heading: String,
    /// The changed tunings, or all of them once shown.
    pub tunings: Vec<HowRow>,
    /// "Show all 61" or "Show the changed ones".
    pub tunings_toggle: Option<String>,
    /// As in "3 paid image requests spent, about $0.72".
    pub spent: String,
    /// As in "Budget 5 paid image requests · 2 left".
    pub budget: String,
    /// In manual mode: opens the character job's own panel.
    pub change: Option<&'static str>,
    pub close: &'static str,
}

/// The characters of a prompt shown until the person asks for all of it.
const PROMPT_SHOWN: usize = 240;

const fn unit_name(unit: JobUnit) -> &'static str {
    match unit {
        JobUnit::Body => "body",
        JobUnit::Face => "face",
        JobUnit::MouthSheet => "mouth_sheet",
        JobUnit::ClosedEyes => "closed_eyes",
        JobUnit::HeadGraph => "head_graph",
    }
}

/// Who set something, as the view says it, and whether an agent did.
fn who(author: &ReviewAuthor) -> (String, bool) {
    match author {
        ReviewAuthor::Agent { name, .. } => (format!("Set by {name}"), true),
        ReviewAuthor::Human {
            name: Some(name), ..
        } => (format!("Set by {name}"), false),
        ReviewAuthor::Human { name: None, .. } => ("Set by you".to_owned(), false),
    }
}

/// A tuning's value, without the noise of a float's last digits.
fn number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

fn times(count: usize) -> String {
    match count {
        0 => "Not asked yet".to_owned(),
        1 => "Asked once".to_owned(),
        n => format!("Asked {n} times"),
    }
}

impl Read {
    fn by(&self, settings: &[String]) -> Option<(String, bool)> {
        let job = self.job.as_ref()?;
        settings.iter().find_map(|setting| {
            job.set_by
                .iter()
                .find(|set| &set.setting == setting)
                .map(|set| who(&set.by))
        })
    }

    fn units(&self, job: &CharacterJobInfo, whole: Option<JobUnit>) -> Vec<HowUnit> {
        job.units
            .iter()
            .map(|unit| {
                let name = unit_name(unit.unit);
                let model = job
                    .providers
                    .iter()
                    .find(|provider| provider.service == unit.service)
                    .map(|provider| provider.model.clone());
                let by = self.by(&[format!("service:{name}"), format!("prompt:{name}")]);
                let asked = job.responses.iter().filter(|r| r.unit == unit.unit).count();
                let given = asked == 0
                    && !unit.files.is_empty()
                    && unit.files.iter().all(|key| {
                        job.files
                            .iter()
                            .any(|file| &file.key == key && file.state == JobFileState::Given)
                    });
                let paragraph = unit.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
                let long = paragraph.chars().count() > PROMPT_SHOWN;
                let shows_whole = whole == Some(unit.unit);
                HowUnit {
                    unit: unit.unit,
                    title: unit_title(Unit::from(unit.unit)),
                    service: model.map_or_else(
                        || service_name(unit.service).to_owned(),
                        |model| format!("{} · {model}", service_name(unit.service)),
                    ),
                    asked: if given {
                        "Given as files, never asked for".to_owned()
                    } else {
                        times(asked)
                    },
                    prompt: if long && !shows_whole {
                        let cut: String = paragraph.chars().take(PROMPT_SHOWN).collect();
                        format!("{}…", cut.trim_end())
                    } else {
                        paragraph
                    },
                    prompt_toggle: long.then_some(if shows_whole {
                        "Show less"
                    } else {
                        "Show the whole prompt"
                    }),
                    prompt_whole: shows_whole,
                    prompt_label: if unit.prompt_edited {
                        "Edited prompt"
                    } else {
                        "Default prompt"
                    },
                    agent: by.as_ref().is_some_and(|(_, agent)| *agent),
                    by: by.map(|(said, _)| said),
                }
            })
            .collect()
    }

    fn rig(&self, job: &CharacterJobInfo) -> Vec<HowRow> {
        let options = &job.rig.options;
        [
            ("Blush", "blush", options.blush),
            ("Hair shadow", "hair_shadow", options.hair_shadow),
            (
                "Clothing shadows",
                "clothing_shadows",
                options.clothing_shadows,
            ),
            ("Tune hair", "tune_hair", options.tune_hair),
        ]
        .into_iter()
        .map(|(label, setting, on)| {
            let by = self.by(&[setting.to_owned()]);
            HowRow {
                label: label.to_owned(),
                value: if on { "On" } else { "Off" }.to_owned(),
                doc: String::new(),
                changed: by.is_some(),
                agent: by.as_ref().is_some_and(|(_, agent)| *agent),
                by: by.map(|(said, _)| said),
            }
        })
        .collect()
    }

    fn tunings(&self, job: &CharacterJobInfo, all: bool) -> Vec<HowRow> {
        job.rig
            .tuning
            .iter()
            .filter(|tuning| all || tuning.value.is_some())
            .map(|tuning| {
                let by = self.by(&[format!("tuning:{}", tuning.key)]);
                HowRow {
                    label: tuning.key.clone(),
                    value: match tuning.value {
                        Some(value) => {
                            format!("{} (rig's own {})", number(value), number(tuning.default))
                        }
                        None => number(tuning.default),
                    },
                    doc: tuning.doc.clone(),
                    changed: tuning.value.is_some(),
                    agent: by.as_ref().is_some_and(|(_, agent)| *agent),
                    by: by.map(|(said, _)| said),
                }
            })
            .collect()
    }
}

impl Workbench {
    fn how(&mut self) -> &mut How {
        self.changes.bump();
        &mut self.brief.how
    }

    /// Opens how `session`'s character was made, reading its job.
    pub fn open_how_it_was_made(&mut self, session: SessionId) {
        let how = self.how();
        how.open = Some(session);
        how.error = None;
        how.all_tunings = false;
        how.whole_prompt = None;
        if how
            .read
            .as_ref()
            .is_some_and(|read| read.session != session)
        {
            how.read = None;
        }
        self.read_how(session);
    }

    pub fn close_how_it_was_made(&mut self) {
        if self.brief.how.open.is_some() {
            self.how().open = None;
        }
    }

    /// Shows every tuning, or only the changed ones.
    pub fn show_all_tunings(&mut self, all: bool) {
        self.how().all_tunings = all;
    }

    /// Shows `unit`'s whole prompt, or cuts it short again.
    pub fn toggle_whole_prompt(&mut self, unit: JobUnit) {
        let how = self.how();
        how.whole_prompt = (how.whole_prompt != Some(unit)).then_some(unit);
    }

    /// Opens the character job's own panel on the character, in manual
    /// mode, where its settings change.
    pub fn change_how_it_was_made(&mut self) {
        let Some(session) = self.brief.how.open else {
            return;
        };
        if !self.manual_mode() {
            return;
        }
        self.close_how_it_was_made();
        self.close_brief();
        if self.show(session).is_ok() {
            self.open_character_jobs();
        }
    }

    /// The job shown changed, so it is read again.
    pub(crate) fn how_changed(&mut self, session: SessionId) {
        if self.brief.how.open == Some(session) {
            self.read_how(session);
        }
    }

    fn read_how(&mut self, session: SessionId) {
        let how = self.how();
        how.loads += 1;
        let seq = how.loads;
        let ask = |host: &catchlight_editor_server::Editor, command| match host
            .handle(by_person(0, command))
        {
            Reply::Ok { body, .. } => Ok(body),
            Reply::Err { message, .. } => Err(message),
            other => Err(format!("the host answered {other:?}")),
        };
        self.spawn_job_or(
            JobKind::Brief,
            "Reading how it was made",
            Some(session),
            move |host| {
                let job = match ask(host, Command::CharacterJobGet { session })? {
                    ResponseBody::CharacterJob { job } => job,
                    other => return Err(format!("the host answered {other:?}")),
                };
                let brief = match ask(host, Command::BriefGet { session })? {
                    ResponseBody::Brief { brief } => brief,
                    other => return Err(format!("the host answered {other:?}")),
                };
                Ok(Read {
                    session,
                    job,
                    brief,
                })
            },
            move |workbench, read| {
                let how = workbench.how();
                if seq != how.loads {
                    return;
                }
                match read {
                    Ok(read) => {
                        how.read = Some(read);
                        how.error = None;
                    }
                    Err(error) => how.error = Some(error),
                }
            },
            move |workbench, failure| {
                let how = workbench.how();
                if seq == how.loads {
                    how.error = Some(failure);
                }
            },
        );
    }

    /// "How it was made", while it is open.
    #[must_use]
    pub fn how_view(&self) -> Option<HowView> {
        let how = &self.brief.how;
        let session = how.open?;
        let read = how.read.as_ref().filter(|read| read.session == session);
        let manual = self.manual_mode();
        let mut view = HowView {
            title: "How it was made",
            subtitle: self.tab(session).ok().map(|tab| tab.title.clone()),
            intro: if manual {
                "What the character job was asked with. Change it in the character job."
            } else {
                "What your agent chose to make this character with. To change something, tell \
                 your agent in a comment."
            },
            loading: read.is_none() && how.error.is_none(),
            empty: None,
            error: how.error.clone(),
            units_heading: "Pictures and layers",
            units: Vec::new(),
            rig_heading: "Rig",
            rig: Vec::new(),
            tunings_heading: "Tunings".to_owned(),
            tunings: Vec::new(),
            tunings_toggle: None,
            spent: String::new(),
            budget: String::new(),
            change: None,
            close: "Close",
        };
        let Some(read) = read else {
            return Some(view);
        };
        let Some(job) = &read.job else {
            view.empty = Some(
                "This character has no character job: it was not made from a drawing or layers \
                 here.",
            );
            return Some(view);
        };
        let changed = job.rig.tuning.iter().filter(|t| t.value.is_some()).count();
        let total = job.rig.tuning.len();
        view.units = read.units(job, how.whole_prompt);
        view.rig = read.rig(job);
        view.tunings_heading = format!("Tunings · {changed} of {total} changed");
        view.tunings = read.tunings(job, how.all_tunings);
        view.tunings_toggle = Some(if how.all_tunings {
            "Show the changed ones".to_owned()
        } else {
            format!("Show all {total}")
        });
        view.spent = if job.spent.requests == 0 {
            "No paid image requests yet".to_owned()
        } else {
            format!(
                "{} spent, about ${:.2}",
                requests(job.spent.requests),
                job.spent.usd
            )
        };
        view.budget = match (&read.brief, job.budget) {
            (Some(brief), _) => {
                format!("Budget {} · {} left", requests(brief.budget), brief.left())
            }
            (None, Some(budget)) => format!("Budget {}", requests(budget)),
            (None, None) => "No brief sets a budget, so paid requests are not held back".to_owned(),
        };
        view.change = manual.then_some("Change in the character job…");
        Some(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tuning_reads_without_a_float_s_last_digits() {
        assert_eq!(number(0.300_000_000_000_000_04), "0.3");
        assert_eq!(number(2.0), "2");
        assert_eq!(number(-0.0001), "0");
    }
}
