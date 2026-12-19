#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The versions panel: saving, listing, showing one read-only, restoring it
//! past the mesh-draft guard, and an agent's save arriving.

mod common;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Command, MeshSetArgs, NodeId, NodeKindArg, Request, ResponseBody, ReviewAuthor, SessionId,
    TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::panels::versions::{LABEL_MAX, VersionsView, relative_time};
use catchlight_editor_workbench::room::view::ViewMode;
use catchlight_editor_workbench::{Answer, Guarded, Mode, PromptKind, Workbench};

use common::{Bench, add_group, body, gated, root};

/// Milliseconds since the Unix epoch the views are asked at.
const NOW: u64 = 1_800_000_000_000;

fn view(wb: &Workbench, session: SessionId) -> VersionsView {
    wb.versions_view(session, NOW).unwrap()
}

fn bench() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    bench.workbench.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    (bench, session)
}

fn node_count(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().model().node_ids().count()
}

fn undo_steps(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().undo_steps()
}

/// A 16-texel opaque TGA.
fn tga() -> Vec<u8> {
    let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 16, 0, 32, 0x28];
    for _ in 0..16 * 16 {
        bytes.extend_from_slice(&[40, 80, 160, 255]);
    }
    bytes
}

/// A textured square part, selected, in mesh mode with one change.
fn dirty_mesh(bench: &mut Bench, session: SessionId) {
    let top = root(&bench.workbench, session);
    let wb = &mut bench.workbench;
    let part = match wb
        .send(Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Part,
            name: Some("Square".into()),
            node: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    };
    wb.send(Command::MeshSet {
        session,
        if_rev: None,
        edit: MeshSetArgs {
            node: part.clone(),
            verts: vec![[-8.0, -8.0], [8.0, -8.0], [8.0, 8.0], [-8.0, 8.0]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    let mut attachments = Attachments::none();
    attachments.insert("texture", tga());
    let (reply, _) = bench.host.handle_with(
        Request::new(
            7000,
            Command::TextureAdd {
                session,
                node: part.clone(),
                encoding: TextureEncoding::Tga,
                texture: None,
            },
        ),
        attachments,
    );
    body(reply);
    let wb = &mut bench.workbench;
    wb.pump();
    wb.select(session, Some(part)).unwrap();
    wb.set_mode(session, Mode::Mesh).unwrap();
    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.select_all_vertices());
    assert!(replica.nudge_vertices(Vec2::new(2.0, 0.0)));
    assert!(replica.mesh().unwrap().dirty());
}

fn save(bench: &mut Bench, session: SessionId, label: &str) {
    bench.workbench.save_version(session, label).unwrap();
    bench.settle();
}

fn add(wb: &mut Workbench, session: SessionId, name: &str) -> NodeId {
    let top = root(wb, session);
    match wb.send(add_group(session, top, name)).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

#[test]
fn an_empty_list_offers_to_save_the_first() {
    let (bench, session) = bench();
    let shown = view(&bench.workbench, session);
    assert_eq!(shown.trigger.label.as_deref(), Some("Live"));
    assert_eq!(shown.trigger.aria, "Version: Live");
    assert!(shown.trigger.badge.is_none());
    assert_eq!(
        (shown.trigger.text.as_str(), shown.trigger.showing),
        ("Live", false)
    );
    assert!(shown.current.selected);
    assert_eq!(
        (shown.current.label, shown.current.detail),
        ("Live", "The model as it is now")
    );
    assert_eq!(shown.empty, Some("No saved versions yet."));
    assert!(shown.automatic.is_none());
    assert!(shown.save.enabled);
    assert_eq!(shown.save.open_label, "New version…");
    assert_eq!(shown.save.label_max, LABEL_MAX);
    assert_eq!(
        shown.kept.unwrap().text,
        "Save the model to keep its versions."
    );
    assert!(shown.banner.is_none());
}

#[test]
fn a_version_is_saved_listed_shown_and_restored() {
    let (mut bench, session) = bench();
    add(&mut bench.workbench, session, "Head");
    let job = bench
        .workbench
        .save_version(session, "  before the arm ")
        .unwrap();
    assert!(bench.workbench.jobs().iter().any(|j| j.id == job));
    assert!(view(&bench.workbench, session).busy, "busy while it saves");
    bench.settle();
    let long = "x".repeat(LABEL_MAX + 10);
    save(&mut bench, session, &long);

    let wb = &mut bench.workbench;
    let shown = view(wb, session);
    assert!(!shown.busy && shown.empty.is_none());
    let rows = &shown.rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title.len(), LABEL_MAX, "cut to the field's length");
    let first = &rows[1];
    assert_eq!(first.badge, "v1");
    assert_eq!(first.title, "before the arm");
    assert_eq!(first.author, "You");
    assert!(!first.agent && !first.selected);

    // Edit on, then look at v1: the viewport shows its replica.
    add(wb, session, "Arm");
    let live_nodes = node_count(wb, session);
    wb.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let viewing = wb.viewing(session).unwrap();
    assert!(viewing.replica().read_only());
    assert_eq!(viewing.replica().model().node_ids().count(), live_nodes - 1);
    let viewer = viewing.session;
    assert!(
        wb.tabs().iter().all(|t| t.session != viewer),
        "a version is never a tab"
    );
    let shown = view(wb, session);
    assert_eq!(shown.trigger.badge.as_deref(), Some("v1"));
    assert_eq!(shown.trigger.aria, "Version: v1 · before the arm");
    assert_eq!(shown.trigger.text, "v1 · before the arm");
    assert!(shown.trigger.showing);
    assert!(shown.rows[1].selected && !shown.current.selected);
    let banner = shown.banner.unwrap();
    assert_eq!(
        (banner.tag.as_str(), banner.label.as_deref()),
        ("v1", Some("before the arm"))
    );
    assert!(banner.restore_enabled);

    // Restoring it is one undoable edit, and shows the live model again.
    let before = undo_steps(wb, session);
    wb.restore_version(session).unwrap().unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert!(wb.viewing(session).is_none());
    assert_eq!(node_count(wb, session), live_nodes - 1);
    assert_eq!(undo_steps(wb, session), before + 1);
    let listed = body(bench.agent(Command::SessionList));
    let ResponseBody::Sessions { sessions, .. } = listed else {
        panic!("{listed:?}");
    };
    assert!(
        sessions.iter().all(|s| s.session != viewer),
        "its session closed"
    );

    let wb = &mut bench.workbench;
    wb.undo(session).unwrap();
    assert_eq!(node_count(wb, session), live_nodes);
}

#[test]
fn showing_another_version_replaces_the_first_and_back_closes_it() {
    let (mut bench, session) = bench();
    save(&mut bench, session, "");
    add(&mut bench.workbench, session, "Arm");
    save(&mut bench, session, "");
    assert_eq!(view(&bench.workbench, session).rows[1].title, "Version 1");

    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let first = bench.workbench.viewing(session).unwrap().session;
    bench.workbench.open_version(session, 2).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let second = wb.viewing(session).unwrap().session;
    assert_ne!(first, second);
    assert!(wb.replica(session).is_some());

    wb.back_to_current(session).unwrap();
    assert!(wb.viewing(session).is_none());
    assert!(view(wb, session).current.selected);
    let listed = body(bench.agent(Command::SessionList));
    let ResponseBody::Sessions { sessions, .. } = listed else {
        panic!("{listed:?}");
    };
    assert!(
        sessions
            .iter()
            .all(|s| s.session != first && s.session != second)
    );

    let wb = &mut bench.workbench;
    assert!(wb.open_version(session, 9).is_err());
    assert_eq!(
        wb.notices().last().unwrap().text,
        "Version 9 is not among this model's versions."
    );
}

#[test]
fn going_back_while_a_version_opens_closes_its_viewer() {
    let (mut bench, session) = bench();
    save(&mut bench, session, "first");
    let wb = &mut bench.workbench;
    let job = wb.open_version(session, 1).unwrap().unwrap();
    assert_eq!(wb.open_version(session, 1).unwrap(), Some(job));
    wb.set_view_mode(session, ViewMode::Live).unwrap();
    bench.settle();

    assert!(bench.workbench.viewing(session).is_none());
    let ResponseBody::Sessions { sessions, .. } = body(bench.agent(Command::SessionList)) else {
        panic!("expected a session list");
    };
    assert!(sessions.iter().all(|s| s.viewing.is_none()));
}

#[test]
fn restoring_asks_first_about_an_unapplied_mesh_draft() {
    let (mut bench, session) = bench();
    save(&mut bench, session, "empty");
    dirty_mesh(&mut bench, session);
    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let nodes = node_count(&bench.workbench, session);

    // Keep editing: nothing is restored.
    let wb = &mut bench.workbench;
    assert!(wb.restore_version(session).unwrap().is_none());
    let prompt = wb.prompts().next().unwrap().clone();
    assert_eq!(
        prompt.kind,
        PromptKind::MeshDraft {
            session,
            title: wb.replica(session).unwrap().title().to_owned(),
            action: Guarded::Restore {
                session,
                version: 1
            },
        }
    );
    wb.answer(prompt.id, Answer::KeepEditing).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(node_count(wb, session), nodes);
    assert!(wb.replica(session).unwrap().mesh().unwrap().dirty());
    assert!(wb.viewing(session).is_some());

    // Discard: the draft goes, then the version is restored.
    wb.restore_version(session).unwrap();
    let id = wb.prompts().next().unwrap().id;
    wb.answer(id, Answer::Discard).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.replica(session).unwrap().mode(), Mode::Arrange);
    assert_eq!(node_count(wb, session), 1, "only the root, as v1 had");
    assert!(wb.viewing(session).is_none());

    // Apply: the draft becomes an edit, then the restore another.
    wb.undo(session).unwrap();
    dirty_mesh_again(&mut bench, session);
    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let before = undo_steps(wb, session);
    wb.restore_version(session).unwrap();
    let id = wb.prompts().next().unwrap().id;
    wb.answer(id, Answer::Apply).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(undo_steps(wb, session), before + 2);
    assert_eq!(node_count(wb, session), 1);
}

/// Mesh mode again on the part still selected, with one change.
fn dirty_mesh_again(bench: &mut Bench, session: SessionId) {
    let wb = &mut bench.workbench;
    wb.set_mode(session, Mode::Mesh).unwrap();
    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.select_all_vertices());
    assert!(replica.nudge_vertices(Vec2::new(2.0, 0.0)));
}

#[test]
fn a_version_an_agent_saves_appears_with_its_name() {
    let (mut bench, session) = bench();
    assert!(view(&bench.workbench, session).rows.is_empty());
    body(bench.agent(Command::VersionSave {
        session,
        label: Some("fixed".into()),
        summary: Some("the arm bends".into()),
        author: ReviewAuthor::Agent {
            id: "agent-1".into(),
            name: "Fixer".into(),
        },
        key: None,
    }));
    bench.workbench.pump();
    let shown = view(&bench.workbench, session);
    assert_eq!(shown.rows.len(), 1);
    assert!(shown.rows[0].agent);
    assert_eq!(shown.rows[0].author, "Fixer");
    assert_eq!(shown.rows[0].title, "fixed", "its summary is not shown");
}

#[test]
fn automatic_versions_wait_behind_a_quiet_row() {
    let (mut bench, session) = bench();
    let save = |bench: &mut Bench, label: &str| {
        body(bench.agent(Command::VersionSave {
            session,
            label: Some(label.into()),
            summary: None,
            author: ReviewAuthor::Agent {
                id: "agent-1".into(),
                name: "claude".into(),
            },
            key: None,
        }));
    };
    save(&mut bench, "Round 1");
    save(
        &mut bench,
        catchlight_editor_server::character_job::BEFORE_RERIG,
    );
    save(&mut bench, "Round 2");
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    let shown = view(wb, session);
    assert_eq!(
        shown.rows.iter().map(|r| r.version).collect::<Vec<_>>(),
        [3, 1],
        "left out of the list"
    );
    let toggle = shown.automatic.unwrap();
    assert_eq!(
        (toggle.label.as_str(), toggle.shown),
        ("Show 1 automatic version", false)
    );

    wb.show_automatic_versions(session, true);
    let shown = view(wb, session);
    assert_eq!(
        shown
            .rows
            .iter()
            .map(|r| (r.version, r.automatic))
            .collect::<Vec<_>>(),
        [(3, false), (2, true), (1, false)],
        "in place, marked to dim"
    );
    assert_eq!(shown.automatic.unwrap().label, "Hide automatic versions");

    // Accepting one points at it: it lists as any round.
    wb.show_automatic_versions(session, false);
    wb.accept_version(session, Some(2)).unwrap();
    let shown = view(wb, session);
    assert_eq!(
        shown.rows.iter().map(|r| r.version).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert!(shown.rows[1].accepted && shown.automatic.is_none());
}

#[test]
fn times_read_coarse_and_short() {
    let now = NOW;
    assert_eq!(relative_time(0, now), "");
    assert_eq!(relative_time(now - 20_000, now), "just now");
    assert_eq!(relative_time(now - 5 * 60_000, now), "5 min ago");
    assert_eq!(relative_time(now - 3 * 3_600_000, now), "3 h ago");
    assert_eq!(relative_time(now - 2 * 86_400_000, now), "2 d ago");
    assert_eq!(relative_time(1_700_000_000_000, now), "2023-11-14");
}
