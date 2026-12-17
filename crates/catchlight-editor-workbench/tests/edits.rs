//! Edits made here and by agents reach a replica by one path.

mod common;

use std::sync::Arc;

use catchlight_core::ScratchTransform;
use catchlight_core::Vec3;
use catchlight_editor_protocol::{Command, ErrorCode, ResponseBody, ReviewAuthor};
use catchlight_editor_workbench::NoticeLevel;

use common::{Bench, add_group, add_param, body, gated, root};

fn bench() -> Bench {
    let (host, storage) = gated();
    Bench::over(host, storage)
}

#[test]
fn an_edit_through_a_replica_is_installed_before_the_call_returns() {
    let mut bench = bench();
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    assert_eq!(wb.active(), Some(session));
    let replica = wb.replica(session).unwrap();
    assert_eq!(
        (replica.rev(), replica.dirty(), replica.undo_steps()),
        (0, false, 0)
    );

    let parent = root(wb, session);
    let done = wb.send(add_group(session, parent, "Head")).unwrap();
    assert_eq!(done.rev, Some(1));

    let replica = wb.replica(session).unwrap();
    assert_eq!(replica.rev(), 1);
    assert_eq!(replica.model().node_count(), 2);
    assert!(replica.dirty());
    assert_eq!((replica.undo_steps(), replica.redo_steps()), (1, 0));
    assert_eq!(
        replica.scene().lock().view().model().node_count(),
        2,
        "the scene has the new model"
    );
    assert!(wb.tabs()[0].dirty, "the tab says so too");

    wb.undo(session).unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!((replica.rev(), replica.model().node_count()), (2, 1));
    assert_eq!((replica.undo_steps(), replica.redo_steps()), (0, 1));

    wb.redo(session).unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!((replica.rev(), replica.model().node_count()), (3, 2));
    assert_eq!((replica.undo_steps(), replica.redo_steps()), (1, 0));
}

#[test]
fn an_agents_edit_wakes_the_app_and_the_next_pump_installs_it_under_the_pose() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let parent = root(&bench.workbench, session);
    let param = add_param(&mut bench.workbench, session);
    let head = match bench
        .workbench
        .send(add_group(session, parent.clone(), "Head"))
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    };

    let replica = bench.workbench.replica_mut(session).unwrap();
    assert!(replica.set_param(&param, 0.5));
    let scratch = ScratchTransform {
        translation: Some(Vec3::new(3.0, 4.0, 0.0)),
        ..ScratchTransform::default()
    };
    assert!(replica.with_scene(|scene| scene.view_mut().set_scratch_transform(&head, scratch)));
    let held = replica.rev();
    let changes = bench.workbench.changes();

    let wakes = bench.wakes.count();
    body(bench.agent(add_group(session, parent, "Arm")));
    assert!(bench.wakes.count() > wakes, "the agent's edit woke the app");
    assert_eq!(
        bench.workbench.replica(session).unwrap().rev(),
        held,
        "nothing is installed until the app pumps"
    );

    assert!(bench.workbench.pump());
    assert!(bench.workbench.changes() > changes);
    let replica = bench.workbench.replica(session).unwrap();
    assert_eq!(replica.rev(), held + 1);
    assert_eq!(replica.model().node_count(), 3);
    assert_eq!(replica.param_value(&param), Some(0.5), "the pose survived");
    let scene = replica.scene().lock();
    let puppet = scene.view().puppet();
    assert_eq!(scene.view().model().node_count(), 3);
    let idx = puppet.node_idx(&head).unwrap();
    assert_eq!(
        puppet.scratch_transform(idx).and_then(|s| s.translation),
        Some(Vec3::new(3.0, 4.0, 0.0)),
        "the scratch survived"
    );
    drop(scene);

    assert!(!bench.workbench.pump(), "nothing more to apply");
}

#[test]
fn an_undo_at_a_stale_revision_is_refused_and_the_newer_edit_installed() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let parent = root(&bench.workbench, session);
    bench
        .workbench
        .send(add_group(session, parent.clone(), "Head"))
        .unwrap();
    body(bench.agent(add_group(session, parent, "Arm")));

    let refusal = bench.workbench.undo(session).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::RevisionConflict);
    let replica = bench.workbench.replica(session).unwrap();
    assert_eq!(
        replica.rev(),
        2,
        "the agent's edit is installed, not undone"
    );
    assert_eq!(replica.model().node_count(), 3);
    let notice = bench.workbench.notices().last().unwrap();
    assert_eq!(notice.level, NoticeLevel::Error);
    assert_eq!(notice.session, Some(session));

    bench.workbench.undo(session).unwrap();
    assert_eq!(
        bench
            .workbench
            .replica(session)
            .unwrap()
            .model()
            .node_count(),
        2,
        "at the held revision it undoes"
    );
}

#[test]
fn a_query_is_answered_once_per_revision() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let tree = Command::NodeTree { session };
    let replica = bench.workbench.replica(session).unwrap();
    let first = replica.query(&tree).unwrap();
    let again = replica.query(&tree).unwrap();
    assert!(Arc::ptr_eq(&first, &again), "answered from the cache");

    let parent = root(&bench.workbench, session);
    bench
        .workbench
        .send(add_group(session, parent, "Head"))
        .unwrap();
    let replica = bench.workbench.replica(session).unwrap();
    let after = replica.query(&tree).unwrap();
    assert!(!Arc::ptr_eq(&first, &after));
    match &*after {
        ResponseBody::Tree { root } => assert_eq!(root.children.len(), 1),
        other => panic!("expected Tree, got {other:?}"),
    }

    let other = replica.query(&Command::NodeTree {
        session: catchlight_editor_protocol::SessionId(session.0 + 100),
    });
    assert_eq!(other.unwrap_err().code, ErrorCode::BadRequest);
}

#[test]
fn reset_pose_clears_params_and_live_inputs_and_is_never_an_edit() {
    let mut bench = bench();
    let session = bench.workbench.new_session().unwrap();
    let param = add_param(&mut bench.workbench, session);
    let replica = bench.workbench.replica_mut(session).unwrap();
    let rev = replica.rev();
    replica.set_param(&param, 0.75);
    replica.set_expression_weight("smile", Some(0.5));
    assert_eq!(replica.param_value(&param), Some(0.75));
    assert_eq!(replica.inputs().expressions.get("smile"), Some(&0.5));

    replica.reset_pose();
    assert_eq!(replica.param_value(&param), Some(0.0));
    assert!(replica.inputs().expressions.is_empty());
    assert_eq!(replica.rev(), rev);
    assert!(replica.scene().frame_wanted());
}

#[test]
fn an_edit_made_here_is_recorded_as_the_persons() {
    let mut bench = bench();
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    let history = wb
        .send(Command::EditHistoryGet {
            session,
            if_rev: None,
        })
        .unwrap();
    let ResponseBody::EditHistory { entries, .. } = history.body else {
        panic!("expected the history, got {:?}", history.body);
    };
    assert_eq!(
        entries[1].author,
        Some(ReviewAuthor::Human {
            id: None,
            name: None
        })
    );
}
