//! A review clip named by its Id, or by what it is, such as `head` or `use`.

use anyhow::{Result, anyhow, bail};
use catchlight_editor_protocol::{Command, Reply, ResponseBody, ReviewClipInfo, SessionId};

use crate::print::code_name;

/// What `--clip` takes wherever it names a review clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipRef {
    Id(u64),
    /// The clip library's name for it: the newest round's clip of that name.
    Name(String),
}

pub fn parse(text: &str) -> std::result::Result<ClipRef, String> {
    if let Ok(id) = text.parse::<u64>() {
        return Ok(ClipRef::Id(id));
    }
    let named = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if named {
        Ok(ClipRef::Name(text.to_owned()))
    } else {
        Err(format!(
            "{text:?} is no clip: give its Id, or its name such as head, eyes or use"
        ))
    }
}

impl ClipRef {
    /// The Id, reading the clips only when the clip is named.
    pub fn resolve(
        &self,
        session: SessionId,
        send: &mut dyn FnMut(Command) -> Result<Reply>,
    ) -> Result<u64> {
        match self {
            Self::Id(id) => Ok(*id),
            Self::Name(_) => self.among(&list(session, send)?),
        }
    }

    /// The Id among `clips`: a name means the clip of that name written for
    /// the newest version, the newest written when two are.
    pub fn among(&self, clips: &[ReviewClipInfo]) -> Result<u64> {
        let name = match self {
            Self::Id(id) => return Ok(*id),
            Self::Name(name) => name,
        };
        if let Some(found) = clips
            .iter()
            .filter(|c| c.name.as_deref() == Some(name))
            .max_by_key(|c| (c.version, c.clip))
        {
            return Ok(found.clip);
        }
        let newest = clips.iter().filter_map(|c| c.version).max();
        let mut named: Vec<String> = clips
            .iter()
            .filter(|c| c.version == newest)
            .filter_map(|c| Some(format!("{} ({})", c.name.as_deref()?, c.clip)))
            .collect();
        named.dedup();
        if named.is_empty() {
            bail!("no review clip is named {name}; `review clip list` lists them by Id");
        }
        bail!(
            "no review clip is named {name}; the newest round's are {}",
            named.join(", ")
        )
    }
}

/// Every review clip of the session.
pub fn list(
    session: SessionId,
    send: &mut dyn FnMut(Command) -> Result<Reply>,
) -> Result<Vec<ReviewClipInfo>> {
    match send(Command::ReviewClipList { session })? {
        Reply::Ok {
            body: ResponseBody::ReviewClips { clips },
            ..
        } => Ok(clips),
        Reply::Err { code, message, .. } => Err(anyhow!("[{}] {message}", code_name(code))),
        other => bail!("review_clip_list answered {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::ReviewAuthor;

    use super::*;

    fn clip(clip: u64, name: Option<&str>, version: Option<u64>) -> ReviewClipInfo {
        ReviewClipInfo {
            clip,
            title: String::new(),
            revision: 1,
            timestep: 1.0 / 60.0,
            length: 60,
            lanes: Vec::new(),
            camera: Vec::new(),
            sound: None,
            author: ReviewAuthor::Human {
                id: None,
                name: None,
            },
            version,
            note: None,
            replays: None,
            name: name.map(Into::into),
        }
    }

    #[test]
    fn a_clip_is_named_by_its_id_or_by_what_it_is_in_the_newest_round() {
        assert_eq!(parse("12"), Ok(ClipRef::Id(12)));
        assert_eq!(parse("head"), Ok(ClipRef::Name("head".into())));
        assert!(parse("Head sweep").is_err());
        let clips = [
            clip(1, Some("head"), Some(1)),
            clip(2, Some("use"), Some(1)),
            clip(3, Some("head"), Some(2)),
            clip(4, None, Some(2)),
        ];
        assert_eq!(ClipRef::Name("head".into()).among(&clips).unwrap(), 3);
        assert_eq!(
            ClipRef::Name("use".into()).among(&clips).unwrap(),
            2,
            "the newest of that name"
        );
        assert_eq!(ClipRef::Id(4).among(&clips).unwrap(), 4);
        let missing = ClipRef::Name("eyes".into())
            .among(&clips)
            .unwrap_err()
            .to_string();
        assert!(missing.contains("head (3)"), "{missing}");
    }
}
