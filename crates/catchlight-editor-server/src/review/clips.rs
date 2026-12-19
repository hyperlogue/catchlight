//! Review clips: the performances an agent writes to show its work, kept
//! with the review and replaced whole by each put.

use std::sync::Arc;

use catchlight_core::{Model, ModelNodeKind};
use catchlight_editor_protocol::*;
use catchlight_extension_animations::Lane;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::EditorError;

use super::state::{Draft, ReviewState, author_of, bounded, key_of, same_author};

/// A review clip's sound: the WAV file as it was put.
pub type Wav = Arc<Vec<u8>>;

/// More than any round shows; past it, remove old clips first.
const MAX_CLIPS: usize = 256;
const MAX_TITLE_BYTES: usize = 80;
const MAX_NOTE_BYTES: usize = 280;
/// About ten minutes, which a 60 Hz simulation from the start still seeks
/// through in seconds.
const MAX_SECONDS: f32 = 600.0;
const MAX_FRAMES: u32 = 36_000;
const MAX_CAMERA_KEYS: usize = 1024;
pub(super) const MAX_SOUND_BYTES: usize = 64 * 1024 * 1024;
const MAX_SESSION_SOUND_BYTES: usize = 512 * 1024 * 1024;
/// The retry keys a clip remembers, newest last.
const MAX_KEYS: usize = 16;
/// The earlier revisions a clip keeps, oldest dropped first: enough for the
/// rounds of one review.
const MAX_OLDER: usize = 16;
/// More than a question needs; a pick is easier among few.
const MAX_OPTIONS: usize = 8;
const MAX_SPOT_PARTS: usize = 64;
/// As many as a spot names.
const MAX_NUDGE_NODES: usize = 64;
/// Every offset of a nudge together; a request's JSON limit is reached
/// about here.
const MAX_NUDGE_VERTICES: usize = 32_768;

/// A retry key and what was put under it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct KeyedPut {
    key: String,
    by: ReviewAuthor,
    digest: String,
}

#[derive(Debug, Clone)]
pub(super) struct StoredClip {
    pub(super) clip: ReviewClip,
    pub(super) keys: Vec<KeyedPut>,
    /// The WAV file; `None` for one a kept review names and nobody has read
    /// yet, or for a clip with no sound.
    pub(super) sound: Option<Wav>,
    /// Earlier revisions, oldest first, so the frames a comment was made on
    /// can be drawn again.
    pub(super) older: Vec<OlderClip>,
}

#[derive(Debug, Clone)]
pub(super) struct OlderClip {
    pub(super) clip: ReviewClip,
    /// As [`StoredClip::sound`].
    pub(super) sound: Option<Wav>,
}

impl StoredClip {
    /// Every revision kept with its sound, oldest first.
    pub(super) fn revisions(&self) -> impl Iterator<Item = (&ReviewClip, Option<&Wav>)> {
        self.older
            .iter()
            .map(|o| (&o.clip, o.sound.as_ref()))
            .chain(std::iter::once((&self.clip, self.sound.as_ref())))
    }
}

/// What a [`Command::ReviewClipPut`] asks for.
pub(super) struct ClipDraft {
    pub(super) clip: Option<u64>,
    pub(super) title: String,
    pub(super) timestep: f32,
    pub(super) length: u32,
    pub(super) lanes: Vec<ClipLane>,
    pub(super) camera: Vec<CameraKey>,
    pub(super) author: ReviewAuthor,
    pub(super) version: Option<u64>,
    pub(super) note: Option<String>,
    pub(super) key: Option<String>,
    pub(super) replays: Option<ClipReplay>,
    pub(super) name: Option<String>,
}

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

/// The lanes as the animations extension reads them, so a lane that would
/// not play is refused here.
pub fn lanes_of(lanes: &[ClipLane]) -> Result<Vec<Lane>, EditorError> {
    if lanes
        .iter()
        .flat_map(|l| &l.keyframes)
        .any(|k| !k.value.is_finite())
    {
        return Err(bad("a keyframe's value is not a finite number"));
    }
    crate::official::reshape(&lanes)
}

/// `None` for a lane naming no target, which a put refuses.
pub(super) fn lane_info(lane: &ClipLane) -> Option<LaneInfo> {
    let target = match lane {
        ClipLane {
            param: Some(param), ..
        } => LaneTargetInfo::Param {
            param: param.clone(),
        },
        ClipLane {
            control: Some(name),
            ..
        } => LaneTargetInfo::Control { name: name.clone() },
        ClipLane {
            expression: Some(name),
            ..
        } => LaneTargetInfo::Expression { name: name.clone() },
        ClipLane {
            viseme: Some(name), ..
        } => LaneTargetInfo::Viseme { name: name.clone() },
        _ => return None,
    };
    Some(LaneInfo {
        target,
        keyframes: lane.keyframes.len() as u32,
    })
}

fn checked(draft: &ClipDraft) -> Result<(), EditorError> {
    if !(draft.timestep.is_finite() && draft.timestep > 0.0) {
        return Err(bad(
            "a review clip's timestep is a positive number of seconds",
        ));
    }
    if draft.length == 0
        || draft.length > MAX_FRAMES
        || draft.length as f32 * draft.timestep > MAX_SECONDS
    {
        return Err(EditorError::Limit {
            resource: "review_clip_frames",
            limit: u64::from(MAX_FRAMES.min((MAX_SECONDS / draft.timestep) as u32)),
            requested: u64::from(draft.length),
        });
    }
    if draft.camera.len() > MAX_CAMERA_KEYS {
        return Err(EditorError::Limit {
            resource: "review_clip_camera_keys",
            limit: MAX_CAMERA_KEYS as u64,
            requested: draft.camera.len() as u64,
        });
    }
    for key in &draft.camera {
        if !(finite(&key.center) && key.height.is_finite() && key.height > 0.0) {
            return Err(bad(
                "a camera key's centre is finite and its height a positive number",
            ));
        }
    }
    if draft.camera.windows(2).any(|w| w[0].frame >= w[1].frame) {
        return Err(bad("camera keys are in frame order, one to a frame"));
    }
    lanes_of(&draft.lanes)?;
    Ok(())
}

/// One line, trimmed; blank is absent.
fn line(what: &str, text: Option<String>, max: usize) -> Result<Option<String>, EditorError> {
    text.filter(|t| !t.trim().is_empty())
        .map(|t| bounded(what, &t, max))
        .transpose()
}

impl ReviewState {
    fn clip_at(&self, id: u64) -> Result<usize, EditorError> {
        self.clips
            .iter()
            .position(|c| c.clip.clip == id)
            .ok_or(EditorError::NoClip(id))
    }

    pub(super) fn stored_clip(&self, id: u64) -> Result<&StoredClip, EditorError> {
        Ok(&self.clips[self.clip_at(id)?])
    }

    /// Clip `id` at `revision`, its latest without one, and its sound when
    /// held in memory.
    pub(super) fn clip_revision(
        &self,
        id: u64,
        revision: Option<u64>,
    ) -> Result<(&ReviewClip, Option<&Wav>), EditorError> {
        let stored = self.stored_clip(id)?;
        let Some(revision) = revision else {
            return Ok((&stored.clip, stored.sound.as_ref()));
        };
        stored
            .revisions()
            .find(|(clip, _)| clip.revision == revision)
            .ok_or_else(|| {
                let first = stored
                    .older
                    .first()
                    .map_or(stored.clip.revision, |o| o.clip.revision);
                bad(format!(
                    "review clip {id} keeps revisions {first} to {}",
                    stored.clip.revision
                ))
            })
    }

    /// What in the review names `version`: a clip written for it, or a
    /// comment pointing at it or offering it.
    pub(crate) fn names_version(&self, version: u64) -> Option<String> {
        if let Some(clip) = self.clips.iter().find(|c| c.clip.version == Some(version)) {
            return Some(format!("review clip {} is written for it", clip.clip.clip));
        }
        self.threads.iter().find_map(|thread| {
            thread
                .comments
                .iter()
                .any(|c| c.version == Some(version) || c.options.contains(&version))
                .then(|| format!("a comment in thread {} points at it", thread.id.0))
        })
    }

    pub(crate) fn clip_list(&self) -> Vec<ReviewClipInfo> {
        self.clips
            .iter()
            .map(|stored| {
                let c = &stored.clip;
                ReviewClipInfo {
                    clip: c.clip,
                    title: c.title.clone(),
                    revision: c.revision,
                    timestep: c.timestep,
                    length: c.length,
                    lanes: c.lanes.iter().filter_map(lane_info).collect(),
                    camera: c.camera.clone(),
                    sound: c.sound,
                    author: c.author.clone(),
                    version: c.version,
                    note: c.note.clone(),
                    replays: c.replays,
                    name: c.name.clone(),
                }
            })
            .collect()
    }

    fn put_digest(scope: &str, content: &serde_json::Value, sound: Option<&[u8]>) -> String {
        let mut hash = Sha256::new();
        let content = content.to_string();
        for part in [
            scope.as_bytes(),
            content.as_bytes(),
            sound.unwrap_or_default(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Writes or replaces a clip; its Id, its revision, and whether anything
    /// changed rather than a keyed put repeating. `sound` is a WAV file.
    pub(super) fn put_clip(
        &mut self,
        mut draft: ClipDraft,
        sound: Option<Vec<u8>>,
    ) -> Result<(u64, u64, bool), EditorError> {
        checked(&draft)?;
        let replacing = draft.clip.map(|id| self.clip_at(id)).transpose()?;
        // A replay stays one, and a library clip keeps its name, when the
        // clip is written again whole.
        if let Some(at) = replacing {
            let was = &self.clips[at].clip;
            draft.replays = draft.replays.or(was.replays);
            draft.name = draft.name.or_else(|| was.name.clone());
        }
        let title = bounded("a review clip's title", &draft.title, MAX_TITLE_BYTES)?;
        if title.contains(['\n', '\r']) {
            return Err(bad("a review clip's title is one line"));
        }
        let note = line("a review clip's note", draft.note, MAX_NOTE_BYTES)?;
        let author = author_of(draft.author)?;
        let key = key_of(draft.key)?;
        let heard = match &sound {
            Some(bytes) => Some(sound_info(bytes)?),
            None => None,
        };
        let content = serde_json::json!({
            "title": title,
            "timestep": draft.timestep,
            "length": draft.length,
            "lanes": draft.lanes,
            "camera": draft.camera,
            "version": draft.version,
            "note": note,
            "replays": draft.replays,
            "name": draft.name,
        });
        let scope = draft
            .clip
            .map_or_else(|| "new".to_owned(), |id| format!("replace {id}"));
        let digest = Self::put_digest(&scope, &content, sound.as_deref());
        if let Some(key) = &key {
            let found = self.clips.iter().find_map(|stored| {
                stored
                    .keys
                    .iter()
                    .find(|k| k.key == *key && same_author(&k.by, &author))
                    .map(|k| (stored, k.digest == digest))
            });
            if let Some((stored, same)) = found {
                if !same {
                    return Err(EditorError::KeyConflict(key.clone()));
                }
                return Ok((stored.clip.clip, stored.clip.revision, false));
            }
        }
        if replacing.is_none() && self.clips.len() >= MAX_CLIPS {
            return Err(EditorError::Limit {
                resource: "review_clips",
                limit: MAX_CLIPS as u64,
                requested: self.clips.len() as u64 + 1,
            });
        }
        if let Some(bytes) = &sound {
            // A replaced revision is kept, sound and all.
            let kept: usize = self
                .clips
                .iter()
                .flat_map(StoredClip::revisions)
                .filter_map(|(c, _)| c.sound)
                .map(|s| s.byte_length as usize)
                .sum();
            if kept + bytes.len() > MAX_SESSION_SOUND_BYTES {
                return Err(EditorError::Limit {
                    resource: "review_session_sound_bytes",
                    limit: MAX_SESSION_SOUND_BYTES as u64,
                    requested: (kept + bytes.len()) as u64,
                });
            }
        }
        let (id, revision, mut keys) = match replacing {
            Some(at) => {
                let was = &self.clips[at];
                (was.clip.clip, was.clip.revision + 1, was.keys.clone())
            }
            None => (self.last_clip + 1, 1, Vec::new()),
        };
        if let Some(key) = key {
            if keys.len() == MAX_KEYS {
                keys.remove(0);
            }
            keys.push(KeyedPut {
                key,
                by: author.clone(),
                digest,
            });
        }
        let mut stored = StoredClip {
            older: Vec::new(),
            clip: ReviewClip {
                clip: id,
                title,
                revision,
                timestep: draft.timestep,
                length: draft.length,
                lanes: draft.lanes,
                camera: draft.camera,
                sound: heard,
                author,
                version: draft.version,
                note,
                replays: draft.replays,
                name: draft.name,
            },
            keys,
            sound: sound.map(Arc::new),
        };
        match replacing {
            Some(at) => {
                let was = &mut self.clips[at];
                let mut older = std::mem::take(&mut was.older);
                if older.len() == MAX_OLDER {
                    older.remove(0);
                }
                older.push(OlderClip {
                    clip: was.clip.clone(),
                    sound: was.sound.clone(),
                });
                stored.older = older;
                self.clips[at] = stored;
            }
            None => {
                self.last_clip = id;
                self.clips.push(stored);
            }
        }
        Ok((id, revision, true))
    }

    /// Refuses a place or options a comment cannot hold, puts a spot's
    /// corners in order, and names the mesh group above each nudged node
    /// of `model`.
    pub(super) fn check_place(
        &self,
        model: &Model,
        draft: &mut Draft,
        author: &ReviewAuthor,
    ) -> Result<(), EditorError> {
        if !draft.options.is_empty() {
            if matches!(author, ReviewAuthor::Human { .. }) {
                return Err(bad(
                    "only an agent offers options; the person picks one with a reply's version",
                ));
            }
            if draft.options.len() > MAX_OPTIONS {
                return Err(EditorError::Limit {
                    resource: "review_comment_options",
                    limit: MAX_OPTIONS as u64,
                    requested: draft.options.len() as u64,
                });
            }
            if (1..draft.options.len()).any(|i| draft.options[..i].contains(&draft.options[i])) {
                return Err(bad("each option is a different version"));
            }
        }
        let Some(place) = &mut draft.place else {
            return Ok(());
        };
        if let Some(moment) = &place.moment {
            let clip = &self.stored_clip(moment.clip)?.clip;
            if moment.revision == 0 || moment.revision > clip.revision {
                return Err(bad(format!(
                    "review clip {} has revisions 1 to {}",
                    clip.clip, clip.revision
                )));
            }
            if !(moment.from.is_finite() && moment.from >= 0.0)
                || moment
                    .to
                    .is_some_and(|to| !(to.is_finite() && to > moment.from))
            {
                return Err(bad(
                    "a moment is seconds from the clip's start, and a span ends after it begins",
                ));
            }
        }
        if let Some(camera) = &place.camera
            && !(finite(&camera.center) && camera.height.is_finite() && camera.height > 0.0)
        {
            return Err(bad(
                "a camera's centre is finite and its height a positive number",
            ));
        }
        let named = place.parts.len() + place.spot.as_ref().map_or(0, |s| s.parts.len());
        if named > MAX_SPOT_PARTS {
            return Err(EditorError::Limit {
                resource: "review_spot_parts",
                limit: MAX_SPOT_PARTS as u64,
                requested: named as u64,
            });
        }
        if let Some(spot) = &mut place.spot {
            if !(finite(&spot.min) && finite(&spot.max)) {
                return Err(bad("a spot's corners are finite"));
            }
            let (min, max) = (spot.min, spot.max);
            spot.min = [min[0].min(max[0]), min[1].min(max[1])];
            spot.max = [min[0].max(max[0]), min[1].max(max[1])];
        }
        if let Some(nudge) = &mut place.nudge {
            check_nudge(nudge)?;
            for nudged in &mut nudge.nodes {
                nudged.approximate_under = mesh_group_above(model, &nudged.node);
            }
        }
        if place.moment.is_none()
            && place.camera.is_none()
            && place.spot.is_none()
            && place.parts.is_empty()
            && place.compare.is_none()
            && place.nudge.is_none()
        {
            draft.place = None;
        }
        Ok(())
    }

    pub(super) fn remove_clip(&mut self, id: u64) -> Result<(), EditorError> {
        let at = self.clip_at(id)?;
        self.clips.remove(at);
        Ok(())
    }
}

fn mesh_group_above(model: &Model, node: &NodeId) -> Option<NodeId> {
    let mut at = model.node(node)?.parent()?.clone();
    loop {
        let above = model.node(&at)?;
        if matches!(above.kind, ModelNodeKind::MeshGroup(_)) {
            return Some(at);
        }
        at = above.parent()?.clone();
    }
}

/// A nudge moves each of its nodes, once each, by finite amounts. Whether
/// the model has them is read when it is drawn: a comment may be about a
/// version's model.
fn check_nudge(nudge: &ReviewNudge) -> Result<(), EditorError> {
    if nudge.nodes.is_empty() {
        return Err(bad("a nudge moves at least one node"));
    }
    if nudge.nodes.len() > MAX_NUDGE_NODES {
        return Err(EditorError::Limit {
            resource: "review_nudge_nodes",
            limit: MAX_NUDGE_NODES as u64,
            requested: nudge.nodes.len() as u64,
        });
    }
    let vertices: usize = nudge.nodes.iter().map(|n| n.offsets.len()).sum();
    if vertices > MAX_NUDGE_VERTICES {
        return Err(EditorError::Limit {
            resource: "review_nudge_vertices",
            limit: MAX_NUDGE_VERTICES as u64,
            requested: vertices as u64,
        });
    }
    for (at, nudged) in nudge.nodes.iter().enumerate() {
        let node = &nudged.node;
        if nudge.nodes[..at].iter().any(|n| n.node == *node) {
            return Err(bad(format!("a nudge names node {node} once")));
        }
        let finite = nudged.offsets.iter().all(|o| finite(o))
            && nudged.translate.is_none_or(|t| finite(&t))
            && nudged.rotate.is_none_or(f32::is_finite)
            && nudged
                .scale
                .is_none_or(|s| finite(&s) && s.iter().all(|f| *f != 0.0));
        if !finite {
            return Err(bad(format!(
                "node {node}'s nudge is finite, and its scale is not zero"
            )));
        }
        if nudged.offsets.is_empty()
            && nudged.translate.is_none()
            && nudged.rotate.is_none()
            && nudged.scale.is_none()
        {
            return Err(bad(format!(
                "node {node}'s nudge moves its vertices or its transform"
            )));
        }
    }
    Ok(())
}

/// What a WAV file holds, refusing one that lip sync cannot read.
pub(super) fn sound_info(bytes: &[u8]) -> Result<ReviewSound, EditorError> {
    if bytes.len() > MAX_SOUND_BYTES {
        return Err(EditorError::Limit {
            resource: "review_sound_bytes",
            limit: MAX_SOUND_BYTES as u64,
            requested: bytes.len() as u64,
        });
    }
    let voice = catchlight_player::read_wav(bytes).map_err(|e| bad(format!("the sound: {e}")))?;
    Ok(ReviewSound {
        byte_length: bytes.len() as u32,
        sample_rate: voice.sample_rate,
        channels: voice.channels,
        duration: voice.duration(),
    })
}
