//! The kept review document, and what the session's files hold of it.

use std::collections::BTreeMap;
use std::io;

use catchlight_core::Model;
use catchlight_editor_protocol::*;
use serde::{Deserialize, Serialize};

use crate::kept::KeptFiles;

use super::clips::{KeyedPut, OlderClip, StoredClip};
use super::images::{Image, image_name, media_type_named};
use super::state::{Keyed, ReviewState, Thread};

const DOCUMENT_VERSION: u32 = 2;
pub(super) const DOCUMENT: &str = "review.json";

/// Each review clip is kept in a file of its own, its sound beside it, so a
/// comment rewrites no clip.
fn clip_name(id: u64) -> String {
    format!("clips/{id}.json")
}

pub(super) fn sound_name(id: u64) -> String {
    format!("clips/{id}.wav")
}

/// The sound of an earlier revision, beside the latest's.
pub(super) fn older_sound_name(id: u64, revision: u64) -> String {
    format!("clips/{id}.r{revision}.wav")
}

pub(super) fn kept_image(files: &KeptFiles, name: &str) -> io::Result<Vec<u8>> {
    let bytes = files.read(name)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("review image {name} is missing"),
        )
    })?;
    Ok(bytes.to_vec())
}

/// The part of a review that outlives the session. Agents, claims and held
/// images are the session's own.
#[derive(Serialize, Deserialize)]
pub(super) struct Document {
    version: u32,
    last_thread: u64,
    last_comment: u64,
    last_image: u64,
    threads: Vec<DocumentThread>,
    /// Kept so a thread written against a rename the model file never saw
    /// still finds its target ([`ReviewState::follow_model`]).
    #[serde(default)]
    renames: Vec<Rename>,
    #[serde(default)]
    last_clip: u64,
}

#[derive(Serialize, Deserialize)]
struct DocumentClip {
    #[serde(flatten)]
    clip: ReviewClip,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keys: Vec<KeyedPut>,
    /// Earlier revisions, oldest first; each one's sound is kept under
    /// [`older_sound_name`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    older: Vec<ReviewClip>,
}

#[derive(Serialize, Deserialize)]
struct DocumentThread {
    thread: ThreadId,
    target: ReviewTarget,
    status: ThreadStatus,
    #[serde(default)]
    pose: Vec<ParamPose>,
    comments: Vec<ReviewComment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keys: Vec<Keyed>,
}

fn bad_document(why: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

impl ReviewState {
    const fn blank(&self) -> bool {
        self.threads.is_empty()
            && self.clips.is_empty()
            && self.last_clip == 0
            && self.last_thread == 0
            && self.last_comment == 0
            && self.last_claimed_image == 0
    }

    fn document(&self) -> io::Result<Vec<u8>> {
        let document = Document {
            version: DOCUMENT_VERSION,
            last_thread: self.last_thread,
            last_comment: self.last_comment,
            last_image: self.last_claimed_image,
            threads: self
                .threads
                .iter()
                .map(|t| DocumentThread {
                    thread: t.id,
                    target: t.target.clone(),
                    status: t.status,
                    pose: t.pose.clone(),
                    comments: t.comments.clone(),
                    keys: t.keys.clone(),
                })
                .collect(),
            renames: self.renames.clone(),
            last_clip: self.last_clip,
        };
        serde_json::to_vec_pretty(&document).map_err(bad_document)
    }

    fn from_document(bytes: &[u8]) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let Versioned { version } = serde_json::from_slice(bytes).map_err(bad_document)?;
        if version != DOCUMENT_VERSION {
            return Err(bad_document(format!(
                "review document version {version}; this editor reads version {DOCUMENT_VERSION}"
            )));
        }
        let document: Document = serde_json::from_slice(bytes).map_err(bad_document)?;
        let mut images = BTreeMap::new();
        for image in document
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .flat_map(|c| &c.images)
        {
            let media_type = media_type_named(&image.media_type).ok_or_else(|| {
                bad_document(format!(
                    "review image {} has type {:?}",
                    image.image, image.media_type
                ))
            })?;
            images.insert(
                image.image,
                Image {
                    media_type,
                    byte_length: image.byte_length as usize,
                    bytes: None,
                },
            );
        }
        Ok(Self {
            threads: document
                .threads
                .into_iter()
                .map(|t| Thread {
                    id: t.thread,
                    target: t.target,
                    status: t.status,
                    pose: t.pose,
                    comments: t.comments,
                    claim: None,
                    keys: t.keys,
                })
                .collect(),
            last_thread: document.last_thread,
            last_comment: document.last_comment,
            last_image: document.last_image,
            last_claimed_image: document.last_image,
            images,
            renames: document.renames,
            last_clip: document.last_clip,
            ..Self::default()
        })
    }

    /// The clips `files` keep, oldest first; their sounds are read when
    /// asked for.
    fn kept_clips(files: &KeptFiles) -> io::Result<Vec<StoredClip>> {
        let names: Vec<String> = files
            .files()
            .names()
            .filter(|name| name.starts_with("clips/") && name.ends_with(".json"))
            .map(str::to_owned)
            .collect();
        let mut clips = Vec::with_capacity(names.len());
        for name in names {
            let Some(bytes) = files.read(&name)? else {
                continue;
            };
            let kept: DocumentClip =
                serde_json::from_slice(&bytes).map_err(|e| bad_document(format!("{name}: {e}")))?;
            if clip_name(kept.clip.clip) != name {
                return Err(bad_document(format!(
                    "{name} holds review clip {}",
                    kept.clip.clip
                )));
            }
            clips.push(StoredClip {
                clip: kept.clip,
                keys: kept.keys,
                sound: None,
                older: kept
                    .older
                    .into_iter()
                    .map(|clip| OlderClip { clip, sound: None })
                    .collect(),
            });
        }
        clips.sort_by_key(|c| c.clip.clip);
        Ok(clips)
    }

    fn clip_document(stored: &StoredClip) -> io::Result<Vec<u8>> {
        serde_json::to_vec_pretty(&DocumentClip {
            clip: stored.clip.clone(),
            keys: stored.keys.clone(),
            older: stored.older.iter().map(|o| o.clip.clone()).collect(),
        })
        .map_err(bad_document)
    }

    /// Every image a comment holds, by the name of the file it is kept in.
    fn claimed(&self) -> BTreeMap<u64, String> {
        self.images
            .iter()
            .filter(|(id, _)| !self.held.contains(id))
            .map(|(id, image)| (*id, image_name(*id, image.media_type)))
            .collect()
    }
}

/// What the session's files are known to hold of its review.
#[derive(Debug, Default)]
pub struct ReviewKeeping {
    /// The document as last read or written; `None` forces the next write.
    written: Option<Vec<u8>>,
    /// The [`ReviewState::generation`] `written` holds.
    generation: Option<u64>,
    stored: BTreeMap<u64, String>,
    /// Each kept clip's revision.
    clips: BTreeMap<u64, u64>,
    /// The earlier revisions whose sounds the files hold, by clip.
    older_sounds: BTreeMap<u64, Vec<u64>>,
    /// Set when the kept review could not be read. Nothing is written while
    /// it stands, so the file a person may still want is never replaced.
    pub(super) unreadable: Option<String>,
}

impl ReviewKeeping {
    /// The review `files` hold. A review that cannot be read never blocks
    /// opening its model.
    pub(crate) fn open(files: &KeptFiles, model: &Model) -> (ReviewState, Self) {
        let read = files.read(DOCUMENT).and_then(|found| match found {
            Some(bytes) => {
                let mut state = ReviewState::from_document(&bytes)
                    .map_err(|e| bad_document(format!("{DOCUMENT}: {e}")))?;
                state.clips = ReviewState::kept_clips(files)?;
                Ok(Some((state, bytes.to_vec())))
            }
            None => Ok(None),
        });
        match read {
            Ok(None) => Default::default(),
            Ok(Some((mut state, bytes))) => {
                // Read before following the model: targets that moved are
                // what the next write keeps.
                let generation = Some(state.generation);
                state.follow_model(model);
                let stored = state.claimed();
                let clips = state
                    .clips
                    .iter()
                    .map(|c| (c.clip.clip, c.clip.revision))
                    .collect();
                let older_sounds = state
                    .clips
                    .iter()
                    .map(|c| (c.clip.clip, older_with_sound(c)))
                    .collect();
                (
                    state,
                    Self {
                        written: Some(bytes),
                        generation,
                        stored,
                        clips,
                        older_sounds,
                        unreadable: None,
                    },
                )
            }
            Err(e) => (
                ReviewState::default(),
                Self {
                    unreadable: Some(e.to_string()),
                    ..Self::default()
                },
            ),
        }
    }

    pub(crate) fn unreadable(&self) -> Option<&str> {
        self.unreadable.as_deref()
    }

    /// Brings `files` to `next`, writing only when what they hold differs.
    pub(crate) fn write(&mut self, files: &mut KeptFiles, next: &ReviewState) -> io::Result<()> {
        if self.unreadable.is_some() || self.generation == Some(next.generation) {
            return Ok(());
        }
        if self.written.is_none() && next.blank() {
            return Ok(());
        }
        let document = next.document()?;
        let clips: BTreeMap<u64, u64> = next
            .clips
            .iter()
            .map(|c| (c.clip.clip, c.clip.revision))
            .collect();
        if clips != self.clips {
            self.write_clips(files, next, clips)?;
        }
        if self.written.as_deref() == Some(document.as_slice()) {
            self.generation = Some(next.generation);
            return Ok(());
        }
        let claimed = next.claimed();
        for (id, name) in &claimed {
            if self.stored.contains_key(id) {
                continue;
            }
            let bytes = next
                .images
                .get(id)
                .and_then(|image| image.bytes.as_ref())
                .ok_or_else(|| bad_document(format!("review image {id} has no bytes to keep")))?;
            files.write(name, bytes.as_slice())?;
        }
        files.write(DOCUMENT, document.as_slice())?;
        for (id, name) in &self.stored {
            if !claimed.contains_key(id) {
                files.delete(name);
            }
        }
        self.stored = claimed;
        self.written = Some(document);
        self.generation = Some(next.generation);
        Ok(())
    }

    /// Writes each clip whose revision `files` lack, and deletes each clip
    /// `next` no longer has.
    fn write_clips(
        &mut self,
        files: &mut KeptFiles,
        next: &ReviewState,
        clips: BTreeMap<u64, u64>,
    ) -> io::Result<()> {
        for stored in &next.clips {
            let id = stored.clip.clip;
            if self.clips.get(&id) == Some(&stored.clip.revision) {
                continue;
            }
            // Before the latest's sound is replaced: it may be the one an
            // earlier revision now keeps.
            self.write_older_sounds(files, stored)?;
            files.write(&clip_name(id), ReviewState::clip_document(stored)?)?;
            match (&stored.clip.sound, &stored.sound) {
                (Some(_), Some(bytes)) => files.write(&sound_name(id), bytes.as_slice())?,
                (Some(_), None) => {
                    return Err(bad_document(format!(
                        "review clip {id} has no sound to keep"
                    )));
                }
                (None, _) => files.delete(&sound_name(id)),
            }
        }
        for id in self.clips.keys() {
            if !clips.contains_key(id) {
                files.delete(&clip_name(*id));
                files.delete(&sound_name(*id));
                for revision in self.older_sounds.remove(id).unwrap_or_default() {
                    files.delete(&older_sound_name(*id, revision));
                }
            }
        }
        self.clips = clips;
        Ok(())
    }

    /// Writes the sound of each earlier revision of `stored` the files lack,
    /// and deletes those of revisions no longer kept.
    fn write_older_sounds(&mut self, files: &mut KeptFiles, stored: &StoredClip) -> io::Result<()> {
        let id = stored.clip.clip;
        let had = self.older_sounds.remove(&id).unwrap_or_default();
        let latest_kept = self.clips.get(&id).copied();
        for older in &stored.older {
            let revision = older.clip.revision;
            if older.clip.sound.is_none() || had.contains(&revision) {
                continue;
            }
            let bytes = match &older.sound {
                Some(bytes) => bytes.to_vec(),
                None if latest_kept == Some(revision) => kept_image(files, &sound_name(id))?,
                None => {
                    return Err(bad_document(format!(
                        "review clip {id} revision {revision} has no sound to keep"
                    )));
                }
            };
            files.write(&older_sound_name(id, revision), bytes.as_slice())?;
        }
        let now = older_with_sound(stored);
        for revision in had {
            if !now.contains(&revision) {
                files.delete(&older_sound_name(id, revision));
            }
        }
        self.older_sounds.insert(id, now);
        Ok(())
    }
}

/// The earlier revisions of `stored` that have a sound.
fn older_with_sound(stored: &StoredClip) -> Vec<u64> {
    stored
        .older
        .iter()
        .filter(|o| o.clip.sound.is_some())
        .map(|o| o.clip.revision)
        .collect()
}
