#![expect(clippy::panic, reason = "a test aborts on a broken fixture")]

//! Tabs follow the host's sessions, whoever opens or closes them, and
//! presence is shared the way the web editor shares it.

mod common;

use std::time::Duration;

use catchlight_editor_protocol::{
    Camera, Command, ParamId, ParamPose, Presence, ResponseBody, ReviewAuthor, ReviewIdentity,
    SessionId,
};
use catchlight_editor_workbench::{Clock as _, POSE_INTERVAL, Replica};

use common::{Bench, add_group, add_param, body, gated, root};

fn bench() -> Bench {
    let (host, storage) = gated();
    Bench::over(host, storage)
}

fn opened(reply: catchlight_editor_protocol::Reply) -> SessionId {
    match body(reply) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("expected Session, got {other:?}"),
    }
}

fn presence(bench: &Bench, session: SessionId) -> Option<Presence> {
    match body(bench.agent(Command::PresenceGet { session })) {
        ResponseBody::Presence { presence } => presence,
        other => panic!("expected Presence, got {other:?}"),
    }
}

fn pose_of(presence: &Presence) -> Vec<(String, f32)> {
    presence
        .pose
        .iter()
        .map(|p| (p.param.to_string(), p.value))
        .collect()
}

#[test]
fn tabs_follow_sessions_another_client_opens_and_closes() {
    let mut bench = bench();
    let mine = bench.workbench.new_session().unwrap();

    let theirs = opened(bench.agent(Command::SessionNew {
        name: Some("theirs".into()),
        source: None,
    }));
    assert!(bench.workbench.pump());
    let titles: Vec<_> = bench
        .workbench
        .tabs()
        .iter()
        .map(|t| (t.session, t.title.clone()))
        .collect();
    assert_eq!(titles.len(), 2);
    assert_eq!(titles[1], (theirs, "theirs".into()));
    assert_eq!(bench.workbench.active(), Some(mine), "still showing mine");
    assert!(
        bench.workbench.replica(theirs).is_none(),
        "attached when shown"
    );

    bench.workbench.switch_to(theirs).unwrap();
    assert!(bench.workbench.replica(theirs).is_some());

    body(bench.agent(Command::SessionClose {
        session: theirs,
        force: false,
    }));
    bench.workbench.pump();
    assert_eq!(bench.workbench.tabs().len(), 1);
    assert!(bench.workbench.replica(theirs).is_none());
    assert_eq!(
        bench.workbench.active(),
        Some(mine),
        "the remaining tab is shown"
    );

    // A version shown read-only is not a tab.
    let parent = root(&bench.workbench, mine);
    bench
        .workbench
        .send(add_group(mine, parent, "Head"))
        .unwrap();
    let version = match bench
        .workbench
        .send(Command::VersionSave {
            session: mine,
            label: None,
            summary: None,
            author: ReviewAuthor::Human {
                id: None,
                name: None,
            },
            key: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Version { version } => version.version,
        other => panic!("expected Version, got {other:?}"),
    };
    bench
        .workbench
        .send(Command::VersionOpen {
            session: mine,
            version,
        })
        .unwrap();
    assert_eq!(bench.workbench.tabs().len(), 1);

    // A dirty tab closed elsewhere drops the question about it.
    bench.workbench.close(mine).unwrap();
    assert_eq!(bench.workbench.prompts().count(), 1);
    body(bench.agent(Command::SessionClose {
        session: mine,
        force: false,
    }));
    bench.workbench.pump();
    assert!(bench.workbench.tabs().is_empty());
    assert_eq!(bench.workbench.prompts().count(), 0);
}

#[test]
fn a_session_an_agent_opens_is_shown_when_nothing_else_is() {
    let mut bench = bench();
    assert_eq!(bench.workbench.active(), None);
    let theirs = opened(bench.agent(Command::SessionNew {
        name: None,
        source: None,
    }));
    bench.workbench.pump();
    assert_eq!(bench.workbench.active(), Some(theirs));
}

#[test]
fn a_pose_is_published_once_per_interval_and_a_selection_at_once() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let param = add_param(&mut bench.workbench, session);
    assert!(presence(&bench, session).is_none());
    assert_eq!(bench.workbench.next_wake(), None);

    let start = bench.clock.now();
    bench
        .workbench
        .replica_mut(session)
        .unwrap()
        .set_param(&param, 0.25);
    assert_eq!(bench.workbench.next_wake(), Some(start + POSE_INTERVAL));
    bench.clock.advance(Duration::from_millis(100));
    bench.workbench.pump();
    assert!(presence(&bench, session).is_none(), "not yet due");

    bench
        .workbench
        .replica_mut(session)
        .unwrap()
        .set_param(&param, 0.5);
    assert_eq!(
        bench.workbench.next_wake(),
        Some(start + POSE_INTERVAL),
        "a second change joins the first send"
    );
    bench.clock.advance(Duration::from_millis(60));
    bench.workbench.pump();
    let sent = presence(&bench, session).unwrap();
    assert_eq!(pose_of(&sent), vec![(param.to_string(), 0.5)]);
    assert_eq!(sent.selection, None);
    assert_eq!(bench.workbench.next_wake(), None);

    let parent = root(&bench.workbench, session);
    bench
        .workbench
        .select(session, Some(parent.clone()))
        .unwrap();
    let sent = presence(&bench, session).unwrap();
    assert_eq!(sent.selection, Some(parent), "sent without waiting");
    assert_eq!(pose_of(&sent), vec![(param.to_string(), 0.5)]);
}

#[test]
fn attaching_adopts_the_presence_another_client_published() {
    let mut bench = bench();
    let theirs = opened(bench.agent(Command::SessionNew {
        name: None,
        source: None,
    }));
    let param = match body(bench.agent(Command::ParamAdd {
        session: theirs,
        name: "Angle".into(),
        min: -1.0,
        max: 1.0,
        default: 0.0,
        param: None,
    })) {
        ResponseBody::Param { param } => param,
        other => panic!("expected Param, got {other:?}"),
    };
    let node = match body(bench.agent(Command::NodeTree { session: theirs })) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("expected Tree, got {other:?}"),
    };
    body(bench.agent(Command::PresenceSet {
        session: theirs,
        presence: Presence {
            pose: vec![ParamPose {
                param: param.clone(),
                value: -0.5,
            }],
            camera: None,
            selection: Some(node.clone()),
            agent: None,
        },
    }));

    bench.workbench.pump();
    let replica = bench.workbench.replica(theirs).unwrap();
    assert_eq!(replica.param_value(&param), Some(-0.5));
    assert_eq!(replica.selection(), Some(&node));
    assert_eq!(bench.workbench.next_wake(), None, "not published back");
}

/// What the agent of `id` shows: `param` at `value`, framed by `camera`.
fn shown(id: &str, param: &ParamId, value: f32, camera: Option<[f32; 3]>) -> Presence {
    Presence {
        pose: vec![ParamPose {
            param: param.clone(),
            value,
        }],
        camera: camera.map(|[x, y, height]| Camera {
            center: [x, y],
            height,
        }),
        selection: None,
        agent: Some(ReviewIdentity {
            id: id.into(),
            name: format!("{id} name"),
        }),
    }
}

fn publish(bench: &mut Bench, session: SessionId, presence: Presence) {
    body(bench.agent(Command::PresenceSet { session, presence }));
    bench.workbench.pump();
}

fn replica(bench: &Bench, session: SessionId) -> &Replica {
    let Some(replica) = bench.workbench.replica(session) else {
        panic!("session {session:?} has no replica");
    };
    replica
}

fn camera_of(bench: &Bench, session: SessionId) -> [f32; 3] {
    let camera = replica(bench, session).camera();
    [camera.center[0], camera.center[1], camera.height]
}

fn value_of(bench: &Bench, session: SessionId, param: &ParamId) -> Option<f32> {
    replica(bench, session).param_value(param)
}

#[test]
fn the_view_follows_an_agent_only_when_asked_and_until_the_person_moves() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let param = add_param(&mut bench.workbench, session);
    let other = add_param(&mut bench.workbench, session);
    let rest = camera_of(&bench, session);

    publish(
        &mut bench,
        session,
        shown("a", &param, 0.5, Some([1.0, 2.0, 300.0])),
    );
    let mut person = shown("a", &param, -1.0, None);
    person.agent = None;
    publish(&mut bench, session, person);
    let replica = bench.workbench.replica(session).unwrap();
    let agents: Vec<(&str, &str)> = replica
        .agents()
        .map(|(agent, _)| (agent.id.as_str(), agent.name.as_str()))
        .collect();
    assert_eq!(
        agents,
        [("a", "a name")],
        "a person's presence is no agent's"
    );
    assert!(replica.following().is_none(), "off by default");
    assert_ne!(replica.param_value(&param), Some(0.5));
    assert_eq!(camera_of(&bench, session), rest);

    let replica = bench.workbench.replica_mut(session).unwrap();
    assert!(!replica.follow_agent(Some("nobody")));
    assert!(replica.follow_agent(Some("a")));
    assert_eq!(replica.following().unwrap().id, "a");
    assert_eq!(value_of(&bench, session, &param), Some(0.5));
    assert_eq!(camera_of(&bench, session), [1.0, 2.0, 300.0]);

    publish(
        &mut bench,
        session,
        shown("a", &other, 0.75, Some([0.0, 5.0, 200.0])),
    );
    assert_eq!(value_of(&bench, session, &other), Some(0.75));
    assert_eq!(
        value_of(&bench, session, &param),
        Some(0.0),
        "a param the agent leaves out is at its default"
    );
    assert_eq!(camera_of(&bench, session), [0.0, 5.0, 200.0]);
    publish(
        &mut bench,
        session,
        shown("b", &param, -0.5, Some([9.0, 9.0, 9.0])),
    );
    assert_eq!(value_of(&bench, session, &param), Some(0.0), "only a's");
    assert_eq!(
        bench.workbench.replica(session).unwrap().agents().count(),
        2
    );
    publish(&mut bench, session, shown("a", &param, 0.25, None));
    assert_eq!(
        camera_of(&bench, session),
        [0.0, 5.0, 200.0],
        "no camera leaves the view where it is"
    );
    bench
        .workbench
        .replica_mut(session)
        .unwrap()
        .set_viewport([640, 480]);
    assert!(
        bench
            .workbench
            .replica(session)
            .unwrap()
            .following()
            .is_some(),
        "a resize is not the person's move"
    );
    assert_eq!(bench.workbench.next_wake(), None, "not published back");

    bench.workbench.replica_mut(session).unwrap().zoom_in();
    assert!(
        bench
            .workbench
            .replica(session)
            .unwrap()
            .following()
            .is_none()
    );
    let zoomed = camera_of(&bench, session);
    publish(
        &mut bench,
        session,
        shown("a", &param, 1.0, Some([3.0, 3.0, 30.0])),
    );
    assert_eq!(camera_of(&bench, session), zoomed);
    assert_eq!(value_of(&bench, session, &param), Some(0.25));

    let replica = bench.workbench.replica_mut(session).unwrap();
    assert!(replica.follow_agent(Some("a")));
    assert_eq!(camera_of(&bench, session), [3.0, 3.0, 30.0]);
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_param(&param, -0.25);
    assert!(replica.following().is_none(), "the person's pose stops it");
    publish(&mut bench, session, shown("a", &param, 0.5, None));
    assert_eq!(value_of(&bench, session, &param), Some(-0.25));

    let replica = bench.workbench.replica_mut(session).unwrap();
    assert!(replica.follow_agent(Some("b")));
    assert!(replica.follow_agent(None));
    assert!(replica.following().is_none());
}
