use super::clips::{moment, put, wav};
use super::*;
use crate::clip_library::tests::{MAPPED, figure, vowels};

impl Fixture {
    /// A session of `model`, opened from its `.clm`.
    fn of(model: &catchlight_core::Model) -> Self {
        let mut f = Self::new();
        let mut attachments = Attachments::none();
        attachments.insert("model", model.to_clm_bytes().unwrap());
        f.session = match f
            .editor
            .handle_with(
                Request::new(
                    100,
                    Command::SessionNew {
                        name: None,
                        source: Some(SessionSource::Clm {}),
                    },
                ),
                attachments,
            )
            .0
        {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => session,
            other => panic!("{other:?}"),
        };
        f.next = 100;
        f
    }

    fn save_version(&mut self) -> u64 {
        let session = self.session;
        match self.ok(Command::VersionSave {
            session,
            label: None,
            summary: None,
            author: agent("claude"),
            key: None,
        }) {
            ResponseBody::Version { version } => version.version,
            other => panic!("{other:?}"),
        }
    }

    fn make(
        &mut self,
        recipe: ClipRecipe,
        version: Option<u64>,
        dry_run: bool,
        sound: Option<&[u8]>,
    ) -> Result<(Vec<MadeClip>, Vec<SkippedClip>), ErrorCode> {
        let command = Command::ReviewClipMake {
            session: self.session,
            recipe,
            author: agent("claude"),
            version,
            dry_run,
        };
        let reply = match sound {
            Some(bytes) => self.with(command, "sound", bytes).0,
            None => self.send(command),
        };
        made(reply)
    }

    /// Makes `recipe` with `video` attached.
    fn make_with_video(
        &mut self,
        recipe: ClipRecipe,
        video: &[u8],
    ) -> Result<(Vec<MadeClip>, Vec<SkippedClip>), ErrorCode> {
        let command = Command::ReviewClipMake {
            session: self.session,
            recipe,
            author: agent("claude"),
            version: None,
            dry_run: false,
        };
        made(self.with(command, "video", video).0)
    }
}

fn made(reply: Reply) -> Result<(Vec<MadeClip>, Vec<SkippedClip>), ErrorCode> {
    match reply {
        Reply::Ok {
            body: ResponseBody::ReviewClipsMade { clips, skipped },
            ..
        } => Ok((clips, skipped)),
        Reply::Err { code, .. } => Err(code),
        other => panic!("{other:?}"),
    }
}

fn standard(only: &[StandardClip]) -> ClipRecipe {
    ClipRecipe::Standard {
        only: only.to_vec(),
    }
}

#[test]
fn the_standard_set_is_put_for_the_newest_version_and_made_again_writes_nothing() {
    let mut f = Fixture::of(&figure(true));
    f.save_version();
    let version = f.save_version();

    let (listed, skipped) = f.make(standard(&[]), None, true, None).unwrap();
    assert!(f.clips().is_empty(), "a list writes nothing");
    assert_eq!(
        skipped,
        [SkippedClip {
            name: "motion".into(),
            why: "the model has no motion responses".into()
        }]
    );
    let names: Vec<&str> = listed.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "rest",
            "head",
            "eyes",
            "visemes",
            "expressions",
            "body",
            "idle"
        ]
    );
    assert!(listed.iter().all(|c| c.clip.is_none() && !c.wrote));

    let (made, _) = f.make(standard(&[]), None, false, None).unwrap();
    assert_eq!(made.len(), listed.len());
    let kept = f.clips();
    for (made, kept) in made.iter().zip(&kept) {
        assert!(made.wrote);
        assert_eq!(made.clip, Some(kept.clip));
        assert_eq!(kept.version, Some(version), "for the newest version");
        assert_eq!(kept.lanes, made.lanes);
        assert_eq!(kept.camera, made.camera);
        for lane in &kept.lanes {
            if let LaneTargetInfo::Control { name } = &lane.target {
                assert!(MAPPED.contains(&name.as_str()), "{name}");
            }
        }
    }
    assert_eq!(
        made.iter()
            .map(|c| (c.name.as_str(), c.title.as_str()))
            .collect::<Vec<_>>(),
        listed
            .iter()
            .map(|c| (c.name.as_str(), c.title.as_str()))
            .collect::<Vec<_>>()
    );

    let (again, _) = f
        .make(
            standard(&[StandardClip::Body, StandardClip::Eyes]),
            None,
            false,
            None,
        )
        .unwrap();
    assert_eq!(
        again
            .iter()
            .map(|c| (c.name.as_str(), c.wrote))
            .collect::<Vec<_>>(),
        [("eyes", false), ("body", false)],
        "in the set's order, found rather than written again"
    );
    assert_eq!(f.clips().len(), kept.len());

    let (older, _) = f
        .make(standard(&[StandardClip::Eyes]), Some(1), false, None)
        .unwrap();
    assert!(older[0].wrote, "another version gets its own");
    assert_eq!(older[0].version, Some(1));
    assert_eq!(
        f.make(standard(&[]), Some(9), false, None),
        Err(ErrorCode::NoVersion)
    );
}

#[test]
fn a_talk_clip_carries_its_sound_and_the_visemes_lip_sync_read_from_it() {
    let mut f = Fixture::of(&figure(true));
    let voice = vowels();
    let sound = catchlight_player::write_wav(&voice.samples, voice.sample_rate, 1);
    let talk = ClipRecipe::Talk {
        title: Some("Hello".into()),
        text: Some("ah ah ah".into()),
        expressions: vec![ExpressionCue {
            name: "happy".into(),
            from: 0.2,
            to: Some(1.5),
            weight: None,
        }],
    };
    assert_eq!(
        f.make(talk.clone(), None, false, None),
        Err(ErrorCode::BadRequest),
        "no sound"
    );
    let (made, _) = f.make(talk, None, false, Some(&sound)).unwrap();
    let clip = f.clip(made[0].clip.unwrap());
    assert_eq!(clip.title, "Hello");
    assert_eq!(clip.version, None, "no version saved: the live model's");
    let heard = clip.sound.expect("it carries its sound");
    assert!((heard.duration - voice.duration()).abs() < 1e-3);
    assert_eq!(f.sound(clip.clip).unwrap().bytes, sound);
    assert!(clip.lanes.iter().any(|l| l.viseme.is_some()));
    assert!(
        clip.lanes
            .iter()
            .any(|l| l.expression.as_deref() == Some("happy"))
    );

    let (used, _) = f
        .make(ClipRecipe::Use { seconds: None }, None, false, Some(&sound))
        .unwrap();
    assert_eq!(used[0].name, "use");
    assert!(used[0].sound);
    assert_eq!(
        f.make(standard(&[]), None, false, Some(&wav())),
        Err(ErrorCode::BadRequest),
        "the standard clips take no sound"
    );
}

fn follow(sound: bool) -> ClipRecipe {
    ClipRecipe::Video {
        title: None,
        from: None,
        to: None,
        face: true,
        body: true,
        sound,
    }
}

#[test]
fn a_video_is_taken_only_by_a_video_clip_and_a_video_clip_needs_one() {
    let mut f = Fixture::of(&figure(true));
    assert_eq!(
        f.make(follow(false), None, false, None),
        Err(ErrorCode::BadRequest),
        "no video"
    );
    assert_eq!(
        f.make_with_video(standard(&[]), b"a video"),
        Err(ErrorCode::BadRequest)
    );
    assert_eq!(
        f.make(follow(false), None, false, Some(&wav())),
        Err(ErrorCode::BadRequest),
        "the sound comes from the video"
    );
    let neither = ClipRecipe::Video {
        title: None,
        from: None,
        to: None,
        face: false,
        body: false,
        sound: false,
    };
    assert_eq!(
        f.make_with_video(neither, b"a video"),
        Err(ErrorCode::BadRequest)
    );
    assert!(f.clips().is_empty());
}

/// Two seconds of a drawn man talking and turning his head, rendered from
/// a Catchlight model at 256 pixels square, with the line he says.
#[cfg(all(feature = "tracking", not(target_arch = "wasm32")))]
fn talking_head() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/talking-head.mp4"
    );
    std::fs::read(path).expect("the LFS fixture tests/fixtures/talking-head.mp4")
}

#[cfg(all(feature = "tracking", not(target_arch = "wasm32")))]
#[test]
fn a_video_clip_follows_the_face_in_the_video_with_its_sound() {
    let mut f = Fixture::of(&figure(true));
    let (made, _) = f.make_with_video(follow(true), &talking_head()).unwrap();
    let made = &made[0];
    assert_eq!(made.name, "video");
    assert!(made.wrote && made.sound);
    let tracked = made.tracked.unwrap();
    assert!(tracked >= 0.5, "a face in {tracked} of the frames");
    let clip = f.clip(made.clip.unwrap());
    assert!(clip.sound.is_some());
    let controls: Vec<&str> = clip
        .lanes
        .iter()
        .filter_map(|l| l.control.as_deref())
        .collect();
    assert!(controls.contains(&"head_yaw"), "{controls:?}");
    assert!(controls.iter().all(|c| MAPPED.contains(c)), "{controls:?}");
    assert!(clip.lanes.iter().any(|l| l.viseme.is_some()), "lip sync");

    let (again, _) = f.make_with_video(follow(true), &talking_head()).unwrap();
    assert!(!again[0].wrote, "the same video makes the same clip");
    assert_eq!(
        f.make_with_video(follow(true), b"not a video"),
        Err(ErrorCode::BadRequest)
    );
}

#[test]
fn a_replay_puts_the_commented_clips_again_for_the_new_version_and_keeps_their_comments() {
    let mut f = Fixture::of(&figure(true));
    let session = f.session;
    let first = f.save_version();
    let (made, _) = f
        .make(
            standard(&[StandardClip::Head, StandardClip::Body]),
            None,
            false,
            None,
        )
        .unwrap();
    let (head, body) = (made[0].clip.unwrap(), made[1].clip.unwrap());
    f.put_clip(put(session, None, "unwatched", None), Some(&wav()))
        .unwrap();
    f.at(Some(moment(body, 1, 2.0, Some(3.0))), Vec::new(), human());
    f.at(Some(moment(head, 1, 1.0, None)), Vec::new(), human());
    let replay = ClipRecipe::Replay {
        clips: Vec::new(),
        commented: true,
        all: false,
    };
    assert_eq!(
        f.make(replay.clone(), None, true, None),
        Ok((Vec::new(), Vec::new())),
        "the person's comments are not sent yet"
    );
    f.ok(Command::ReviewSubmit { session });
    assert_eq!(
        f.make(replay.clone(), None, true, None).unwrap().1.len(),
        2,
        "both clips are already for the newest version"
    );
    let second = f.save_version();

    let (replayed, skipped) = f.make(replay.clone(), None, false, None).unwrap();
    assert!(skipped.is_empty());
    assert_eq!(
        replayed
            .iter()
            .map(|c| c.replays.map(|r| (r.clip, r.revision)))
            .collect::<Vec<_>>(),
        [Some((head, 1)), Some((body, 1))],
        "only the clips the person commented on, oldest first"
    );
    let threads = f.review().threads;
    assert_eq!(replayed[1].threads, [threads[0].thread]);
    assert_eq!(replayed[0].threads, [threads[1].thread]);
    for copy in &replayed {
        let id = copy.clip.unwrap();
        let clip = f.clip(id);
        let original = f.clip(copy.replays.unwrap().clip);
        assert_eq!(clip.version, Some(second));
        assert_eq!(original.version, Some(first), "the old one stays as it was");
        assert_eq!(clip.lanes, original.lanes);
        assert_eq!(clip.camera, original.camera);
        assert_eq!(clip.replays, copy.replays);
    }
    let comments: Vec<ClipMoment> = f
        .review()
        .threads
        .iter()
        .filter_map(|t| t.comments[0].place.as_ref()?.moment)
        .collect();
    assert_eq!(
        comments
            .iter()
            .map(|m| (m.clip, m.revision))
            .collect::<Vec<_>>(),
        [(body, 1), (head, 1)],
        "the comments still name the clips and revisions they were made on"
    );

    let (again, skipped) = f.make(replay.clone(), None, false, None).unwrap();
    assert!(again.is_empty());
    assert_eq!(
        skipped.iter().map(|s| s.why.as_str()).collect::<Vec<_>>(),
        [
            format!(
                "replayed for version {second} as clip {}",
                replayed[0].clip.unwrap()
            ),
            format!(
                "replayed for version {second} as clip {}",
                replayed[1].clip.unwrap()
            ),
        ]
    );
    f.ok(Command::ReviewThreadSet {
        session,
        thread: threads[0].thread,
        status: ThreadStatus::Resolved,
    });
    let third = f.save_version();
    let (next, _) = f.make(replay, Some(third), true, None).unwrap();
    assert_eq!(
        next.iter()
            .map(|c| c.replays.map(|r| r.clip))
            .collect::<Vec<_>>(),
        [replayed[0].clip],
        "a resolved thread's clip is not replayed; an open one's newest replay is"
    );
}

#[test]
fn a_replay_of_all_frames_each_clip_on_the_new_version_and_a_put_keeps_it_a_replay() {
    let mut f = Fixture::of(&figure(true));
    let session = f.session;
    f.save_version();
    let both = [StandardClip::Head, StandardClip::Body];
    let (made, _) = f.make(standard(&both), None, false, None).unwrap();
    for node in ["body", "arm-l", "top"] {
        f.ok(Command::NodeSet {
            session,
            node: NodeId::new(node).unwrap(),
            patch: NodePatch {
                translate: Some([4.0, -2.0, 0.0]),
                scale: Some([2.0, 2.0]),
                ..NodePatch::default()
            },
        });
    }
    let second = f.save_version();
    let all = ClipRecipe::Replay {
        clips: Vec::new(),
        commented: false,
        all: true,
    };
    let (replayed, skipped) = f.make(all, None, false, None).unwrap();
    assert!(skipped.is_empty());
    assert_eq!(
        replayed
            .iter()
            .map(|c| c.replays.map(|r| r.clip))
            .collect::<Vec<_>>(),
        made.iter().map(|c| c.clip).collect::<Vec<_>>(),
        "every clip of the round before"
    );
    let (fresh, _) = f.make(standard(&both), Some(second), true, None).unwrap();
    for ((copy, fresh), old) in replayed.iter().zip(&fresh).zip(&made) {
        let (a, b) = (&copy.camera[0], &fresh.camera[0]);
        let near = |x: f32, y: f32| (x - y).abs() <= 1e-3 * b.height;
        assert!(
            near(a.center[0], b.center[0])
                && near(a.center[1], b.center[1])
                && near(a.height, b.height),
            "{a:?} frames what {b:?} does"
        );
        assert_ne!(copy.camera, old.camera, "moved with the character");
    }

    let id = replayed[0].clip.unwrap();
    f.put_clip(put(session, Some(id), "edited", None), None)
        .unwrap();
    assert_eq!(f.clip(id).replays, replayed[0].replays, "still a replay");
}

#[test]
fn a_replay_of_all_follows_each_clip_to_its_latest_replay() {
    let mut f = Fixture::of(&figure(true));
    let session = f.session;
    f.save_version();
    let both = [StandardClip::Head, StandardClip::Body];
    let (made, _) = f.make(standard(&both), None, false, None).unwrap();
    let (head, body) = (made[0].clip.unwrap(), made[1].clip.unwrap());
    f.at(Some(moment(head, 1, 1.0, None)), Vec::new(), human());
    f.ok(Command::ReviewSubmit { session });
    f.save_version();
    let commented = ClipRecipe::Replay {
        clips: Vec::new(),
        commented: true,
        all: false,
    };
    let (first, _) = f.make(commented, None, false, None).unwrap();
    let head_again = first[0].clip.unwrap();
    assert_eq!(first.len(), 1, "only the head was commented on");
    f.save_version();

    let all = ClipRecipe::Replay {
        clips: Vec::new(),
        commented: false,
        all: true,
    };
    let (replayed, _) = f.make(all, None, false, None).unwrap();
    assert_eq!(
        replayed
            .iter()
            .map(|c| c.replays.map(|r| r.clip))
            .collect::<Vec<_>>(),
        [Some(body), Some(head_again)],
        "the body from the first round, the head as the second replayed it"
    );
    assert_eq!(
        replayed.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["body", "head"],
        "a replay keeps the library's name"
    );
    assert!(
        replayed.iter().all(|c| !c.marks.is_empty()),
        "with the library's moments to draw"
    );
    let id = replayed[1].clip.unwrap();
    assert_eq!(f.clip(id).name.as_deref(), Some("head"));
    f.put_clip(put(session, Some(id), "edited", None), None)
        .unwrap();
    assert_eq!(f.clip(id).name.as_deref(), Some("head"), "a put keeps it");
}

#[test]
fn a_rounds_clips_move_to_a_new_version_in_place_and_the_old_one_goes_automatic() {
    let mut f = Fixture::of(&figure(true));
    let session = f.session;
    let first = f.save_version();
    let (made, _) = f
        .make(standard(&[StandardClip::Head]), None, false, None)
        .unwrap();
    let head = made[0].clip.unwrap();
    let mut own = put(session, None, "a wave", None);
    if let Command::ReviewClipPut { version, .. } = &mut own {
        *version = Some(first);
    }
    let (own, _) = f.put_clip(own, Some(&wav())).unwrap();
    let before = f.clip(own);
    for node in ["body", "arm-l", "top"] {
        f.ok(Command::NodeSet {
            session,
            node: NodeId::new(node).unwrap(),
            patch: NodePatch {
                translate: Some([4.0, -2.0, 0.0]),
                scale: Some([2.0, 2.0]),
                ..NodePatch::default()
            },
        });
    }
    let second = f.save_version();
    let moved = match f.ok(Command::ReviewClipMove {
        session,
        clips: vec![head, own],
        version: second,
    }) {
        ResponseBody::ReviewClipsMade { clips, .. } => clips,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        moved
            .iter()
            .map(|c| (c.clip, c.revision, c.version, c.wrote))
            .collect::<Vec<_>>(),
        [
            (Some(head), Some(2), Some(second), true),
            (Some(own), Some(2), Some(second), true)
        ],
        "each keeps its Id"
    );
    let (fresh, _) = f
        .make(standard(&[StandardClip::Head]), Some(second), true, None)
        .unwrap();
    assert_eq!(
        f.clip(head).camera,
        fresh[0].camera,
        "a library clip as made is made again"
    );
    assert!(!moved[0].marks.is_empty());
    let kept = f.clip(own);
    assert_eq!(kept.lanes, before.lanes, "any other clip keeps its lanes");
    assert_ne!(kept.camera, before.camera, "framed on the moved figure");
    assert_eq!(f.sound(own).unwrap().bytes, wav(), "the sound stays");
    assert_eq!(f.clips().len(), 2, "nothing new is written");
    let again = match f.ok(Command::ReviewClipMove {
        session,
        clips: vec![head, own],
        version: second,
    }) {
        ResponseBody::ReviewClipsMade { clips, .. } => clips,
        other => panic!("{other:?}"),
    };
    assert!(
        again.iter().all(|c| !c.wrote),
        "moving again writes nothing"
    );

    assert_eq!(
        f.refused(Command::VersionSupersede {
            session,
            version: second
        }),
        ErrorCode::BadRequest,
        "its clips make version {second} a round"
    );
    f.ok(Command::VersionSupersede {
        session,
        version: first,
    });
    let ResponseBody::Versions { versions, .. } = f.ok(Command::VersionList { session }) else {
        panic!("versions");
    };
    assert_eq!(
        versions.iter().map(|v| v.automatic).collect::<Vec<_>>(),
        [true, false]
    );
}
