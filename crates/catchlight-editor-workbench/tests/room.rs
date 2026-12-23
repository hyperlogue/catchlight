//! The review room: manual mode off by default and remembered, what it
//! shows and refuses, the drafts manual edits write, going back to a
//! version, the connect card, the accepted version and the Pose
//! instrument.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::{Path, PathBuf};

use catchlight_core::Vec2;
use catchlight_core::formats::clm;
use catchlight_editor_protocol::{
    Camera, Command, MeshSetArgs, NodeId, NodeKindArg, NodePatch, Request, ResponseBody,
    ReviewAuthor, ReviewTarget, SessionId, TexId, TextureEncoding, ThreadStatus,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::chrome::{Control, WindowAction};
use catchlight_editor_workbench::palette::PaletteRun;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::room::connect::{DoorAddress, SKILL, SKILL_INSTALL};
use catchlight_editor_workbench::room::pose::{PoseInput, PoseKind, PoseView};

use catchlight_editor_workbench::room::{Instrument, LookTool, MANUAL_ONLY, WindowMemory};
use catchlight_editor_workbench::workspace::{DockPanel, SidePanel};
use catchlight_editor_workbench::{Key, KeyEvent, Mode, Modifiers, PointerEvent, Workbench};
use catchlight_extension_humanoid::names::param_label;

use common::{Bench, add_group, gated, granted, root};

/// A workbench as the window starts one: manual mode off.
fn room() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = bench.workbench.new_session().unwrap();
    bench.workbench.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    (bench, session)
}

fn node(wb: &mut Workbench, command: Command) -> NodeId {
    match wb.send(command).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

/// A 100-unit square part named `Shirt` at the origin.
fn shirt(wb: &mut Workbench, session: SessionId) -> NodeId {
    let top = root(wb, session);
    let shirt = node(
        wb,
        Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Part,
            name: Some("Shirt".into()),
            node: None,
        },
    );
    wb.send(Command::MeshSet {
        session,
        if_rev: None,
        edit: MeshSetArgs {
            node: shirt.clone(),
            verts: vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    shirt
}

/// Gives `part` a 4-texel opaque TGA, so a press can pick it.
fn paint(bench: &mut Bench, session: SessionId, part: &NodeId) {
    let mut artwork = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 32, 0x28];
    for _ in 0..16 {
        artwork.extend_from_slice(&[40, 80, 160, 255]);
    }
    let mut attachments = Attachments::none();
    attachments.insert("texture", artwork);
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
    common::body(reply);
    bench.workbench.pump();
}

fn rev(wb: &Workbench, session: SessionId) -> u64 {
    wb.replica(session).unwrap().rev()
}

fn actions(groups: &[Vec<Control>]) -> Vec<WindowAction> {
    groups.concat().iter().map(|c| c.action).collect()
}

fn opacity(wb: &mut Workbench, session: SessionId, node: &NodeId, value: f32) {
    wb.send(Command::NodeSet {
        session,
        node: node.clone(),
        patch: NodePatch {
            opacity: Some(value),
            ..NodePatch::default()
        },
    })
    .unwrap();
}

#[test]
fn manual_mode_brings_the_authoring_chrome_back_and_takes_it_away() {
    let (mut bench, session) = room();
    let wb = &mut bench.workbench;
    assert!(!wb.manual_mode(), "off by default");

    let workspace = wb.workspace(session).unwrap();
    let layout = workspace.room.clone().unwrap();
    assert_eq!(workspace.side, SidePanel::Review, "the conversation rail");
    assert_eq!(workspace.dock, DockPanel::Timeline, "Clip first");
    assert_eq!(
        layout.tools.map(|b| b.label),
        ["Look", "Nudge"],
        "Inspect is a section of the left panel, not a tool"
    );
    assert!(layout.tools[0].active && !layout.inspect && layout.nudge.is_none());
    assert!(!layout.clip_rail, "no clip held, no rail");
    assert_eq!(
        layout
            .instruments
            .iter()
            .map(|t| t.label)
            .collect::<Vec<_>>(),
        ["Clip", "Pose"]
    );
    let toolbar = wb.toolbar();
    assert!(toolbar.undo.is_none() && toolbar.redo.is_none());
    assert_eq!(
        (toolbar.manual.label, toolbar.manual.on),
        ("Manual mode", false)
    );
    let canvas = wb.canvas_chrome();
    assert!(canvas.modes.is_none() && canvas.tools.is_none());
    assert_eq!(
        canvas.look.map(|tools| tools.map(|t| (t.label, t.pressed))),
        Some([("Look", Some(true)), ("Nudge", Some(false))]),
        "the look tools over the viewport"
    );
    assert!(
        canvas.scene_label.is_none(),
        "the status bar names the selection"
    );
    let menus = wb.menus();
    let file = actions(&menus.file);
    assert!(!file.contains(&WindowAction::ImportArtwork));
    assert!(!file.contains(&WindowAction::ImportLayers));
    let edit = actions(&menus.edit);
    for authoring in [
        WindowAction::Redo,
        WindowAction::Duplicate,
        WindowAction::Delete,
    ] {
        assert!(!edit.contains(&authoring), "{authoring:?}");
    }
    assert_eq!(
        menus.edit[0][0].label, "Go back to a version",
        "undo's place, with nothing saved yet"
    );
    assert!(!menus.edit[0][0].enabled);
    assert!(
        !actions(&menus.view).contains(&WindowAction::SetMode(Mode::Mesh)),
        "no modes"
    );
    let palette = wb.palette_commands();
    assert!(
        palette
            .iter()
            .all(|c| c.label != "Redo" && c.label != "Import artwork…"),
        "the palette offers no authoring either"
    );

    wb.window_action(WindowAction::ToggleManual).unwrap();
    assert!(wb.manual_mode());
    let workspace = wb.workspace(session).unwrap();
    assert!(workspace.room.is_none(), "today's panels return");
    assert_eq!(workspace.dock, DockPanel::Params);
    assert!(workspace.side_tabs.iter().any(|t| t.label == "Properties"));
    let toolbar = wb.toolbar();
    assert!(toolbar.undo.is_some() && toolbar.redo.is_some());
    assert!(toolbar.versions.is_some(), "the versions menu stays");
    assert!(toolbar.compare.is_none(), "manual edits go to Live");
    assert_eq!(toolbar.manual.title, "Manual mode: edit by hand · on");
    assert!(wb.canvas_chrome().modes.is_some());
    let menus = wb.menus();
    assert!(actions(&menus.file).contains(&WindowAction::ImportArtwork));
    assert!(actions(&menus.edit).contains(&WindowAction::Redo));
    assert_eq!(menus.edit[0][0].label, "Undo");

    wb.select(session, None).unwrap();
    wb.set_mode(session, Mode::Record).unwrap();
    wb.window_action(WindowAction::ToggleManual).unwrap();
    assert!(!wb.manual_mode());
    assert_eq!(
        wb.replica(session).unwrap().mode(),
        Mode::Arrange,
        "leaving manual mode leaves its modes"
    );
}

#[test]
fn manual_mode_is_remembered_between_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = gated();
    let mut first = Bench::over(host, storage);
    first.workbench.set_manual_mode(false).unwrap();
    first
        .workbench
        .set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert!(!first.workbench.manual_mode(), "nothing remembered yet");
    first.workbench.set_manual_mode(true).unwrap();

    let (host, storage) = gated();
    let mut second = Bench::over(host, storage);
    second.workbench.set_manual_mode(false).unwrap();
    second
        .workbench
        .set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert!(second.workbench.manual_mode());

    second.workbench.set_manual_mode(false).unwrap();
    assert!(!WindowMemory::in_dir(dir.path()).read().manual_mode);
}

#[test]
fn outside_manual_mode_shortcuts_and_presses_never_edit() {
    let (mut bench, session) = room();
    let shirt = shirt(&mut bench.workbench, session);
    paint(&mut bench, session, &shirt);
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    replica.set_viewport([800, 600]);
    replica.set_camera(Camera {
        center: [0.0, 0.0],
        height: 600.0,
    });
    wb.select(session, Some(shirt.clone())).unwrap();
    let before = rev(wb, session);

    let key = |wb: &mut Workbench, key, modifiers| {
        wb.key_down(session, KeyEvent::new(key, modifiers)).unwrap()
    };
    for (pressed, modifiers) in [
        (Key::Char('m'), Modifiers::NONE),
        (Key::Char('r'), Modifiers::NONE),
        (Key::Delete, Modifiers::NONE),
        (Key::Backspace, Modifiers::NONE),
        (Key::Left, Modifiers::NONE),
        (Key::Up, Modifiers::SHIFT),
        (Key::Tab, Modifiers::NONE),
        (
            Key::Char('z'),
            Modifiers {
                shift: true,
                ..Modifiers::COMMAND
            },
        ),
    ] {
        assert!(!key(wb, pressed, modifiers), "{pressed:?} is not taken");
    }
    assert_eq!(wb.replica(session).unwrap().mode(), Mode::Arrange);
    assert_eq!(rev(wb, session), before, "nothing edited");
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&shirt));

    for action in [
        WindowAction::SetMode(Mode::Mesh),
        WindowAction::SetMode(Mode::Record),
        WindowAction::Delete,
        WindowAction::Duplicate,
        WindowAction::Redo,
        WindowAction::ImportArtwork,
    ] {
        let refused = wb.window_action(action).unwrap_err();
        assert_eq!(refused.message, MANUAL_ONLY, "{action:?}");
    }
    wb.window_action(WindowAction::ImportLayers).unwrap();
    assert!(
        wb.brief_view().is_some(),
        "layers start a new character's brief"
    );
    wb.close_brief();
    let refused = wb.import_artwork(session, vec![PathBuf::from("a.png")]);
    assert!(refused.is_err(), "a dropped image joins nothing");

    // Look picks and pans; it never moves what it picked.
    assert!(key(wb, Key::Char('i'), Modifiers::NONE));
    assert!(wb.inspect_open(), "I unfolds Inspect");
    assert_eq!(wb.look_tool(), LookTool::Look, "and leaves the tool");
    assert!(key(wb, Key::Char('i'), Modifiers::NONE));
    assert!(!wb.inspect_open(), "and folds it again");
    assert!(key(wb, Key::Char('n'), Modifiers::NONE));
    assert_eq!(wb.look_tool(), LookTool::Nudge);
    assert!(key(wb, Key::Char('v'), Modifiers::NONE));
    assert_eq!(wb.look_tool(), LookTool::Look);
    wb.select(session, None).unwrap();
    wb.replica(session)
        .unwrap()
        .scene()
        .lock()
        .view_mut()
        .tick(0.0);
    let centre = Vec2::new(400.0, 300.0);
    wb.pointer_down(session, PointerEvent::primary(centre))
        .unwrap();
    wb.pointer_move(
        session,
        PointerEvent::primary(centre + Vec2::new(60.0, 0.0)),
    )
    .unwrap();
    wb.pointer_up(
        session,
        PointerEvent::primary(centre + Vec2::new(60.0, 0.0)),
    )
    .unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&shirt));
    assert_eq!(rev(wb, session), before, "a drag on a part moves nothing");
    assert!(
        wb.replica(session).unwrap().scene().lock().gizmo().box_only,
        "a box without handles"
    );
}

#[test]
fn a_manual_edit_drafts_a_thread_the_person_can_reword_or_delete() {
    let (mut bench, session) = room();
    let wb = &mut bench.workbench;
    let shirt = shirt(wb, session);
    assert!(
        wb.review_panel(session).unwrap().threads.is_empty(),
        "nothing drafted outside manual mode"
    );

    wb.set_manual_mode(true).unwrap();
    opacity(wb, session, &shirt, 0.5);
    let ResponseBody::EditHistory {
        entries, current, ..
    } = wb
        .send(Command::EditHistoryGet {
            session,
            if_rev: None,
        })
        .unwrap()
        .body
    else {
        panic!("expected EditHistory");
    };
    let newest = entries.iter().find(|e| e.revision == current).unwrap();
    assert!(
        matches!(newest.author, Some(ReviewAuthor::Human { .. })),
        "history names the person: {newest:?}"
    );
    let panel = wb.review_panel(session).unwrap();
    let [card] = &panel.threads[..] else {
        panic!("one draft: {:?}", panel.threads);
    };
    assert_eq!(card.target.name, "Shirt");
    let comment = &card.comments[0];
    assert_eq!(
        comment.body.as_deref(),
        Some("I changed Shirt's opacity by hand.")
    );
    assert_eq!(comment.author, "You");
    assert_eq!(comment.delivery, Some("Not sent"));
    assert!(comment.editable && comment.deletable);

    // A later edit to the same part joins its draft while it is unsent.
    opacity(wb, session, &shirt, 0.25);
    wb.send(Command::NodeSet {
        session,
        node: shirt.clone(),
        patch: NodePatch {
            translate: Some([5.0, 0.0, 0.0]),
            ..NodePatch::default()
        },
    })
    .unwrap();
    let panel = wb.review_panel(session).unwrap();
    assert_eq!(panel.threads.len(), 1);
    assert_eq!(
        panel.threads[0].comments[0].body.as_deref(),
        Some("I changed Shirt's opacity and position by hand.")
    );

    // Another thing gets its own draft.
    let top = root(wb, session);
    wb.send(add_group(session, top, "Hat")).unwrap();
    let panel = wb.review_panel(session).unwrap();
    assert_eq!(panel.threads.len(), 2);
    let hat = panel
        .threads
        .iter()
        .find(|t| t.target.name != "Shirt")
        .unwrap();
    assert_eq!(
        hat.comments[0].body.as_deref(),
        Some("I added Hat by hand.")
    );

    // Reworded, the draft is the person's: a later edit starts another.
    let (thread, id) = (
        panel.threads[1].thread,
        panel.threads[1].comments[0].comment,
    );
    let shirt_thread = panel
        .threads
        .iter()
        .find(|t| t.target.name == "Shirt")
        .unwrap()
        .thread;
    let shirt_comment = panel
        .threads
        .iter()
        .find(|t| t.target.name == "Shirt")
        .unwrap()
        .comments[0]
        .comment;
    wb.edit_comment(
        session,
        shirt_thread,
        shirt_comment,
        "Faded the shirt so the belt shows.",
    )
    .unwrap();
    opacity(wb, session, &shirt, 0.75);
    let panel = wb.review_panel(session).unwrap();
    assert_eq!(panel.threads.len(), 3);
    assert!(
        panel.threads.iter().any(|t| {
            t.comments[0].body.as_deref() == Some("Faded the shirt so the belt shows.")
        })
    );

    wb.delete_comment(session, thread, id).unwrap();
    assert_eq!(wb.review_panel(session).unwrap().threads.len(), 2);
    wb.send_review(session).unwrap();
    bench.settle();
    let panel = bench.workbench.review_panel(session).unwrap();
    assert!(
        panel
            .threads
            .iter()
            .all(|t| t.status == ThreadStatus::Open && t.comments[0].delivery == Some("Sent"))
    );
}

fn save(bench: &mut Bench, session: SessionId, label: &str) {
    bench.workbench.save_version(session, label).unwrap();
    bench.settle();
}

fn names(wb: &Workbench, session: SessionId) -> Vec<String> {
    let model = wb.replica(session).unwrap().model();
    let mut names: Vec<String> = model
        .node_ids()
        .map(|id| model.node(id).unwrap().properties.name.to_string())
        .collect();
    names.sort();
    names
}

#[test]
fn going_back_to_a_version_restores_it_and_stands_in_for_undo() {
    let (mut bench, session) = room();
    let wb = &mut bench.workbench;
    let top = root(wb, session);
    wb.send(add_group(session, top.clone(), "Head")).unwrap();
    save(&mut bench, session, "round 1");
    let wb = &mut bench.workbench;
    let v1 = names(wb, session);
    wb.send(add_group(session, top.clone(), "Hat")).unwrap();
    save(&mut bench, session, "round 2");
    let wb = &mut bench.workbench;
    wb.send(add_group(session, top, "Scarf")).unwrap();

    let menu = wb.versions_view(session, 0).unwrap();
    assert_eq!(
        menu.rows
            .iter()
            .map(|r| r.badge.as_str())
            .collect::<Vec<_>>(),
        ["v2", "v1"],
        "newest first"
    );
    assert!(menu.rows.iter().all(|r| !r.agent));
    assert!(menu.current.selected && menu.rows.iter().all(|r| !r.selected));

    // Holding the view on a version is read-only and changes nothing.
    wb.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let menu = wb.versions_view(session, 0).unwrap();
    assert!(menu.rows[1].selected && !menu.current.selected);
    let banner = wb.versions_view(session, 0).unwrap().banner.unwrap();
    assert_eq!(banner.restore, "Go back to v1");
    assert_eq!(banner.accept.label, "Accept v1");
    wb.back_to_current(session).unwrap();

    // Undo outside manual mode goes back to the newest version, whole.
    assert_eq!(wb.menus().edit[0][0].label, "Go back to v2");
    wb.window_action(WindowAction::Undo).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert!(!names(wb, session).contains(&"Scarf".to_owned()));
    assert!(names(wb, session).contains(&"Hat".to_owned()));

    wb.go_back(session, 1).unwrap();
    bench.settle();
    assert_eq!(names(&bench.workbench, session), v1);
    assert!(
        bench.workbench.go_back(session, 9).is_err(),
        "no such version"
    );
}

#[test]
fn the_connect_card_shows_how_to_attach_an_agent() {
    let (mut bench, session) = room();
    let wb = &mut bench.workbench;
    let status = wb.review_status(session);
    assert_eq!(status.label, "Connect an agent");
    assert!(status.connect);
    assert!(wb.review_panel(session).unwrap().connect);
    assert!(wb.connect_card().is_none(), "closed until asked for");

    wb.set_door(Some(DoorAddress {
        url: "http://127.0.0.1:7123".into(),
        connection: PathBuf::from("/state/catchlight/connection.json"),
        found_by_default: true,
    }));
    wb.window_action(WindowAction::ConnectAgent).unwrap();
    let card = wb.connect_card().unwrap();
    assert_eq!(card.title, "Connect an agent");
    for harness in ["Claude Code", "Codex", "Antigravity"] {
        assert!(card.text.contains(harness), "{harness}");
        assert!(card.prompt.heading.contains(harness), "{harness}");
    }
    assert_eq!(card.skill.install.text, SKILL_INSTALL);
    assert!(card.skill.install.text.contains(SKILL));
    assert!(
        !card.prompt.text.contains(SKILL),
        "the prompt needs no skill: {}",
        card.prompt.text
    );
    assert!(
        card.prompt
            .text
            .contains("Run `catchlight-editor-cli guide` first and follow it.")
    );
    let title = wb.tabs()[0].title.clone();
    assert!(card.prompt.text.contains(&title), "names the model on show");
    assert_eq!(
        card.door,
        [
            ("Address", "http://127.0.0.1:7123".to_owned()),
            (
                "Connection file",
                Path::new("/state/catchlight/connection.json")
                    .display()
                    .to_string()
            ),
            ("Check", "catchlight-editor-cli session list".to_owned()),
        ]
    );
    assert!(card.door_closed.is_none());
    assert!(card.footnote.contains("never starts an agent"));

    wb.set_door(None);
    let card = wb.connect_card().unwrap();
    assert!(card.door.is_empty() && card.door_closed.is_some());
    wb.close_connect();
    assert!(wb.connect_card().is_none());
}

#[test]
fn an_attending_agent_shows_its_name_and_what_it_is_doing() {
    let (mut bench, session) = room();
    common::body(bench.agent(Command::ReviewStatus {
        session,
        agent: catchlight_editor_protocol::ReviewIdentity {
            id: "claude:1".into(),
            name: "Claude".into(),
        },
        activity: Some("fitting hair sway · 3 of 5".into()),
    }));
    common::body(bench.agent(Command::ReviewPoll {
        session,
        agent: catchlight_editor_protocol::ReviewIdentity {
            id: "claude:1".into(),
            name: "Claude".into(),
        },
    }));
    bench.workbench.pump();
    let status = bench.workbench.review_status(session);
    assert_eq!(status.label, "Claude");
    assert_eq!(status.detail, "fitting hair sway · 3 of 5");
    assert!(!status.connect);
}

#[test]
fn an_agents_state_has_one_dot_on_the_chip_the_panel_and_the_card() {
    use catchlight_editor_workbench::panels::review::{AgentDot, AgentPhase};
    let (mut bench, session) = room();
    let claude = catchlight_editor_protocol::ReviewIdentity {
        id: "claude:1".into(),
        name: "Claude".into(),
    };
    let dots = |wb: &mut Workbench| {
        wb.window_action(WindowAction::ConnectAgent).unwrap();
        let card = wb.connect_card().unwrap().dot;
        let line = wb.review_panel(session).unwrap().agent.phase.dot();
        (wb.review_status(session).phase.dot(), line, card)
    };
    assert_eq!(
        dots(&mut bench.workbench),
        (AgentDot::Grey, AgentDot::Grey, AgentDot::Grey)
    );

    // Heard from but not listening: away.
    common::body(bench.agent(Command::ReviewStatus {
        session,
        agent: claude.clone(),
        activity: Some("Round 3 ready".into()),
    }));
    bench.workbench.pump();
    assert_eq!(
        bench.workbench.review_status(session).phase,
        AgentPhase::Away
    );
    assert_eq!(
        dots(&mut bench.workbench),
        (AgentDot::Amber, AgentDot::Amber, AgentDot::Amber),
        "away is amber on the card too"
    );

    common::body(bench.agent(Command::ReviewPoll {
        session,
        agent: claude,
    }));
    bench.workbench.pump();
    assert_eq!(
        dots(&mut bench.workbench),
        (AgentDot::Green, AgentDot::Green, AgentDot::Green)
    );
    assert_eq!(AgentPhase::Working.dot(), AgentDot::Accent);
}

#[test]
fn an_export_compresses_textures_until_that_is_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = bench.workbench.new_session().unwrap();
    let shirt = shirt(&mut bench.workbench, session);
    paint(&mut bench, session, &shirt);
    save(&mut bench, session, "round 1");
    let wb = &mut bench.workbench;
    wb.accept_version(session, Some(1)).unwrap();
    // The live model moves on from the accepted version.
    opacity(wb, session, &shirt, 0.5);

    let out = dir.path().join("out.clm");
    let export = |bench: &mut Bench, live: bool| {
        let wb = &mut bench.workbench;
        if live {
            wb.export_live_clm(session, &out).unwrap();
        } else {
            wb.export_clm(session, &out).unwrap();
        }
        bench.settle();
        let notice = bench.workbench.notices().last().unwrap().text.clone();
        (std::fs::read(&out).unwrap(), notice)
    };
    let live = bench.workbench.replica(session).unwrap().model().clone();
    let (bytes, notice) = export(&mut bench, true);
    assert_eq!(notice, "Exported out.clm with compressed textures");
    let file = clm::decode(&bytes).unwrap();
    assert_eq!(file.doc, live.to_clm_structure().unwrap());
    assert_eq!(file.textures[0].encoding, clm::TextureEncoding::Webp);

    let (bytes, notice) = export(&mut bench, false);
    assert_eq!(notice, "Exported v1 as out.clm with compressed textures");
    let accepted = clm::decode(&bytes).unwrap();
    assert_ne!(accepted.doc, file.doc);
    assert_eq!(accepted.textures, file.textures);

    let toggle = WindowAction::ToggleCompressExports;
    bench.workbench.window_action(toggle).unwrap();
    let (bytes, notice) = export(&mut bench, true);
    assert_eq!(notice, "Exported out.clm");
    assert!(bytes == live.to_clm_bytes().unwrap());
    let (bytes, notice) = export(&mut bench, false);
    assert_eq!(notice, "Exported v1 as out.clm");
    assert_eq!(clm::decode(&bytes).unwrap().doc, accepted.doc);
}

#[test]
fn compressing_exports_is_switched_with_no_model_open_and_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let remembering = || {
        let (host, storage) = gated();
        let mut bench = Bench::over(host, storage);
        let memory = WindowMemory::in_dir(dir.path());
        bench.workbench.set_window_memory(Some(memory));
        bench
    };
    let mut first = remembering();
    let wb = &mut first.workbench;
    let toggle = WindowAction::ToggleCompressExports;
    let item = |wb: &Workbench| {
        let file = wb.menus().file.concat();
        let item = file.into_iter().find(|c| c.action == toggle).unwrap();
        assert!(item.enabled);
        item.pressed
    };
    let row = |wb: &Workbench| {
        let mut rows = wb.palette_commands().into_iter();
        let row = rows.find(|c| c.run == PaletteRun::Action(toggle)).unwrap();
        assert!(row.enabled);
        row.label
    };
    assert!(wb.compress_exports(), "on by default");
    assert_eq!(item(wb), Some(true));
    assert_eq!(row(wb), "Turn export compression off");
    wb.window_action(toggle).unwrap();
    assert_eq!(item(wb), Some(false));
    assert_eq!(row(wb), "Turn export compression on");
    assert!(!remembering().workbench.compress_exports());
}

#[test]
fn the_accepted_version_is_kept_ticked_and_exported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mika.clp");
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    wb.save_as(session, &path).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let top = root(wb, session);
    wb.send(add_group(session, top.clone(), "Head")).unwrap();
    save(&mut bench, session, "round 1");
    let v1 = names(&bench.workbench, session);
    let wb = &mut bench.workbench;
    wb.send(add_group(session, top, "Hat")).unwrap();
    save(&mut bench, session, "round 2");

    let wb = &mut bench.workbench;
    wb.accept_version(session, Some(1)).unwrap();
    assert_eq!(wb.accepted_version(session), Some(1));
    let menu = wb.versions_view(session, 0).unwrap();
    assert!(menu.rows[1].accepted && !menu.rows[0].accepted);
    let file = wb.menus().file[1].clone();
    assert_eq!(file[2].label, "Export v1 (accepted)…");
    assert_eq!(file[3].action, WindowAction::ExportLive);

    wb.close(session).unwrap();
    bench.settle();
    bench.workbench.open_file(&path).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let session = wb.active().unwrap();
    assert_eq!(
        wb.accepted_version(session),
        Some(1),
        "kept with the project"
    );
    assert!(wb.versions_view(session, 0).unwrap().rows[1].accepted);

    let out = dir.path().join("out.clm");
    wb.export_clm(session, &out).unwrap();
    bench.settle();
    let exported = catchlight_core::Model::from_clm_bytes(&std::fs::read(&out).unwrap()).unwrap();
    let mut exported_names: Vec<String> = exported
        .node_ids()
        .map(|id| exported.node(id).unwrap().properties.name.to_string())
        .collect();
    exported_names.sort();
    assert_eq!(exported_names, v1, "Export writes the accepted version");

    let live = dir.path().join("live.clm");
    bench.workbench.export_live_clm(session, &live).unwrap();
    bench.settle();
    let live = catchlight_core::Model::from_clm_bytes(&std::fs::read(&live).unwrap()).unwrap();
    assert_eq!(
        live.node_ids().count(),
        v1.len() + 1,
        "and the live model on request"
    );

    let wb = &mut bench.workbench;
    wb.accept_version(session, None).unwrap();
    assert_eq!(wb.accepted_version(session), None);
    assert_eq!(wb.menus().file[1][2].label, "Export model…");
}

#[test]
fn the_pose_instrument_lists_controls_first_and_never_edits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    let wb = &mut bench.workbench;
    wb.choose_instrument(Instrument::Pose);
    assert_eq!(wb.workspace(session).unwrap().dock, DockPanel::Pose);

    let pose = wb.pose_view(session).unwrap();
    assert_eq!(
        pose.sections.iter().map(|s| s.kind).collect::<Vec<_>>(),
        [
            PoseKind::Controls,
            PoseKind::Expressions,
            PoseKind::Visemes,
            PoseKind::All
        ]
    );
    let controls = &pose.sections[0];
    assert!(!controls.rows.is_empty(), "Lan's mapped controls");
    assert!(
        controls
            .rows
            .iter()
            .all(|r| matches!(r.input, PoseInput::Control(_)))
    );
    assert!(!pose.sections[1].rows.is_empty() && !pose.sections[2].rows.is_empty());
    let all = &pose.sections[3];
    assert!(
        all.folds && !all.open && all.rows.is_empty(),
        "raw params wait"
    );
    assert!(pose.sections[..3].iter().all(|s| s.folds && s.open));

    let before = rev(wb, session);
    let input = controls.rows[0].input.clone();
    wb.pose(session, &input, Some(0.5)).unwrap();
    let PoseInput::Control(name) = &input else {
        unreachable!()
    };
    assert_eq!(
        wb.replica(session).unwrap().inputs().controls.get(name),
        Some(&0.5)
    );
    let row = wb.pose_view(session).unwrap().sections[0].rows[0].clone();
    assert!(row.set && (row.value - 0.5).abs() < 1e-6);
    wb.replica_mut(session).unwrap().set_pose_all(true);
    let all = &wb.pose_view(session).unwrap().sections[3];
    assert!(all.open && !all.rows.is_empty());
    assert!(
        all.rows
            .iter()
            .all(|r| matches!(r.input, PoseInput::Param(_)))
    );
    assert_eq!(rev(wb, session), before, "posing is never an edit");

    // A group folds to its title.
    wb.replica_mut(session)
        .unwrap()
        .fold_pose_group(PoseKind::Expressions, false);
    let expressions = &wb.pose_view(session).unwrap().sections[1];
    assert!(!expressions.open && expressions.rows.is_empty());
}

#[test]
fn inspect_reads_the_tree_and_hides_in_the_view_only() {
    let (mut bench, session) = room();
    let wb = &mut bench.workbench;
    let shirt = shirt(wb, session);
    assert!(
        !wb.workspace(session).unwrap().room.unwrap().inspect,
        "folded by default"
    );
    wb.window_action(WindowAction::Inspect).unwrap();
    assert!(wb.workspace(session).unwrap().room.unwrap().inspect);
    let view_menu: Vec<_> = wb.menus().view.into_iter().flatten().collect();
    let entry = view_menu
        .iter()
        .find(|c| c.action == WindowAction::Inspect)
        .unwrap();
    assert_eq!(entry.pressed, Some(true), "View → Inspect shows it open");
    wb.inspect_select(session, &shirt).unwrap();
    let view = wb.inspect_view(session).unwrap();
    let row = view.rows.iter().find(|r| r.node == shirt).unwrap();
    assert_eq!(
        (row.name.as_str(), row.kind, row.depth),
        ("Shirt", "Part", 1)
    );
    assert!(row.selected && !row.hide.hidden);
    assert_eq!(row.hide.label, "Hide Shirt");
    assert_eq!(
        row.comment.target,
        ReviewTarget::Node {
            node: shirt.clone()
        }
    );
    let properties = view.properties.unwrap();
    assert_eq!(properties.name, "Shirt");
    assert!(properties.lines.iter().any(|l| l.label == "Opacity"));

    let before = rev(wb, session);
    wb.set_hidden(session, &shirt, true).unwrap();
    let view = wb.inspect_view(session).unwrap();
    assert!(
        view.rows
            .iter()
            .find(|r| r.node == shirt)
            .unwrap()
            .hide
            .hidden
    );
    assert_eq!(rev(wb, session), before, "hiding is never an edit");
    wb.set_hidden(session, &shirt, false).unwrap();
    assert!(!wb.replica(session).unwrap().hidden(&shirt));
}

/// Lan, copied to pose, with the review room around her.
fn lan_room() -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    (bench, session, dir)
}

#[test]
fn every_param_leaves_out_what_motion_responses_write() {
    let (mut bench, session, _dir) = lan_room();
    let ResponseBody::Params { params } = common::body(
        bench
            .host
            .handle(Request::new(9200, Command::ParamList { session })),
    ) else {
        panic!("a param list")
    };
    let driven: Vec<String> = params
        .iter()
        .filter(|p| p.driven_by.is_some())
        .map(|p| p.id.to_string())
        .collect();
    assert!(!driven.is_empty(), "Lan's hair follows motion");
    let wb = &mut bench.workbench;
    wb.replica_mut(session).unwrap().set_pose_all(true);
    let all = wb.pose_view(session).unwrap().sections[3].clone();
    assert!(!all.rows.is_empty());
    assert!(
        all.rows.iter().all(|row| !driven.contains(&row.id)),
        "nobody poses a param that follows motion"
    );
    assert_eq!(
        all.rows.len(),
        params.len() - driven.len(),
        "every other param stays"
    );
}

#[test]
fn the_person_reads_the_selection_and_the_composer_by_plain_labels() {
    let (mut bench, session, _dir) = lan_room();
    let ResponseBody::Params { params } = common::body(
        bench
            .host
            .handle(Request::new(9201, Command::ParamList { session })),
    ) else {
        panic!("a param list")
    };
    let param = params.iter().find(|p| p.name.contains('_')).unwrap();
    let wb = &mut bench.workbench;
    let iris = NodeId::new("irides-l").unwrap();
    wb.select(session, Some(iris.clone())).unwrap();
    wb.replica_mut(session)
        .unwrap()
        .select_param(Some(param.id.clone()));
    assert_eq!(wb.status_bar().selection.as_deref(), Some("Left iris"));
    let new = wb.review_panel(session).unwrap().new_comment.unwrap();
    assert_eq!(new.text, "Comment on left iris");
    assert_eq!(new.title, "Comment on left iris (C)");

    wb.compose(session, Some(new.target)).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(composer.field, "Comment on left iris");
    assert_eq!(
        composer
            .choices
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Left iris",
            param_label(&param.name).as_str(),
            "Whole model"
        ],
        "the artwork is offered in manual mode alone"
    );

    let artwork = ReviewTarget::Texture {
        texture: TexId::new("tex-0").unwrap(),
    };
    wb.compose(session, Some(artwork)).unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(composer.field, "Comment on back hair’s artwork");
    wb.compose(session, None).unwrap();

    wb.set_manual_mode(true).unwrap();
    assert_eq!(wb.status_bar().selection.as_deref(), Some("irides-l"));
    wb.compose(session, Some(ReviewTarget::Node { node: iris }))
        .unwrap();
    let composer = wb.review_panel(session).unwrap().composer.unwrap();
    assert_eq!(composer.field, "Comment on irides-l");
    assert!(
        composer
            .choices
            .iter()
            .any(|c| matches!(c.target, ReviewTarget::Texture { .. })),
        "manual mode offers the part's artwork"
    );
}

#[test]
fn pose_rows_read_as_a_person_names_them_with_their_ids_beside() {
    let (mut bench, session, _dir) = lan_room();
    let wb = &mut bench.workbench;
    wb.replica_mut(session).unwrap().set_pose_all(true);
    let pose = wb.pose_view(session).unwrap();
    let yaw = pose.sections[0]
        .rows
        .iter()
        .find(|row| row.id == "head_yaw")
        .unwrap();
    assert_eq!(yaw.label, "Head turn");
    assert_eq!(yaw.clear_label, "Clear Head turn");
    let expression = &pose.sections[1].rows[0];
    assert_eq!(
        expression.label, expression.id,
        "expressions keep their names"
    );
    for row in &pose.sections[3].rows {
        assert!(
            !row.label.contains('_'),
            "{} reads in words: {}",
            row.id,
            row.label
        );
    }

    for search in ["turn", "head_yaw"] {
        wb.set_pose_search(session, search);
        let pose = wb.pose_view(session).unwrap();
        assert!(
            pose.sections[0].rows.iter().any(|row| row.id == "head_yaw"),
            "“{search}” finds the head's turn by its label or its id"
        );
    }
}

#[test]
fn the_pose_filter_finds_rows_in_every_group_and_hides_empty_groups() {
    let (mut bench, session, _dir) = lan_room();
    let wb = &mut bench.workbench;
    wb.choose_instrument(Instrument::Pose);
    wb.set_pose_search(session, "HEAD");
    let pose = wb.pose_view(session).unwrap();
    assert_eq!(pose.search, "HEAD");
    assert!(pose.no_match.is_none());
    let kinds: Vec<PoseKind> = pose.sections.iter().map(|s| s.kind).collect();
    assert!(kinds.contains(&PoseKind::Controls), "head_yaw and its kin");
    assert!(
        !kinds.contains(&PoseKind::All),
        "All's head params are the controls above, listed once"
    );
    for section in &pose.sections {
        assert!(section.open && !section.folds && !section.rows.is_empty());
        assert!(
            section.rows.iter().all(|row| (row.label.clone() + &row.id)
                .to_lowercase()
                .contains("head")),
            "{:?}",
            section.kind
        );
    }

    wb.set_pose_search(session, "no such control");
    let pose = wb.pose_view(session).unwrap();
    assert!(pose.sections.is_empty(), "empty groups are hidden");
    assert!(pose.no_match.is_some());

    wb.set_pose_search(session, "");
    let pose = wb.pose_view(session).unwrap();
    assert_eq!(pose.sections.len(), 4);
    assert!(!pose.sections[3].open, "All folds again");
}

#[test]
fn a_pose_search_lists_a_control_once_not_again_under_all() {
    let (mut bench, session, _dir) = lan_room();
    let wb = &mut bench.workbench;
    wb.choose_instrument(Instrument::Pose);
    let labels = |pose: &PoseView, kind: PoseKind| -> Vec<String> {
        pose.sections
            .iter()
            .find(|s| s.kind == kind)
            .map_or_else(Vec::new, |s| {
                s.rows.iter().map(|r| r.label.clone()).collect()
            })
    };
    wb.replica_mut(session).unwrap().set_pose_all(true);
    let everything = wb.pose_view(session).unwrap();
    let controls = labels(&everything, PoseKind::Controls);
    let all = labels(&everything, PoseKind::All);
    let shared: Vec<&String> = controls.iter().filter(|c| all.contains(c)).collect();
    assert!(!shared.is_empty(), "Lan has params named as her controls");

    wb.set_pose_search(session, "head");
    let found = wb.pose_view(session).unwrap();
    let controls = labels(&found, PoseKind::Controls);
    assert!(!controls.is_empty());
    let all = labels(&found, PoseKind::All);
    assert!(
        all.iter().all(|param| !controls.contains(param)),
        "listed under Controls, not again under All: {all:?}"
    );

    wb.set_pose_search(session, "");
    let unfiltered = wb.pose_view(session).unwrap();
    assert_eq!(
        labels(&unfiltered, PoseKind::All),
        labels(&everything, PoseKind::All),
        "without a search All is unchanged"
    );
}

#[test]
fn the_left_panels_width_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, _session) = room();
    let wb = &mut bench.workbench;
    wb.set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert_eq!(wb.left_panel_width(), None);
    wb.remember_left_panel(312);
    assert_eq!(
        WindowMemory::in_dir(dir.path()).read().left_panel,
        Some(312)
    );
    let (mut next, _) = room();
    next.workbench
        .set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert_eq!(next.workbench.left_panel_width(), Some(312));
}

#[test]
fn the_brief_starts_folded_and_the_window_remembers_it_and_the_right_panel() {
    let (mut bench, session) = room();
    let memory = tempfile::tempdir().unwrap();
    let wb = &mut bench.workbench;
    wb.set_window_memory(Some(WindowMemory::in_dir(memory.path())));
    assert!(wb.brief_folded(), "folded to one line at first");
    assert!(wb.review_panel(session).unwrap().brief_folded);
    assert_eq!(wb.right_panel_width(), None);

    wb.fold_brief(false);
    wb.remember_right_panel(412);
    assert!(!wb.review_panel(session).unwrap().brief_folded);
    let remembered = WindowMemory::in_dir(memory.path()).read();
    assert!(remembered.brief_open);
    assert_eq!(remembered.right_panel, Some(412));

    let (host, storage) = gated();
    let mut next = Bench::over(host, storage);
    next.workbench
        .set_window_memory(Some(WindowMemory::in_dir(memory.path())));
    assert!(!next.workbench.brief_folded(), "open again on the next run");
    assert_eq!(next.workbench.right_panel_width(), Some(412));
}
