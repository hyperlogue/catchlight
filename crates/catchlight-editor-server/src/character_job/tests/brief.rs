//! The brief and the budget it sets a character job's paid runs, who set
//! each of the job's settings, and the person's taste note, as an agent
//! reaches them over the protocol. The paid models are the stand-ins of the
//! tests above: nothing here reaches a real service.

use catchlight_editor_protocol::{
    BriefArt, BriefInfo, CharacterUse, EditStamp, JobSettings, JobTuningValue, JobUnit,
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

fn budget(agent: &Agent, session: SessionId, budget: u32) {
    agent.ok(Command::BriefSet {
        session,
        art: None,
        art_version: None,
        words: None,
        purpose: None,
        budget: Some(budget),
    });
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
        purpose: Some(CharacterUse::Streaming),
        budget: Some(3),
    };
    match agent.ok(set) {
        ResponseBody::Brief { brief: Some(brief) } => assert_eq!(brief.budget, 3),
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
    assert_eq!(kept.purpose, Some(CharacterUse::Streaming));
    assert_eq!((kept.budget, kept.spent, kept.left()), (3, 0, 3));
    assert_eq!(agent.job(session).budget, Some(3));

    // What is not given stays.
    budget(&agent, session, 5);
    let kept = brief(&agent, session).unwrap();
    assert_eq!(
        (kept.budget, kept.words.as_str()),
        (5, "shy, lively-hair-WORDS-7")
    );

    let exported = match agent
        .send_with(
            Command::ModelExport {
                session,
                if_rev: rev(&agent, session),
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
    assert_eq!(
        (again.budget, again.purpose),
        (5, Some(CharacterUse::Streaming))
    );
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
        purpose: None,
        budget: None,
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
        purpose: None,
        budget: None,
    });
    assert!(why.contains("a few words"), "{why}");
}

#[test]
fn a_run_past_the_budget_is_refused_before_anything_is_asked_for() {
    let agent = Agent::new();
    let session = agent.session("mika");
    agent.create_from_drawing(session);
    budget(&agent, session, 0);
    let whole = || Command::CharacterJobRun {
        session,
        units: Vec::new(),
        services: Vec::new(),
        if_revision: None,
    };
    let (code, why) = agent.refused(whole());
    assert_eq!(code, ErrorCode::OverBudget);
    assert!(
        why.contains("asks for 5 paid requests, about $1.20")
            && why.contains("budget of 0 paid requests leaves 0 (0 spent)")
            && why.contains("Nothing was asked for")
            && why.contains("brief ask-budget"),
        "{why}"
    );
    assert_eq!(asked(&agent), 0);
    assert!(agent.job(session).run.is_none(), "no run started");

    // The body brings the face: two requests, which a budget of 2 allows.
    budget(&agent, session, 2);
    let (code, _) = agent.refused(whole());
    assert_eq!(code, ErrorCode::OverBudget, "the whole job asks for 5");
    agent.run(session, &[JobUnit::Body]);
    agent.ended(session);
    let job = agent.job(session);
    assert_eq!((job.spent.requests, job.budget), (2, Some(2)));
    assert_eq!(brief(&agent, session).unwrap().left(), 0);

    let (code, why) = agent.refused(Command::CharacterJobRun {
        session,
        units: vec![JobUnit::MouthSheet],
        services: Vec::new(),
        if_revision: None,
    });
    assert_eq!(code, ErrorCode::OverBudget);
    assert!(why.contains("leaves 0 (2 spent)"), "{why}");
    let before = asked(&agent);
    budget(&agent, session, 3);
    agent.run(session, &[JobUnit::MouthSheet]);
    agent.ended(session);
    assert_eq!(asked(&agent), before + 1, "raised by one, one more request");
}

#[test]
fn a_job_with_no_brief_has_no_budget() {
    let agent = Agent::new();
    let session = agent.session("mika");
    agent.create_from_drawing(session);
    assert_eq!(agent.job(session).budget, None);
    agent.run(session, &[JobUnit::Body]);
    agent.ended(session);
    assert_eq!(agent.job(session).spent.requests, 2);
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
        tune_hair: Some(true),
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
fn the_taste_note_is_kept_in_the_configuration_folder_and_in_no_project() {
    let agent = Agent::new();
    let (code, why) = agent.refused(Command::TasteGet);
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(why.contains("keeps no taste note"), "{why}");

    let config = tempfile::tempdir().unwrap();
    let editor =
        Arc::new(file_editor(agent.root()).with_taste(Some(crate::Taste::in_dir(config.path()))));
    let taste = |command| match editor.handle(Request::new(1, command)) {
        Answer::Ok {
            body: ResponseBody::Taste { note },
            ..
        } => note,
        other => panic!("{other:?}"),
    };
    assert_eq!(taste(Command::TasteGet), "");
    assert_eq!(
        taste(Command::TasteAdd {
            line: "subtle hair".into()
        }),
        "subtle hair"
    );
    assert_eq!(
        taste(Command::TasteAdd {
            line: " never noodle arms ".into()
        }),
        "subtle hair\nnever noodle arms"
    );
    let kept = config.path().join("taste.md");
    assert_eq!(
        std::fs::read_to_string(&kept).unwrap(),
        "subtle hair\nnever noodle arms\n"
    );

    assert!(
        !kept.starts_with(agent.root()),
        "the note is kept beside the person's settings, outside every project's folder"
    );

    assert_eq!(
        taste(Command::TasteSet {
            note: "  bold eyes\n".into()
        }),
        "  bold eyes"
    );
    match editor.handle(Request::new(1, Command::TasteAdd { line: "  ".into() })) {
        Answer::Err { code, .. } => assert_eq!(code, ErrorCode::BadRequest),
        other => panic!("{other:?}"),
    }
    match editor.handle(Request::new(
        1,
        Command::TasteSet {
            note: "x".repeat(crate::MAX_TASTE_BYTES + 1),
        },
    )) {
        Answer::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::BadRequest);
            assert!(message.contains("a few short lines"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(taste(Command::TasteSet { note: " \n".into() }), "");
    assert!(!kept.exists(), "a blank note is none");
}
