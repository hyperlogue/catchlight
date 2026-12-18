//! A session's brief, kept with its review as `brief.json` among the
//! model's files: the art the person handed over, their words, what the
//! character is for and the budget of paid image requests its character
//! job may make. Never in the model, and not carried into a fork.

use catchlight_editor_protocol::{BriefArt, BriefInfo, CharacterUse, ClipUse, Event, SessionId};
use serde::{Deserialize, Serialize};

use crate::kept::KeptFiles;
use crate::{Editor, EditorError, character_job};

const BRIEF: &str = "brief.json";
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct Kept {
    format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    art: Option<BriefArt>,
    #[serde(default)]
    words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purpose: Option<CharacterUse>,
    #[serde(default)]
    budget: u32,
    /// Milliseconds since the Unix epoch.
    #[serde(default)]
    changed: u64,
}

/// What a [`catchlight_editor_protocol::Command::BriefSet`] asks for; each
/// `None` is left as it is.
#[derive(Debug, Default)]
pub struct BriefChange {
    pub art: Option<String>,
    pub art_version: Option<u32>,
    pub words: Option<String>,
    pub purpose: Option<CharacterUse>,
    pub budget: Option<u32>,
}

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

fn read(files: &KeptFiles) -> Result<Option<Kept>, EditorError> {
    let Some(bytes) = files.read(BRIEF)? else {
        return Ok(None);
    };
    let kept: Kept = serde_json::from_slice(&bytes)
        .map_err(|e| bad(format!("this model's brief cannot be read: {e}")))?;
    if kept.format > FORMAT {
        return Err(bad(format!(
            "this model's brief was written by a newer Catchlight (format {}; this one reads {FORMAT})",
            kept.format
        )));
    }
    Ok(Some(kept))
}

fn info(files: &KeptFiles, kept: Kept) -> Result<BriefInfo, EditorError> {
    let art_name = match &kept.art {
        Some(art) => character_job::art(files, &art.key, Some(art.version))
            .ok()
            .flatten()
            .and_then(|(_, name)| name),
        None => None,
    };
    Ok(BriefInfo {
        art: kept.art,
        art_name,
        words: kept.words,
        purpose: kept.purpose,
        budget: kept.budget,
        spent: character_job::spent(files)?,
        changed: kept.changed,
    })
}

/// The brief `files` keep, as the protocol tells it.
pub fn brief_of(files: &KeptFiles) -> Result<Option<BriefInfo>, EditorError> {
    read(files)?.map(|kept| info(files, kept)).transpose()
}

/// The budget of the brief `files` keep; `None` without one.
pub fn budget(files: &KeptFiles) -> Result<Option<u32>, EditorError> {
    Ok(read(files)?.map(|kept| kept.budget))
}

/// Why a run asking for `requests` paid requests is refused, when the
/// brief `files` keep leaves fewer; `None` without a brief, which sets no
/// budget. Runs are native.
#[cfg(not(target_arch = "wasm32"))]
pub fn over_budget(
    files: &KeptFiles,
    requests: u32,
    estimate: &str,
) -> Result<Option<String>, EditorError> {
    let Some(kept) = read(files)? else {
        return Ok(None);
    };
    let spent = character_job::spent(files)?;
    let left = kept.budget.saturating_sub(spent);
    if requests <= left {
        return Ok(None);
    }
    Ok(Some(format!(
        "this run asks for {estimate}, and the brief's budget of {} leaves {left} ({spent} \
         spent). Nothing was asked for. The budget is the person's to raise: ask them, with \
         the estimate (`catchlight-editor-cli brief ask-budget` drafts the question)",
        requests_text(kept.budget),
    )))
}

/// "1 paid request", "3 paid requests".
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn requests_text(count: u32) -> String {
    match count {
        1 => "1 paid request".to_owned(),
        n => format!("{n} paid requests"),
    }
}

impl Editor {
    /// The use clip the session's brief names, or why there is none.
    pub(crate) fn brief_use(&self, session: SessionId) -> Result<ClipUse, EditorError> {
        let purpose =
            self.with_session(session, |s| Ok(read(&s.files)?.and_then(|b| b.purpose)))?;
        match purpose {
            Some(purpose) => purpose.clip_use().ok_or_else(|| {
                bad("the brief's use is other: name the use clip's, streaming, game or video")
            }),
            None => Err(bad(
                "the session's brief names no use: name the use clip's, streaming, game or video",
            )),
        }
    }

    pub(crate) fn set_brief(
        &self,
        session: SessionId,
        change: BriefChange,
    ) -> Result<BriefInfo, EditorError> {
        if let Some(words) = &change.words
            && words.len() > BriefInfo::MAX_WORDS
        {
            return Err(bad(format!(
                "a brief's words are a few words, at most {} bytes",
                BriefInfo::MAX_WORDS
            )));
        }
        if change.art.is_none() && change.art_version.is_some() {
            return Err(bad("`art_version` goes with `art`"));
        }
        let now = (self.clock)();
        let brief = self.with_session(session, |s| {
            s.writable()?;
            let mut kept = read(&s.files)?.unwrap_or_default();
            kept.format = FORMAT;
            if let Some(key) = &change.art {
                let (version, _) = character_job::art(&s.files, key, change.art_version)?
                    .ok_or_else(|| match change.art_version {
                        Some(version) => bad(format!("the job has no {key} {version}")),
                        None => bad(format!("the job holds no {key} yet")),
                    })?;
                let key = if key == "layers" { "layers/" } else { key };
                kept.art = Some(BriefArt {
                    key: key.to_owned(),
                    version,
                });
            }
            if let Some(words) = change.words {
                words.trim().clone_into(&mut kept.words);
            }
            if let Some(purpose) = change.purpose {
                kept.purpose = Some(purpose);
            }
            if let Some(budget) = change.budget {
                kept.budget = budget;
            }
            kept.changed = now;
            let bytes = serde_json::to_vec_pretty(&kept).map_err(|e| bad(e.to_string()))?;
            s.files.write(BRIEF, bytes)?;
            s.hand_files_to_project();
            info(&s.files, kept)
        })?;
        self.notify(Event::ReviewChanged { session });
        Ok(brief)
    }
}
