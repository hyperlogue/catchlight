//! `review_clip_make`: clips from the clip library put for a version, and
//! the clips the person commented on put again for a new one.

use std::collections::BTreeMap;

use catchlight_core::Model;
use catchlight_editor_protocol::*;
use sha2::{Digest, Sha256};

use crate::clip_library::{self, Cast, Made};
use crate::session::Captured;
use crate::{Editor, EditorError};

use super::clips::{ClipDraft, lane_info};
use super::state::ReviewState;

/// The clips a replay puts again, each with the threads that commented on
/// it, and what it skips.
type Replays = (Vec<(u64, Vec<ThreadId>)>, Vec<SkippedClip>);

/// Which clips a replay puts again.
struct Asked<'a> {
    named: &'a [u64],
    commented: bool,
    all: bool,
}

/// Replays a chain longer than this are not followed back further.
const MAX_CHAIN: usize = 256;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// A put's retry key: the recipe's name, the version and what is put, so
/// making the same clip again finds it and a changed one is written anew.
fn key_of(made: &Made, version: Option<u64>, sound: Option<&[u8]>) -> String {
    let content = serde_json::json!({
        "title": made.title,
        "timestep": made.timestep,
        "length": made.length,
        "lanes": made.lanes,
        "camera": made.camera,
        "note": made.note,
    })
    .to_string();
    let mut hash = Sha256::new();
    for part in [content.as_bytes(), sound.unwrap_or_default()] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    let digest: String = hash.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let version = version.map_or_else(|| "live".to_owned(), |v| format!("v{v}"));
    format!("make:{}:{version}:{digest}", made.name)
}

fn listed(made: &Made, version: Option<u64>, sound: bool, tracked: Option<f32>) -> MadeClip {
    MadeClip {
        tracked,
        name: made.name.clone(),
        clip: None,
        revision: None,
        wrote: false,
        title: made.title.clone(),
        timestep: made.timestep,
        length: made.length,
        lanes: made.lanes.iter().filter_map(lane_info).collect(),
        camera: made.camera.clone(),
        cell: made.cell,
        sound,
        version,
        note: made.note.clone(),
        marks: made.marks.clone(),
        replays: None,
        threads: Vec::new(),
    }
}

/// The standard clip `clip` is, by its name.
fn standard_of(clip: &ReviewClip) -> Option<StandardClip> {
    let name = clip.name.as_deref()?;
    StandardClip::ALL.into_iter().find(|c| c.name() == name)
}

/// The moments worth a frame of a standard clip, and its sheet's cell, as
/// the library makes it for `cast`, when that plays as long as `clip`.
fn library_marks(cast: &Cast, clip: &ReviewClip) -> Option<(Vec<ClipMark>, [u32; 2])> {
    let made = clip_library::standard(cast, standard_of(clip)?).ok()?;
    (made.length == clip.length).then_some((made.marks, made.cell))
}

impl ReviewState {
    /// The clip `id` replays, and the one that replays, back to the first.
    fn origin(&self, mut id: u64) -> u64 {
        for _ in 0..MAX_CHAIN {
            match self.stored_clip(id).ok().and_then(|c| c.clip.replays) {
                Some(replayed) if self.stored_clip(replayed.clip).is_ok() => id = replayed.clip,
                _ => break,
            }
        }
        id
    }

    /// The open threads with a person's sent comment at a moment of each
    /// clip, by clip.
    fn commented(&self) -> BTreeMap<u64, Vec<ThreadId>> {
        let mut found: BTreeMap<u64, Vec<ThreadId>> = BTreeMap::new();
        for thread in self
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Open)
        {
            for comment in &thread.comments {
                let by_person = matches!(comment.author, ReviewAuthor::Human { .. });
                let moment = comment.place.as_ref().and_then(|p| p.moment);
                if let (true, Some(moment)) = (by_person, moment)
                    && comment.delivery != ReviewDelivery::Unsent
                    && self.stored_clip(moment.clip).is_ok()
                {
                    let threads = found.entry(moment.clip).or_default();
                    if !threads.contains(&thread.id) {
                        threads.push(thread.id);
                    }
                }
            }
        }
        found
    }

    /// What a replay for `version` puts again, oldest first: for each clip
    /// named, commented on or, with `all`, written for an older version,
    /// the newest of it and the clips replaying it,
    /// with the open threads whose person's comments name them; and what it
    /// skips, already written for the version.
    fn to_replay(&self, asked: &Asked<'_>, version: u64) -> Result<Replays, EditorError> {
        let threads = self.commented();
        let mut wanted: Vec<u64> = Vec::new();
        for &id in asked.named {
            self.stored_clip(id)?;
            wanted.push(id);
        }
        if asked.commented {
            wanted.extend(threads.keys());
        }
        if asked.all {
            // Every clip written for an older version, each followed to
            // its latest replay below: a round that replayed only some
            // leaves the rest to the round before it.
            wanted.extend(
                self.clips
                    .iter()
                    .filter(|c| c.clip.version.is_some_and(|v| v < version))
                    .map(|c| c.clip.clip),
            );
        }
        let mut by_origin: BTreeMap<u64, Vec<ThreadId>> = BTreeMap::new();
        for id in wanted {
            let named = by_origin.entry(self.origin(id)).or_default();
            for thread in threads.get(&id).into_iter().flatten() {
                if !named.contains(thread) {
                    named.push(*thread);
                }
            }
        }
        let mut replays = Vec::new();
        let mut skipped = Vec::new();
        for (origin, mut named) in by_origin {
            let chain: Vec<&ReviewClip> = self
                .clips
                .iter()
                .map(|c| &c.clip)
                .filter(|c| self.origin(c.clip) == origin)
                .collect();
            let newest = chain.iter().map(|c| c.clip).max().unwrap_or(origin);
            let done = chain.iter().find(|c| c.version == Some(version));
            match done {
                Some(done) => skipped.push(SkippedClip {
                    name: format!("clip {origin}"),
                    why: if done.clip == origin {
                        format!("already for version {version}")
                    } else {
                        format!("replayed for version {version} as clip {}", done.clip)
                    },
                }),
                None => {
                    named.sort_unstable_by_key(|t| t.0);
                    replays.push((newest, named));
                }
            }
        }
        replays.sort_unstable_by_key(|(id, _)| *id);
        Ok((replays, skipped))
    }
}

impl Editor {
    /// Frames each clip's camera on the subject it framed on the model it
    /// was written for, as `version`'s model has it, so a re-rig that moves
    /// or resizes the character keeps the shot.
    fn refit_cameras<T, U>(
        &self,
        session: SessionId,
        version: u64,
        copies: &mut [(ReviewClip, T, U)],
    ) -> Result<(), EditorError> {
        let mut casts: BTreeMap<u64, Cast> = BTreeMap::new();
        let mut cast = |at: u64| -> Result<Cast, EditorError> {
            if let Some(cast) = casts.get(&at) {
                return Ok(cast.clone());
            }
            let cast = Cast::of(&self.made_from(session, Some(at))?);
            casts.insert(at, cast.clone());
            Ok(cast)
        };
        let new = cast(version)?;
        for (clip, ..) in copies.iter_mut() {
            let Some(old) = clip.version.filter(|v| *v != version) else {
                continue;
            };
            let Ok(old) = cast(old) else {
                continue;
            };
            clip.camera = new.refit(&old, &clip.camera);
        }
        Ok(())
    }

    /// The model clips are made from: the version's, or the live one.
    fn made_from(&self, session: SessionId, version: Option<u64>) -> Result<Model, EditorError> {
        match version {
            Some(version) => {
                let (_, bytes) =
                    self.with_session(session, |s| s.versions.bytes(&s.files, version))?;
                Ok(Model::from_clm_bytes(&bytes)?)
            }
            None => self.with_session(session, |s| Ok(s.model.clone())),
        }
    }

    /// A clip following `video`, as a video recipe asks, with the sound it
    /// carries and the share of frames a face was tracked in.
    #[cfg(all(feature = "tracking", not(target_arch = "wasm32")))]
    fn follow_video(
        &self,
        session: SessionId,
        version: Option<u64>,
        recipe: &ClipRecipe,
        video: &[u8],
    ) -> Result<(Made, Option<Vec<u8>>, f32), EditorError> {
        let ClipRecipe::Video {
            title,
            from,
            to,
            face,
            body,
            sound,
        } = recipe
        else {
            return Err(bad("not a video recipe"));
        };
        if !face && !body {
            return Err(bad("a video clip follows the face, the body or both"));
        }
        let followed = crate::video::follow(video, *from, *to, *sound)?;
        let voice = followed
            .sound
            .as_deref()
            .map(catchlight_player::read_wav)
            .transpose()
            .map_err(|e| bad(format!("the video's sound: {e}")))?;
        let cast = Cast::of(&self.made_from(session, version)?);
        let (made, tracked) = clip_library::video(
            &cast,
            &followed.seen,
            followed.seconds,
            clip_library::Parts {
                face: *face,
                body: *body,
            },
            voice.as_ref(),
            title.as_deref(),
            followed.span,
        )?;
        Ok((made, followed.sound, tracked))
    }

    #[cfg(not(all(feature = "tracking", not(target_arch = "wasm32"))))]
    fn follow_video(
        &self,
        _session: SessionId,
        _version: Option<u64>,
        _recipe: &ClipRecipe,
        _video: &[u8],
    ) -> Result<(Made, Option<Vec<u8>>, f32), EditorError> {
        Err(bad(
            "this editor host cannot follow a video: it runs in a browser, or was built \
             without face tracking (the editor server's `tracking` feature)",
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the command's fields and its two attachments"
    )]
    pub(super) fn make_clips(
        &self,
        session: SessionId,
        recipe: ClipRecipe,
        author: ReviewAuthor,
        version: Option<u64>,
        dry_run: bool,
        sound: Option<Vec<u8>>,
        video: Option<Vec<u8>>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let version = match version {
            Some(version) => {
                self.check_version(session, Some(version))?;
                Some(version)
            }
            None => self.with_session(session, |s| Ok(s.versions.newest()))?,
        };
        let voice = || {
            sound
                .as_deref()
                .map(catchlight_player::read_wav)
                .transpose()
                .map_err(|e| bad(format!("the sound: {e}")))
        };
        if video.is_some() && !matches!(recipe, ClipRecipe::Video { .. }) {
            return Err(bad("only a video clip takes the attachment \"video\""));
        }
        let (made, skipped, followed) = match recipe {
            ClipRecipe::Replay {
                clips,
                commented,
                all,
            } => {
                if sound.is_some() {
                    return Err(bad("a replay carries each clip's own sound; send none"));
                }
                let version =
                    version.ok_or_else(|| bad("a replay is for a version; save one first"))?;
                let asked = Asked {
                    named: &clips,
                    commented,
                    all,
                };
                return self.replay(session, &asked, version, author, dry_run);
            }
            ClipRecipe::Standard { only } => {
                if sound.is_some() {
                    return Err(bad("the standard clips take no sound"));
                }
                let cast = Cast::of(&self.made_from(session, version)?);
                let mut made = Vec::new();
                let mut skipped = Vec::new();
                let asked = |c: &StandardClip| only.is_empty() || only.contains(c);
                for which in StandardClip::ALL.into_iter().filter(asked) {
                    match clip_library::standard(&cast, which) {
                        Ok(clip) => made.push(clip),
                        Err(why) => skipped.push(SkippedClip {
                            name: which.name().to_owned(),
                            why,
                        }),
                    }
                }
                (made, skipped, None)
            }
            ClipRecipe::Talk {
                title,
                text,
                expressions,
            } => {
                let voice = voice()?
                    .ok_or_else(|| bad("a talk clip needs the attachment \"sound\", a WAV file"))?;
                let cast = Cast::of(&self.made_from(session, version)?);
                let made = clip_library::talk(
                    &cast,
                    &voice,
                    title.as_deref(),
                    text.as_deref(),
                    &expressions,
                )?;
                (vec![made], Vec::new(), None)
            }
            ClipRecipe::Use { seconds } => {
                let voice = voice()?;
                let cast = Cast::of(&self.made_from(session, version)?);
                let made = clip_library::use_clip(&cast, seconds, voice.as_ref())?;
                (vec![made], Vec::new(), None)
            }
            ClipRecipe::Video { .. } => {
                if sound.is_some() {
                    return Err(bad(
                        "a video clip takes its sound from the video; send none, and ask \
                         for it with sound",
                    ));
                }
                let video = video.as_deref().ok_or_else(|| {
                    bad("a video clip needs the attachment \"video\", the video to follow")
                })?;
                let (made, carried, tracked) =
                    self.follow_video(session, version, &recipe, video)?;
                (vec![made], Vec::new(), Some((carried, tracked)))
            }
        };
        let (sound, tracked) = match followed {
            Some((carried, tracked)) => (carried, Some(tracked)),
            None => (sound, None),
        };
        if dry_run {
            return self.with_session_captured(session, |_| {
                Ok(ResponseBody::ReviewClipsMade {
                    clips: made
                        .iter()
                        .map(|m| listed(m, version, sound.is_some(), tracked))
                        .collect(),
                    skipped: skipped.clone(),
                })
            });
        }
        self.review_session(session, |review, _, _| {
            let mut clips = Vec::with_capacity(made.len());
            let mut changed = false;
            for made in &made {
                let key = key_of(made, version, sound.as_deref());
                let draft = ClipDraft {
                    clip: None,
                    title: made.title.clone(),
                    timestep: made.timestep,
                    length: made.length,
                    lanes: made.lanes.clone(),
                    camera: made.camera.clone(),
                    author: author.clone(),
                    version,
                    note: made.note.clone(),
                    key: Some(key),
                    replays: None,
                    name: Some(made.name.clone()),
                };
                let (clip, revision, wrote) = review.put_clip(draft, sound.clone())?;
                changed |= wrote;
                clips.push(MadeClip {
                    clip: Some(clip),
                    revision: Some(revision),
                    wrote,
                    ..listed(made, version, sound.is_some(), tracked)
                });
            }
            Ok((
                ResponseBody::ReviewClipsMade {
                    clips,
                    skipped: skipped.clone(),
                },
                changed,
            ))
        })
    }

    /// Puts each of `clips` again for `version` in its place; see
    /// [`Command::ReviewClipMove`].
    pub(super) fn move_clips(
        &self,
        session: SessionId,
        clips: &[u64],
        version: u64,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        self.check_version(session, Some(version))?;
        let mut copies = self.with_session(session, |s| {
            clips
                .iter()
                .map(|&id| {
                    let (clip, sound) = Self::review_clip(s, id, None)?;
                    Ok((clip, sound, ()))
                })
                .collect::<Result<Vec<_>, EditorError>>()
        })?;
        let new = Cast::of(&self.made_from(session, Some(version))?);
        let mut casts: BTreeMap<u64, Option<Cast>> = BTreeMap::new();
        let mut remade: BTreeMap<u64, Made> = BTreeMap::new();
        for (clip, ..) in &copies {
            let (Some(which), Some(old)) = (standard_of(clip), clip.version) else {
                continue;
            };
            let old = casts.entry(old).or_insert_with(|| {
                self.made_from(session, Some(old))
                    .ok()
                    .map(|model| Cast::of(&model))
            });
            let as_made = old.as_ref().is_some_and(|old| {
                clip_library::standard(old, which)
                    .is_ok_and(|made| made.lanes == clip.lanes && made.length == clip.length)
            });
            if as_made && let Ok(made) = clip_library::standard(&new, which) {
                remade.insert(clip.clip, made);
            }
        }
        self.refit_cameras(session, version, &mut copies)?;
        self.review_session(session, |review, _, _| {
            let mut out = Vec::with_capacity(copies.len());
            let mut changed = false;
            for (clip, sound, ()) in &copies {
                let made = remade.get(&clip.clip);
                let lanes = made.map_or(&clip.lanes, |m| &m.lanes);
                let draft = ClipDraft {
                    clip: Some(clip.clip),
                    title: made.map_or_else(|| clip.title.clone(), |m| m.title.clone()),
                    timestep: made.map_or(clip.timestep, |m| m.timestep),
                    length: made.map_or(clip.length, |m| m.length),
                    lanes: lanes.clone(),
                    camera: made.map_or_else(|| clip.camera.clone(), |m| m.camera.clone()),
                    author: clip.author.clone(),
                    version: Some(version),
                    note: made.map_or_else(|| clip.note.clone(), |m| m.note.clone()),
                    key: Some(format!("move:{}:v{version}", clip.clip)),
                    replays: clip.replays,
                    name: clip.name.clone(),
                };
                let title = draft.title.clone();
                let camera = draft.camera.clone();
                let (timestep, length, note) = (draft.timestep, draft.length, draft.note.clone());
                let sound_bytes = sound.as_ref().map(|bytes| bytes.to_vec());
                let (id, revision, wrote) = review.put_clip(draft, sound_bytes)?;
                changed |= wrote;
                let (marks, cell) = match made {
                    Some(made) => (made.marks.clone(), made.cell),
                    None => library_marks(&new, clip).unwrap_or((Vec::new(), [768, 768])),
                };
                out.push(MadeClip {
                    name: clip.name.clone().unwrap_or_else(|| "clip".to_owned()),
                    clip: Some(id),
                    revision: Some(revision),
                    wrote,
                    title,
                    timestep,
                    length,
                    lanes: lanes.iter().filter_map(lane_info).collect(),
                    camera,
                    cell,
                    sound: clip.sound.is_some(),
                    version: Some(version),
                    note,
                    marks,
                    replays: clip.replays,
                    threads: Vec::new(),
                    tracked: None,
                });
            }
            Ok((
                ResponseBody::ReviewClipsMade {
                    clips: out,
                    skipped: Vec::new(),
                },
                changed,
            ))
        })
    }

    fn replay(
        &self,
        session: SessionId,
        asked: &Asked<'_>,
        version: u64,
        author: ReviewAuthor,
        dry_run: bool,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if asked.named.is_empty() && !asked.commented && !asked.all {
            return Err(bad(
                "name the clips to replay, or replay the ones the person commented on, or all",
            ));
        }
        let (mut copies, skipped) = self.with_session(session, |s| {
            let (wanted, skipped) = s.review.to_replay(asked, version)?;
            let copies = wanted
                .into_iter()
                .map(|(id, threads)| {
                    let (clip, sound) = Self::review_clip(s, id, None)?;
                    Ok((clip, sound, threads))
                })
                .collect::<Result<Vec<_>, EditorError>>()?;
            Ok((copies, skipped))
        })?;
        self.refit_cameras(session, version, &mut copies)?;
        let cast = Cast::of(&self.made_from(session, Some(version))?);
        let shown = |clip: &ReviewClip, threads: &[ThreadId]| MadeClip {
            name: clip.name.clone().unwrap_or_else(|| "replay".to_owned()),
            clip: None,
            revision: None,
            wrote: false,
            title: clip.title.clone(),
            timestep: clip.timestep,
            length: clip.length,
            lanes: clip.lanes.iter().filter_map(lane_info).collect(),
            camera: clip.camera.clone(),
            cell: library_marks(&cast, clip).map_or([768, 768], |(_, cell)| cell),
            sound: clip.sound.is_some(),
            version: Some(version),
            note: clip.note.clone(),
            marks: library_marks(&cast, clip).map_or_else(Vec::new, |(marks, _)| marks),
            replays: Some(ClipReplay {
                clip: clip.clip,
                revision: clip.revision,
            }),
            threads: threads.to_vec(),
            tracked: None,
        };
        if dry_run {
            return self.with_session_captured(session, |_| {
                Ok(ResponseBody::ReviewClipsMade {
                    clips: copies
                        .iter()
                        .map(|(clip, _, threads)| shown(clip, threads))
                        .collect(),
                    skipped: skipped.clone(),
                })
            });
        }
        self.review_session(session, |review, _, _| {
            let mut clips = Vec::with_capacity(copies.len());
            let mut changed = false;
            for (clip, sound, threads) in &copies {
                let draft = ClipDraft {
                    clip: None,
                    title: clip.title.clone(),
                    timestep: clip.timestep,
                    length: clip.length,
                    lanes: clip.lanes.clone(),
                    camera: clip.camera.clone(),
                    author: author.clone(),
                    version: Some(version),
                    note: clip.note.clone(),
                    key: Some(format!(
                        "replay:{}:r{}:v{version}",
                        clip.clip, clip.revision
                    )),
                    replays: Some(ClipReplay {
                        clip: clip.clip,
                        revision: clip.revision,
                    }),
                    name: clip.name.clone(),
                };
                let sound = sound.as_ref().map(|bytes| bytes.to_vec());
                let (id, revision, wrote) = review.put_clip(draft, sound)?;
                changed |= wrote;
                clips.push(MadeClip {
                    clip: Some(id),
                    revision: Some(revision),
                    wrote,
                    ..shown(clip, threads)
                });
            }
            Ok((
                ResponseBody::ReviewClipsMade {
                    clips,
                    skipped: skipped.clone(),
                },
                changed,
            ))
        })
    }
}
