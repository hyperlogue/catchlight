use super::*;
use crate::review::state::Stamp;

/// A second of 440 Hz at 8 kHz, mono.
pub(super) fn wav() -> Vec<u8> {
    let tone: Vec<f32> = (0..8000)
        .map(|i| 0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / 8000.0).sin())
        .collect();
    catchlight_player::write_wav(&tone, 8000, 1)
}

fn lane(value: f32) -> ClipLane {
    ClipLane {
        param: None,
        control: Some("head_yaw".into()),
        expression: None,
        viseme: None,
        interpolation: LaneInterpolation::Linear,
        keyframes: vec![
            ClipKeyframe {
                frame: 0,
                value: 0.0,
            },
            ClipKeyframe { frame: 90, value },
        ],
    }
}

pub(super) fn put(
    session: SessionId,
    clip: Option<u64>,
    title: &str,
    key: Option<&str>,
) -> Command {
    Command::ReviewClipPut {
        session,
        clip,
        title: title.into(),
        timestep: 1.0 / 60.0,
        length: 180,
        lanes: vec![lane(1.0)],
        camera: vec![CameraKey {
            frame: 0,
            center: [0.0, 900.0],
            height: 1800.0,
        }],
        author: agent("claude"),
        version: None,
        note: Some("watch the fringe".into()),
        key: key.map(Into::into),
        no_sound: false,
    }
}

impl Fixture {
    pub(super) fn put_clip(
        &mut self,
        command: Command,
        sound: Option<&[u8]>,
    ) -> Result<(u64, u64), ErrorCode> {
        let reply = match sound {
            Some(bytes) => self.with(command, "sound", bytes).0,
            None => self.send(command),
        };
        match reply {
            Reply::Ok {
                body: ResponseBody::ReviewClipPut { clip, revision },
                ..
            } => Ok((clip, revision)),
            Reply::Err { code, .. } => Err(code),
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn clips(&mut self) -> Vec<ReviewClipInfo> {
        let session = self.session;
        match self.ok(Command::ReviewClipList { session }) {
            ResponseBody::ReviewClips { clips } => clips,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn clip(&mut self, clip: u64) -> ReviewClip {
        let session = self.session;
        match self.ok(Command::ReviewClipGet {
            session,
            clip,
            revision: None,
        }) {
            ResponseBody::ReviewClip { clip } => clip,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn sound(&mut self, clip: u64) -> Result<Payload, ErrorCode> {
        self.next += 1;
        let session = self.session;
        match self.editor.handle_with(
            Request::new(self.next, Command::ReviewClipSoundGet { session, clip }),
            Attachments::none(),
        ) {
            (Reply::Ok { .. }, Some(payload)) => Ok(payload),
            (Reply::Err { code, .. }, None) => Err(code),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_clip_is_written_replaced_whole_and_removed_and_moves_no_revision() {
    let mut f = Fixture::new();
    let session = f.session;
    let rev = f.rev();
    let events = f.review_events();
    let sound = wav();
    assert_eq!(
        f.put_clip(put(session, None, "head turn", None), Some(&sound)),
        Ok((1, 1))
    );
    assert_eq!(
        f.put_clip(put(session, None, "blink", None), None),
        Ok((2, 1))
    );
    assert_eq!(f.review_events(), events + 2);
    assert_eq!(f.rev(), rev, "a clip is not an edit");

    let listed = f.clips();
    assert_eq!(
        listed.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["head turn", "blink"]
    );
    let heard = listed[0].sound.expect("the first has a sound");
    assert_eq!((heard.sample_rate, heard.channels), (8000, 1));
    assert!((heard.duration - 1.0).abs() < 1e-6);
    assert_eq!(
        listed[0].lanes[0].target,
        LaneTargetInfo::Control {
            name: "head_yaw".into()
        }
    );
    assert_eq!(f.sound(1).unwrap().bytes, sound);
    assert_eq!(f.sound(1).unwrap().content_type, "audio/wav");
    assert_eq!(f.sound(2), Err(ErrorCode::BadRequest), "no sound");

    let got = f.clip(1);
    assert_eq!(got.lanes, [lane(1.0)]);
    assert_eq!(got.note.as_deref(), Some("watch the fringe"));
    assert_eq!(got.author, agent("claude"));

    let mut replaced = put(session, Some(1), "head turn, wider", None);
    if let Command::ReviewClipPut { lanes, .. } = &mut replaced {
        *lanes = vec![lane(-1.0)];
    }
    assert_eq!(f.put_clip(replaced.clone(), None), Ok((1, 2)));
    let got = f.clip(1);
    assert_eq!(
        (got.title.as_str(), got.revision, got.sound),
        ("head turn, wider", 2, Some(heard)),
        "a put replaces the clip whole but keeps its sound"
    );
    assert_eq!(got.lanes, [lane(-1.0)]);
    assert_eq!(f.sound(1).unwrap().bytes, sound);
    if let Command::ReviewClipPut { no_sound, .. } = &mut replaced {
        *no_sound = true;
    }
    assert_eq!(f.put_clip(replaced, None), Ok((1, 3)));
    assert_eq!(f.clip(1).sound, None, "unless asked to drop it");
    assert_eq!(f.sound(1), Err(ErrorCode::BadRequest));

    f.ok(Command::ReviewClipRemove { session, clip: 1 });
    assert_eq!(f.clips().len(), 1);
    assert_eq!(
        f.refused(Command::ReviewClipGet {
            session,
            clip: 1,
            revision: None
        }),
        ErrorCode::NoClip
    );
    assert_eq!(
        f.refused(Command::ReviewClipRemove { session, clip: 1 }),
        ErrorCode::NoClip
    );
    assert_eq!(
        f.put_clip(put(session, Some(1), "gone", None), None),
        Err(ErrorCode::NoClip)
    );
    assert_eq!(
        f.put_clip(put(session, None, "next", None), None),
        Ok((3, 1)),
        "Ids are not reused"
    );
}

/// Why, the error, and the change to a good put that earns it.
type Refusal = (&'static str, ErrorCode, fn(&mut Command));

#[test]
fn a_clip_that_would_not_play_is_refused() {
    let mut f = Fixture::new();
    let session = f.session;
    let refusals: [Refusal; 7] = [
        ("two targets", ErrorCode::BadRequest, |c| {
            if let Command::ReviewClipPut { lanes, .. } = c {
                lanes[0].viseme = Some("aa".into());
            }
        }),
        ("a key not a number", ErrorCode::BadRequest, |c| {
            if let Command::ReviewClipPut { lanes, .. } = c {
                lanes[0].keyframes[0].value = f32::NAN;
            }
        }),
        ("no timestep", ErrorCode::BadRequest, |c| {
            if let Command::ReviewClipPut { timestep, .. } = c {
                *timestep = 0.0;
            }
        }),
        ("an hour long", ErrorCode::LimitExceeded, |c| {
            if let Command::ReviewClipPut { length, .. } = c {
                *length = 60 * 60 * 60;
            }
        }),
        ("no title", ErrorCode::BadRequest, |c| {
            if let Command::ReviewClipPut { title, .. } = c {
                *title = " ".into();
            }
        }),
        ("camera keys out of order", ErrorCode::BadRequest, |c| {
            if let Command::ReviewClipPut { camera, .. } = c {
                camera.push(camera[0]);
            }
        }),
        ("an unsaved version", ErrorCode::NoVersion, |c| {
            if let Command::ReviewClipPut { version, .. } = c {
                *version = Some(4);
            }
        }),
    ];
    for (why, code, edit) in refusals {
        let mut command = put(session, None, "x", None);
        edit(&mut command);
        assert_eq!(f.put_clip(command, None), Err(code), "{why}");
    }
    let mut eight_bit = wav();
    eight_bit[34] = 8;
    for sound in [&b"ID3 an mp3"[..], &eight_bit] {
        assert_eq!(
            f.put_clip(put(session, None, "x", None), Some(sound)),
            Err(ErrorCode::BadRequest)
        );
    }
    assert!(f.clips().is_empty());
}

#[test]
fn a_repeated_put_under_its_key_writes_once_and_a_reused_key_is_refused() {
    let mut f = Fixture::new();
    let session = f.session;
    let sound = wav();
    let first = f.put_clip(put(session, None, "head turn", Some("k1")), Some(&sound));
    let events = f.review_events();
    assert_eq!(
        f.put_clip(put(session, None, "head turn", Some("k1")), Some(&sound)),
        first,
        "a retry gets the clip back"
    );
    assert_eq!(f.review_events(), events, "and changes nothing");
    assert_eq!(f.clips().len(), 1);
    assert_eq!(
        f.put_clip(put(session, None, "blink", Some("k1")), Some(&sound)),
        Err(ErrorCode::KeyConflict)
    );
    assert_eq!(
        f.put_clip(put(session, None, "head turn", Some("k1")), None),
        Err(ErrorCode::KeyConflict),
        "the sound is part of what was put"
    );
    let mut other = put(session, None, "head turn", Some("k1"));
    if let Command::ReviewClipPut { author, .. } = &mut other {
        *author = agent("codex");
    }
    assert_eq!(
        f.put_clip(other, Some(&sound)),
        Ok((2, 1)),
        "a key is its author's own"
    );
    assert_eq!(
        f.put_clip(put(session, Some(1), "head turn", Some("k2")), None),
        Ok((1, 2))
    );
    assert_eq!(
        f.put_clip(put(session, Some(1), "head turn", Some("k2")), None),
        Ok((1, 2))
    );
}

#[test]
fn a_fork_starts_with_no_review_clips() {
    let mut f = Fixture::new();
    let session = f.session;
    f.put_clip(put(session, None, "head turn", None), Some(&wav()))
        .unwrap();
    let rev = f.rev();
    let fork = match f.ok(Command::SessionFork {
        session,
        if_rev: rev,
        name: None,
    }) {
        ResponseBody::SessionFork { session, .. } => session,
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        f.ok(Command::ReviewClipList { session: fork }),
        ResponseBody::ReviewClips { clips } if clips.is_empty()
    ));
    assert_eq!(f.clips().len(), 1, "the session forked from keeps its own");
}

pub(super) fn moment(clip: u64, revision: u64, from: f32, to: Option<f32>) -> ReviewPlace {
    ReviewPlace {
        moment: Some(ClipMoment {
            clip,
            revision,
            from,
            to,
        }),
        camera: None,
        spot: None,
        parts: Vec::new(),
        compare: None,
        nudge: None,
    }
}

impl Fixture {
    pub(super) fn at(
        &mut self,
        place: Option<ReviewPlace>,
        options: Vec<u64>,
        author: ReviewAuthor,
    ) -> Reply {
        let session = self.session;
        self.send(Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author,
            body: "here".into(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place,
            options,
        })
    }
}

fn code(reply: Reply) -> ErrorCode {
    match reply {
        Reply::Err { code, .. } => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_comment_keeps_the_moment_span_camera_and_spot_it_was_made_at() {
    let mut f = Fixture::new();
    let session = f.session;
    f.put_clip(put(session, None, "head turn", None), None)
        .unwrap();
    let mut span = moment(1, 1, 1.2, Some(1.8));
    span.camera = Some(Camera {
        center: [0.0, 1000.0],
        height: 600.0,
    });
    span.spot = Some(ReviewSpot {
        min: [30.0, 40.0],
        max: [10.0, 20.0],
        parts: vec![NodeId::new("hair").unwrap()],
    });
    let thread = match f.at(Some(span.clone()), Vec::new(), human()) {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("{other:?}"),
    };
    let kept = thread.comments[0].place.clone().unwrap();
    assert_eq!(kept.moment, span.moment);
    assert_eq!(kept.camera, span.camera);
    assert_eq!(
        kept.spot.as_ref().map(|s| (s.min, s.max)),
        Some(([10.0, 20.0], [30.0, 40.0])),
        "a box's corners are put in order"
    );

    let point = ReviewPlace {
        spot: Some(ReviewSpot {
            min: [5.0, 6.0],
            max: [5.0, 6.0],
            parts: Vec::new(),
        }),
        ..moment(1, 1, 0.5, None)
    };
    f.ok(Command::ReviewCommentAdd {
        session,
        thread: thread.thread,
        author: agent("claude"),
        body: "the fringe snaps back".into(),
        images: Vec::new(),
        key: None,
        version: None,
        place: Some(point.clone()),
        options: Vec::new(),
    });
    let review = f.review();
    assert_eq!(review.threads[0].comments[0].place, Some(kept));
    assert_eq!(review.threads[0].comments[1].place, Some(point));

    for (bad, why) in [
        (moment(2, 1, 0.5, None), ErrorCode::NoClip),
        (moment(1, 2, 0.5, None), ErrorCode::BadRequest),
        (moment(1, 1, 1.0, Some(0.5)), ErrorCode::BadRequest),
        (moment(1, 1, -1.0, None), ErrorCode::BadRequest),
    ] {
        assert_eq!(code(f.at(Some(bad), Vec::new(), human())), why);
    }
    assert_eq!(f.review().threads.len(), 1);
}

#[test]
fn an_agents_options_make_a_question_the_person_answers_with_a_pick() {
    let mut f = Fixture::new();
    let session = f.session;
    for label in ["less bounce", "slower"] {
        f.ok(Command::VersionSave {
            session,
            label: Some(label.into()),
            summary: None,
            author: agent("claude"),
            key: None,
        });
    }
    let question = match f.at(None, vec![1, 2], agent("claude")) {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("{other:?}"),
    };
    assert_eq!(question.comments[0].options, [1, 2]);
    f.ok(Command::ReviewCommentAdd {
        session,
        thread: question.thread,
        author: human(),
        body: "this one".into(),
        images: Vec::new(),
        key: None,
        version: Some(2),
        place: None,
        options: Vec::new(),
    });
    let comments = &f.review().threads[0].comments;
    assert_eq!(comments[1].version, Some(2));
    assert!(comments[1].options.is_empty());

    assert_eq!(
        code(f.at(None, vec![1], human())),
        ErrorCode::BadRequest,
        "the person picks, and offers nothing"
    );
    assert_eq!(
        code(f.at(None, vec![1, 3], agent("claude"))),
        ErrorCode::NoVersion
    );
    assert_eq!(
        code(f.at(None, vec![1, 1], agent("claude"))),
        ErrorCode::BadRequest
    );
}

#[test]
fn an_agents_comment_names_a_saved_version_to_compare_with() {
    let mut f = Fixture::new();
    let session = f.session;
    f.put_clip(put(session, None, "hair in motion", None), None)
        .unwrap();
    f.ok(Command::VersionSave {
        session,
        label: Some("calmer".into()),
        summary: None,
        author: agent("claude"),
        key: None,
    });
    let shown = ReviewPlace {
        compare: Some(1),
        ..moment(1, 1, 1.2, Some(1.8))
    };
    let thread = match f.at(Some(shown.clone()), Vec::new(), agent("claude")) {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("{other:?}"),
    };
    assert_eq!(thread.comments[0].place, Some(shown));

    let alone = ReviewPlace {
        compare: Some(1),
        moment: None,
        ..moment(1, 1, 0.0, None)
    };
    let thread = match f.at(Some(alone.clone()), Vec::new(), agent("claude")) {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        thread.comments[0].place,
        Some(alone),
        "a version to compare is a place of its own"
    );

    let named = ReviewPlace {
        parts: vec![NodeId::new("fringe").unwrap()],
        ..moment(1, 1, 1.2, Some(1.8))
    };
    let thread = match f.at(Some(named.clone()), Vec::new(), agent("claude")) {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        thread.comments[0].place,
        Some(named),
        "a span names its parts without a spot"
    );

    let missing = ReviewPlace {
        compare: Some(9),
        ..moment(1, 1, 0.5, None)
    };
    assert_eq!(
        code(f.at(Some(missing), Vec::new(), agent("claude"))),
        ErrorCode::NoVersion
    );
}

#[test]
fn an_activity_shows_until_the_agent_stops_listening() {
    let mut f = Fixture::new();
    let session = f.session;
    let status = |activity: Option<&str>| Command::ReviewStatus {
        session,
        agent: who("claude"),
        activity: activity.map(Into::into),
    };
    f.ok(Command::ReviewPoll {
        session,
        agent: who("claude"),
    });
    let events = f.review_events();
    f.ok(status(Some("Fitting hair sway, 3 of 5")));
    assert_eq!(f.review_events(), events + 1);
    let activity = |f: &mut Fixture| f.review().agents[0].activity.clone();
    assert_eq!(
        activity(&mut f).as_deref(),
        Some("Fitting hair sway, 3 of 5")
    );
    f.ok(Command::ReviewPoll {
        session,
        agent: who("claude"),
    });
    assert!(
        activity(&mut f).is_some(),
        "it stays while the agent listens"
    );
    assert_eq!(
        code(f.send(status(Some("two\nlines")))),
        ErrorCode::BadRequest
    );
    f.ok(status(None));
    assert_eq!(activity(&mut f), None, "a blank status clears it");

    f.ok(status(Some("Rigging the arms")));
    let Some(long_ago) = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60))
    else {
        return;
    };
    f.editor
        .with_session(session, |s| {
            s.review.agents[0].polled = Some(Stamp(long_ago));
            Ok(())
        })
        .unwrap();
    let agents = f.review().agents;
    assert!(!agents[0].listening);
    assert_eq!(agents[0].activity, None, "gone once it stops listening");
    f.ok(Command::ReviewPoll {
        session,
        agent: who("claude"),
    });
    assert_eq!(activity(&mut f), None, "and not back when it listens again");
}
