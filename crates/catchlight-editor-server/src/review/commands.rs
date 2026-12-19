//! The review commands a session answers.

use catchlight_core::Model;
use catchlight_editor_protocol::*;

use crate::session::{Captured, Session};
use crate::{Attachments, Editor, EditorError, Payload};

use super::clips::{ClipDraft, Wav};
use super::document::{kept_image, older_sound_name, sound_name};
use super::images::image_name;
use super::state::{Draft, LEASE, ReviewState, identity};

impl Editor {
    /// Versions are never removed, so one found here is there when the
    /// comment naming it lands.
    pub(super) fn check_version(
        &self,
        session: SessionId,
        version: Option<u64>,
    ) -> Result<(), EditorError> {
        let Some(version) = version else {
            return Ok(());
        };
        self.with_session(session, |s| {
            if s.versions.has(version) {
                Ok(())
            } else {
                Err(EditorError::NoVersion(version))
            }
        })
    }

    fn check_versions(&self, session: SessionId, versions: &[u64]) -> Result<(), EditorError> {
        versions
            .iter()
            .try_for_each(|v| self.check_version(session, Some(*v)))
    }

    /// A review clip, at `revision` or its latest, and its sound's WAV
    /// file, read from the session's files when no command has needed it
    /// yet.
    pub(crate) fn review_clip(
        s: &Session,
        clip: u64,
        revision: Option<u64>,
    ) -> Result<(ReviewClip, Option<Wav>), EditorError> {
        let latest = s.review.stored_clip(clip)?.clip.revision;
        let (found, held) = s.review.clip_revision(clip, revision)?;
        let sound = match (&found.sound, held) {
            (None, _) => None,
            (Some(_), Some(bytes)) => Some(bytes.clone()),
            (Some(_), None) => {
                let name = if found.revision == latest {
                    sound_name(clip)
                } else {
                    older_sound_name(clip, found.revision)
                };
                Some(std::sync::Arc::new(kept_image(&s.files, &name)?))
            }
        };
        Ok((found.clone(), sound))
    }

    /// Runs `f`, which may change what is kept, under the session lock and,
    /// when it reports a change, tells observers once the lock is released.
    pub(super) fn review_session(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut ReviewState, &Model, u64) -> Result<(ResponseBody, bool), EditorError>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        self.reviewed(id, |s| {
            let rev = s.rev;
            // The change is kept before it is published: one that cannot
            // be kept leaves the review as every client last read it.
            let mut next = s.review.clone();
            let attended = next.attendance();
            let (body, changed) = f(&mut next, &s.model, rev)?;
            next.generation += 1;
            let out = (body, changed || next.attendance() != attended);
            s.review_keeping.write(&mut s.files, &next)?;
            s.review = next;
            s.hand_files_to_project();
            Ok(out)
        })
    }

    /// For what changes only who attends and what they hold, which is not
    /// kept: `f` changes the review in place, and must refuse before it
    /// changes anything.
    fn attend_session(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut ReviewState, &Model) -> Result<ResponseBody, EditorError>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        self.reviewed(id, |s| {
            let attended = s.review.attendance();
            let body = f(&mut s.review, &s.model)?;
            Ok((body, s.review.attendance() != attended))
        })
    }

    fn reviewed(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut Session) -> Result<(ResponseBody, bool), EditorError>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let captured = self.with_session_captured(id, |s| {
            s.writable()?;
            f(s)
        })?;
        let (body, changed) = captured.value;
        if changed {
            self.notify(Event::ReviewChanged { session: id });
        }
        Ok(Captured {
            value: body,
            rev: captured.rev,
        })
    }

    pub(crate) fn review(
        &self,
        command: Command,
        attachments: &mut Attachments,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        match command {
            Command::ReviewImageAdd { session } => {
                let bytes = attachments.take("image").ok_or_else(|| {
                    EditorError::BadRequest(
                        "review_image_add needs the attachment \"image\"".into(),
                    )
                })?;
                self.attend_session(session, |review, _| {
                    let image = review.hold_image(bytes)?;
                    Ok(ResponseBody::ReviewImage { image })
                })
            }
            Command::ReviewImageGet { session, image } => {
                let captured = self.with_session_captured(session, |s| {
                    let info = s.review.image_info(image)?;
                    let stored = s
                        .review
                        .images
                        .get(&image)
                        .ok_or(EditorError::NoImage(image))?;
                    let bytes = match &stored.bytes {
                        Some(bytes) => bytes.to_vec(),
                        None => kept_image(&s.files, &image_name(image, stored.media_type))?,
                    };
                    Ok((info, stored.media_type, bytes))
                })?;
                let (image, content_type, bytes) = captured.value;
                *payload = Some(Payload {
                    content_type,
                    bytes,
                });
                Ok(Captured {
                    value: ResponseBody::ReviewImage { image },
                    rev: captured.rev,
                })
            }
            Command::ReviewGet { session } => self.with_session_captured(session, |s| {
                let problem = s.review_keeping.unreadable().map(str::to_owned);
                let kept = s.kept(problem.is_some());
                Ok(ResponseBody::Review {
                    review: s.review.wire(&s.model, kept, problem),
                })
            }),
            Command::ReviewThreadAdd {
                session,
                target,
                author,
                body,
                pose,
                images,
                key,
                version,
                place,
                options,
            } => {
                self.check_version(session, version)?;
                self.check_versions(session, &options)?;
                self.check_version(session, place.as_ref().and_then(|p| p.compare))?;
                self.review_session(session, |review, model, rev| {
                    let (thread, wrote) = review.open(
                        model,
                        rev,
                        target,
                        Draft {
                            author,
                            body,
                            images,
                            key,
                            version,
                            place,
                            options,
                        },
                        pose,
                    )?;
                    Ok((ResponseBody::ReviewThread { thread }, wrote))
                })
            }
            Command::ReviewThreadSet {
                session,
                thread,
                status,
            } => self.review_session(session, |review, model, _| {
                let (thread, changed) = review.set_status(model, thread, status)?;
                Ok((ResponseBody::ReviewThread { thread }, changed))
            }),
            Command::ReviewThreadDelete { session, thread } => {
                self.review_session(session, |review, _, _| {
                    review.delete_thread(thread)?;
                    Ok((ResponseBody::Empty, true))
                })
            }
            Command::ReviewCommentAdd {
                session,
                thread,
                author,
                body,
                images,
                key,
                version,
                place,
                options,
            } => {
                self.check_version(session, version)?;
                self.check_versions(session, &options)?;
                self.check_version(session, place.as_ref().and_then(|p| p.compare))?;
                self.review_session(session, |review, model, rev| {
                    let (thread, wrote) = review.reply(
                        model,
                        rev,
                        thread,
                        Draft {
                            author,
                            body,
                            images,
                            key,
                            version,
                            place,
                            options,
                        },
                    )?;
                    Ok((ResponseBody::ReviewThread { thread }, wrote))
                })
            }
            Command::ReviewCommentEdit {
                session,
                thread,
                comment,
                body,
                images,
            } => self.review_session(session, |review, model, _| {
                let (thread, changed) =
                    review.edit_comment(model, thread, comment, body, &images)?;
                Ok((ResponseBody::ReviewThread { thread }, changed))
            }),
            Command::ReviewCommentDelete {
                session,
                thread,
                comment,
            } => self.review_session(session, |review, _, _| {
                review.delete_comment(thread, comment)?;
                Ok((ResponseBody::Empty, true))
            }),
            Command::ReviewSubmit { session } => self.review_session(session, |review, _, _| {
                let changed = review.submit();
                Ok((ResponseBody::Empty, changed))
            }),
            Command::ReviewPoll { session, agent } => {
                let agent = identity(agent)?;
                self.attend_session(session, |review, _| {
                    let (pending, batch) = review.poll(&agent);
                    Ok(ResponseBody::ReviewPending { pending, batch })
                })
            }
            Command::ReviewFetch { session, agent } => {
                let agent = identity(agent)?;
                self.attend_session(session, |review, model| {
                    let (threads, batch) = review.fetch(model, &agent);
                    Ok(ResponseBody::ReviewFetched { threads, batch })
                })
            }
            Command::ReviewAck {
                session,
                agent,
                batch,
            } => {
                let agent = identity(agent)?;
                self.review_session(session, |review, _, _| {
                    let (claimed, held) = review.ack(&agent, &batch)?;
                    Ok((ResponseBody::ReviewAcked { claimed, held }, true))
                })
            }
            Command::ReviewClaim {
                session,
                agent,
                threads,
            } => {
                let agent = identity(agent)?;
                self.attend_session(session, |review, _| {
                    review.claim_threads(&agent, &threads)?;
                    Ok(ResponseBody::ReviewClaimed {
                        threads,
                        lease_seconds: LEASE.as_secs() as u32,
                    })
                })
            }
            Command::ReviewRelease {
                session,
                agent,
                threads,
            } => {
                let agent = identity(agent)?;
                self.attend_session(session, |review, _| {
                    review.release(&agent, &threads)?;
                    Ok(ResponseBody::Empty)
                })
            }
            Command::ReviewStatus {
                session,
                agent,
                activity,
            } => {
                let agent = identity(agent)?;
                self.attend_session(session, |review, _| {
                    review.set_activity(&agent, activity)?;
                    Ok(ResponseBody::Empty)
                })
            }
            Command::ReviewClipPut {
                session,
                clip,
                title,
                timestep,
                length,
                lanes,
                camera,
                author,
                version,
                note,
                key,
                no_sound,
            } => {
                self.check_version(session, version)?;
                let sound = match (attachments.take("sound"), clip) {
                    (Some(sound), _) => Some(sound),
                    (None, Some(id)) if !no_sound => self
                        .with_session(session, |s| Self::review_clip(s, id, None))?
                        .1
                        .map(|wav| wav.to_vec()),
                    (None, _) => None,
                };
                let draft = ClipDraft {
                    clip,
                    title,
                    timestep,
                    length,
                    lanes,
                    camera,
                    author,
                    version,
                    note,
                    key,
                    replays: None,
                    name: None,
                };
                self.review_session(session, |review, _, _| {
                    let (clip, revision, wrote) = review.put_clip(draft, sound)?;
                    Ok((ResponseBody::ReviewClipPut { clip, revision }, wrote))
                })
            }
            Command::ReviewClipGet {
                session,
                clip,
                revision,
            } => self.with_session_captured(session, |s| {
                Ok(ResponseBody::ReviewClip {
                    clip: s.review.clip_revision(clip, revision)?.0.clone(),
                })
            }),
            Command::ReviewClipList { session } => self.with_session_captured(session, |s| {
                Ok(ResponseBody::ReviewClips {
                    clips: s.review.clip_list(),
                })
            }),
            Command::ReviewClipRemove { session, clip } => {
                self.review_session(session, |review, _, _| {
                    review.remove_clip(clip)?;
                    Ok((ResponseBody::Empty, true))
                })
            }
            Command::ReviewClipSoundGet { session, clip } => {
                let captured = self.with_session_captured(session, |s| {
                    let (clip, bytes) = Self::review_clip(s, clip, None)?;
                    match (clip.sound, bytes) {
                        (Some(sound), Some(bytes)) => Ok((clip.clip, sound, bytes)),
                        _ => Err(EditorError::BadRequest(format!(
                            "review clip {} has no sound",
                            clip.clip
                        ))),
                    }
                })?;
                let (clip, sound, bytes) = captured.value;
                *payload = Some(Payload {
                    content_type: "audio/wav",
                    bytes: bytes.to_vec(),
                });
                Ok(Captured {
                    value: ResponseBody::ReviewClipSound { clip, sound },
                    rev: captured.rev,
                })
            }
            Command::ReviewClipMake {
                session,
                recipe,
                author,
                version,
                dry_run,
            } => {
                let sound = attachments.take("sound");
                let video = attachments.take("video");
                self.make_clips(session, recipe, author, version, dry_run, sound, video)
            }
            Command::ReviewClipMove {
                session,
                clips,
                version,
            } => self.move_clips(session, &clips, version),
            other => Err(EditorError::BadRequest(format!(
                "{} is not a review command",
                other.tag()
            ))),
        }
    }
}
