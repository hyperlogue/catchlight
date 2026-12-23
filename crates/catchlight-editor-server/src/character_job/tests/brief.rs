//! The brief, who set each of the job's settings, and the person's design
//! preferences, as an agent reaches them over the protocol. The paid models are the stand-ins of the
//! tests above: nothing here reaches a real service.

use catchlight_editor_protocol::{
    BriefArt, BriefInfo, EditStamp, ExportTextures, JobSettings, JobTuningValue, JobUnit,
    ReviewAuthor,
};

use super::commands::Agent;
use super::*;

fn brief(agent: &Agent, session: SessionId) -> Option<BriefInfo> {
    match agent.ok(Command::BriefGet { session }) {
        ResponseBody::Brief { brief } => brief,
        other => panic!("{other:?}"),
    }
}

fn rev(agent: &Agent, session: SessionId) -> u64 {
    match agent.ok(Command::Status { session }) {
        ResponseBody::Status { status } => status.rev,
        other => panic!("{other:?}"),
    }
}

/// What the stand-ins were asked for, all told.
fn asked(agent: &Agent) -> usize {
    let services = &agent.services.services;
    services.splitter.calls.load(Ordering::SeqCst) + services.editor.calls.load(Ordering::SeqCst)
}

fn path_of(agent: &Agent, session: SessionId) -> String {
    match agent.ok(Command::SessionList) {
        ResponseBody::Sessions { sessions, .. } => sessions
            .into_iter()
            .find(|s| s.session == session)
            .and_then(|s| s.file)
            .expect("kept in a project"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_brief_is_kept_in_the_project_and_never_in_the_model() {
    let agent = Agent::new();
    let session = agent.session("mika");
    assert_eq!(brief(&agent, session), None, "no brief until one is set");
    agent.create_from_drawing(session);
    let set = Command::BriefSet {
        session,
        art: Some("drawing".to_owned()),
        art_version: None,
        words: Some("  shy, lively-hair-WORDS-7  ".to_owned()),
    };
    match agent.ok(set) {
        ResponseBody::Brief { brief: Some(brief) } => {
            assert_eq!(brief.words, "shy, lively-hair-WORDS-7");
        }
        other => panic!("{other:?}"),
    }
    let kept = brief(&agent, session).unwrap();
    assert_eq!(
        kept.art,
        Some(BriefArt {
            key: DRAWING.to_owned(),
            version: 1
        })
    );
    assert_eq!(kept.art_name.as_deref(), Some("girl.png"));
    assert_eq!(kept.words, "shy, lively-hair-WORDS-7");

    // What is not given stays.
    agent.ok(Command::BriefSet {
        session,
        art: Some(DRAWING.to_owned()),
        art_version: None,
        words: None,
    });
    let kept = brief(&agent, session).unwrap();
    assert_eq!(kept.words, "shy, lively-hair-WORDS-7");

    let exported = match agent
        .send_with(
            Command::ModelExport {
                session,
                if_rev: rev(&agent, session),
                textures: ExportTextures::Original,
            },
            Vec::new(),
        )
        .1
    {
        Some(payload) => payload.bytes,
        None => panic!("no model was exported"),
    };
    let seen = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    assert!(!exported.is_empty());
    assert!(
        !seen(&exported, b"WORDS-7"),
        "the brief is not in the model"
    );

    let path = path_of(&agent, session);
    agent.ok(Command::Save {
        session,
        path: None,
    });

    let fork = match agent.ok(Command::SessionFork {
        session,
        if_rev: rev(&agent, session),
        name: None,
    }) {
        ResponseBody::SessionFork { session, .. } => session,
        other => panic!("{other:?}"),
    };
    assert_eq!(brief(&agent, fork), None, "a fork carries no brief");

    agent.ok(Command::SessionClose {
        session,
        force: false,
    });
    let reopened = match agent.ok(Command::SessionOpen {
        path,
        unlocked: false,
    }) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("{other:?}"),
    };
    let again = brief(&agent, reopened).unwrap();
    assert_eq!(again.words, "shy, lively-hair-WORDS-7");
}

#[test]
fn a_brief_names_only_art_the_job_holds() {
    let agent = Agent::new();
    let session = agent.session("mika");
    let art = |key: &str, version| Command::BriefSet {
        session,
        art: Some(key.to_owned()),
        art_version: version,
        words: None,
    };
    let (code, why) = agent.refused(art(DRAWING, None));
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(why.contains("no character job"), "{why}");
    agent.create_from_drawing(session);
    let (_, why) = agent.refused(art(LAYERS, None));
    assert!(why.contains("holds no layers/ yet"), "{why}");
    let (_, why) = agent.refused(art(DRAWING, Some(9)));
    assert!(why.contains("no drawing 9"), "{why}");
    let (_, why) = agent.refused(art("mouth_sheet", None));
    assert!(why.contains("not `mouth_sheet`"), "{why}");
    assert_eq!(brief(&agent, session), None, "nothing refused began one");
    let (_, why) = agent.refused(Command::BriefSet {
        session,
        art: None,
        art_version: None,
        words: Some("x".repeat(5000)),
    });
    assert!(why.contains("a few words"), "{why}");
}

#[test]
fn a_brief_holds_back_no_paid_run() {
    let agent = Agent::new();
    let session = agent.session("mika");
    agent.create_from_drawing(session);
    agent.ok(Command::BriefSet {
        session,
        art: Some(DRAWING.to_owned()),
        art_version: None,
        words: Some("shy".to_owned()),
    });
    agent.run(session, &[JobUnit::Body]);
    agent.ended(session);
    assert_eq!(agent.job(session).spent.requests, 2);
    assert_eq!(asked(&agent), 2, "the body brings the face");
}

fn stamped(agent: &Agent, session: SessionId, by: &EditStamp, settings: JobSettings) {
    let request =
        Request::new(1, Command::CharacterJobSettingsSet { session, settings }).stamped(by.clone());
    match agent.editor.handle(request) {
        Answer::Ok { .. } => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_setting_is_kept_as_the_one_who_set_it() {
    let agent = Agent::new();
    let session = agent.session("mika");
    agent.create_from_drawing(session);
    let claude = ReviewAuthor::Agent {
        id: "claude:1".into(),
        name: "claude".into(),
    };
    let by_claude = EditStamp {
        author: Some(claude.clone()),
        note: None,
    };
    let key = tuning_keys()[0];
    let tuned = |value: f64| JobTuningValue {
        key: key.key.to_owned(),
        value: Some(value),
    };
    let off = key.default
        + if key.range.1 > key.default {
            0.01
        } else {
            -0.01
        };
    stamped(
        &agent,
        session,
        &by_claude,
        JobSettings {
            blush: Some(false),
            tuning: vec![tuned(off)],
            units: Some(vec![JobUnit::Body, JobUnit::Face]),
            ..JobSettings::default()
        },
    );
    let set_by = |agent: &Agent| -> Vec<(String, ReviewAuthor)> {
        agent
            .job(session)
            .set_by
            .into_iter()
            .map(|s| (s.setting, s.by))
            .collect()
    };
    let tuning = format!("tuning:{}", key.key);
    assert_eq!(
        set_by(&agent),
        [
            ("blush".to_owned(), claude.clone()),
            (tuning, claude.clone()),
            ("units".to_owned(), claude),
        ]
    );

    // The person's form sends every setting; only what changed is theirs.
    let mut everything = JobSettings {
        blush: Some(false),
        hair_shadow: Some(true),
        clothing_shadows: Some(true),
        tuning_reset: true,
        tuning: vec![tuned(off)],
        ..JobSettings::default()
    };
    stamped(&agent, session, &EditStamp::PERSON, everything.clone());
    assert_eq!(set_by(&agent).len(), 3, "nothing changed hands");
    everything.blush = Some(true);
    stamped(&agent, session, &EditStamp::PERSON, everything);
    let now = set_by(&agent);
    assert!(
        !now.iter().any(|(setting, _)| setting == "blush"),
        "the default again is nobody's: {now:?}"
    );
    agent
        .settings(
            session,
            JobSettings {
                services: vec![catchlight_editor_protocol::JobServiceChoice {
                    unit: JobUnit::MouthSheet,
                    service: Some(ImageService::OpenAi),
                }],
                ..JobSettings::default()
            },
        )
        .unwrap();
    assert!(
        !set_by(&agent)
            .iter()
            .any(|(setting, _)| setting == "service:mouth_sheet"),
        "a request that says nobody sets nothing as anyone's"
    );
}

#[test]
fn the_design_preferences_are_kept_in_the_configuration_folder_and_in_no_project() {
    let agent = Agent::new();
    let (code, why) = agent.refused(Command::PreferencesGet);
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(why.contains("keeps no design preferences"), "{why}");

    let config = tempfile::tempdir().unwrap();
    let editor = Arc::new(
        file_editor(agent.root())
            .with_preferences(Some(crate::DesignPreferences::in_dir(config.path()))),
    );
    let answer = |command| match editor.handle(Request::new(1, command)) {
        Answer::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    };
    let text = || match answer(Command::PreferencesGet) {
        ResponseBody::Preferences { text } => text,
        other => panic!("{other:?}"),
    };
    let saved = |command| match answer(command) {
        ResponseBody::PreferencesSaved { lines } => lines,
        other => panic!("only the get command answers with the text: {other:?}"),
    };
    assert_eq!(text(), "");
    assert_eq!(
        saved(Command::PreferencesAdd {
            line: "subtle hair".into()
        }),
        1
    );
    assert_eq!(
        saved(Command::PreferencesAdd {
            line: " never noodle arms ".into()
        }),
        2
    );
    assert_eq!(text(), "subtle hair\nnever noodle arms");
    let kept = config.path().join("design-preferences.md");
    assert_eq!(
        std::fs::read_to_string(&kept).unwrap(),
        "subtle hair\nnever noodle arms\n"
    );

    assert!(
        !kept.starts_with(agent.root()),
        "they are kept beside the person's settings, outside every project's folder"
    );

    assert_eq!(
        saved(Command::PreferencesSet {
            text: "  bold eyes\n".into()
        }),
        1
    );
    assert_eq!(text(), "  bold eyes");
    match editor.handle(Request::new(
        1,
        Command::PreferencesAdd { line: "  ".into() },
    )) {
        Answer::Err { code, .. } => assert_eq!(code, ErrorCode::BadRequest),
        other => panic!("{other:?}"),
    }
    match editor.handle(Request::new(
        1,
        Command::PreferencesSet {
            text: "x".repeat(crate::MAX_PREFERENCES_BYTES + 1),
        },
    )) {
        Answer::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::BadRequest);
            assert!(message.contains("a few short lines"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(saved(Command::PreferencesSet { text: " \n".into() }), 0);
    assert!(!kept.exists(), "blank preferences are none");
}
