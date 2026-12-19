//! What the editor around the viewport offers in each mode, and the
//! panels' gates agreeing with it.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use catchlight_editor_protocol::{
    Command, MeshSetArgs, NodeId, NodeKindArg, Request, ResponseBody, ReviewAuthor, ReviewTarget,
    SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::chrome::WindowAction;
use catchlight_editor_workbench::panels::properties::PropertiesView;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::panels::structure::{MESH_HOLDS, RECORD_REPLACES};
use catchlight_editor_workbench::panels::versions::{VIEWING_HOLDS, VIEWING_STATE};
use catchlight_editor_workbench::workspace::{
    DockPanel, DockTab, LeftTab, NO_MODEL_ARTWORK, NO_MODEL_DOCK, NO_MODEL_SIDE,
    NO_MODEL_STRUCTURE, NoModelLeft, SidePanel, SideTab, Workspace,
};
use catchlight_editor_workbench::{Background, Mode, Tool, Workbench};

use common::{Bench, add_param, body, gated, root};

/// A session holding `Panel`, a textured square part, selected, and one
/// param.
fn rig() -> (Bench, SessionId, NodeId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    // The setup's edits draft no threads; the tests are manual mode's.
    wb.set_manual_mode(false).unwrap();
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let panel = match wb
        .send(Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Part,
            name: Some("Panel".into()),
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
            node: panel.clone(),
            verts: vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    add_param(wb, session);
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
                node: panel.clone(),
                encoding: TextureEncoding::Tga,
                texture: None,
            },
        ),
        attachments,
    );
    body(reply);
    let wb = &mut bench.workbench;
    wb.pump();
    wb.select(session, Some(panel.clone())).unwrap();
    bench.workbench.set_manual_mode(true).unwrap();
    (bench, session, panel)
}

fn workspace(wb: &Workbench, session: SessionId) -> Workspace {
    wb.workspace(session).unwrap()
}

fn dock_labels(workspace: &Workspace) -> Vec<&'static str> {
    workspace.dock_tabs.iter().map(|t| t.label).collect()
}

fn active_side(workspace: &Workspace) -> SideTab {
    workspace.side_tabs.iter().find(|t| t.active).unwrap().tab
}

#[test]
fn arrange_mode_offers_every_panel() {
    let (mut bench, session, _) = rig();
    let wb = &mut bench.workbench;
    let arrange = workspace(wb, session);
    assert_eq!(arrange.mode, Mode::Arrange);
    assert!(!arrange.structure_inert && !arrange.editing_bar && !arrange.mesh_tools);
    assert!(arrange.canvas_chrome && arrange.reset_pose);
    assert_eq!(
        dock_labels(&arrange),
        [
            "Params",
            "Bindings",
            "Controls",
            "Expressions",
            "Animations",
            "Scene"
        ]
    );
    assert!(arrange.side_tabs.iter().all(|t| t.enabled));
    assert_eq!(arrange.side, SidePanel::Properties);
    assert_eq!(arrange.dock, DockPanel::Params);

    assert!(wb.choose_side_tab(SideTab::Model));
    assert!(wb.choose_dock_tab(DockTab::Controls));
    let arrange = workspace(wb, session);
    assert_eq!(arrange.side, SidePanel::Model);
    assert_eq!(arrange.dock, DockPanel::Controls);
    wb.set_dock_open(false);
    assert!(!workspace(wb, session).dock_open);
}

#[test]
fn mesh_mode_holds_the_structure_and_the_dock() {
    let (mut bench, session, _) = rig();
    let wb = &mut bench.workbench;
    wb.choose_side_tab(SideTab::Model);
    wb.choose_dock_tab(DockTab::Animations);
    wb.set_mode(session, Mode::Mesh).unwrap();
    let mesh = workspace(wb, session);
    assert!(mesh.structure_inert && mesh.editing_bar && mesh.mesh_tools);
    assert!(!mesh.canvas_chrome && !mesh.reset_pose);
    assert_eq!(mesh.side, SidePanel::MeshInspector);
    assert_eq!(
        active_side(&mesh),
        SideTab::Properties,
        "Model is not offered"
    );
    assert!(!mesh.side_tabs[1].enabled);
    assert_eq!(
        mesh.dock_tabs.len(),
        6,
        "the tabs stay; their panels are held"
    );
    assert_eq!(mesh.dock, DockPanel::Held(MESH_HOLDS));
    assert!(!wb.choose_side_tab(SideTab::Model));

    wb.choose_side_tab(SideTab::Review);
    assert_eq!(workspace(wb, session).side, SidePanel::Review);
}

#[test]
fn record_mode_replaces_the_properties_and_the_bindings() {
    let (mut bench, session, _) = rig();
    let wb = &mut bench.workbench;
    wb.choose_dock_tab(DockTab::Expressions);
    wb.set_dock_open(false);
    wb.set_mode(session, Mode::Record).unwrap();
    let record = workspace(wb, session);
    assert!(!record.structure_inert && record.editing_bar && !record.mesh_tools);
    assert!(record.canvas_chrome && record.reset_pose);
    assert_eq!(record.side, SidePanel::RecordInspector);
    assert_eq!(dock_labels(&record), ["Params", "Keypoints"]);
    assert!(record.dock_open, "record mode opens the dock");
    assert_eq!(record.dock, DockPanel::RecordKeys);
    assert!(!wb.choose_dock_tab(DockTab::Controls));
    assert!(wb.choose_dock_tab(DockTab::Params));
    assert_eq!(workspace(wb, session).dock, DockPanel::Params);

    wb.set_mode(session, Mode::Arrange).unwrap();
    let arrange = workspace(wb, session);
    assert_eq!(arrange.dock, DockPanel::Params, "arrange returns to params");
    assert_eq!(arrange.side, SidePanel::Properties);
}

#[test]
fn the_panels_gates_agree_with_each_mode() {
    let (mut bench, session, panel) = rig();
    let wb = &mut bench.workbench;
    wb.set_mode(session, Mode::Record).unwrap();
    let refused = wb
        .commit_node_name(session, panel.clone(), "Renamed")
        .unwrap_err();
    assert_eq!(refused.message, RECORD_REPLACES);
    assert_eq!(
        wb.add_binding(session).unwrap_err().message,
        RECORD_REPLACES
    );
    assert!(wb.duplicate_selected(session).is_err());
    match wb.replica(session).unwrap().properties_panel() {
        PropertiesView::Node(node) => assert!(node.inert),
        PropertiesView::Empty(_) => panic!("a node is selected"),
    }

    wb.set_mode(session, Mode::Mesh).unwrap();
    let refused = wb
        .commit_node_name(session, panel.clone(), "Renamed")
        .unwrap_err();
    assert_eq!(refused.message, MESH_HOLDS);

    wb.set_mode(session, Mode::Arrange).unwrap();
    wb.commit_node_name(session, panel.clone(), "Renamed")
        .unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!(
        replica
            .model()
            .node(&panel)
            .unwrap()
            .properties
            .name
            .as_str(),
        "Renamed"
    );
}

fn review_tab(workspace: &Workspace) -> (usize, bool) {
    let tab = workspace
        .side_tabs
        .iter()
        .find(|t| t.tab == SideTab::Review)
        .unwrap();
    (tab.count, tab.attention)
}

#[test]
fn review_marks_its_tab_and_the_rows_it_is_about() {
    let (mut bench, session, panel) = rig();
    let wb = &mut bench.workbench;
    wb.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    assert_eq!(review_tab(&workspace(wb, session)), (0, false));
    let replica = wb.replica(session).unwrap();
    let card = replica.params_panel().posed[0].clone();
    assert!(card.review.is_none());
    assert_eq!(card.comment.label, format!("Comment on {}", card.name));
    assert_eq!(
        card.comment.target,
        ReviewTarget::Param {
            param: card.param.clone()
        }
    );
    match replica.properties_panel() {
        PropertiesView::Node(node) => assert_eq!(node.comment.label, "Comment on Panel"),
        PropertiesView::Empty(_) => panic!("a node is selected"),
    }

    let target = ReviewTarget::Node {
        node: panel.clone(),
    };
    wb.compose(session, Some(target)).unwrap();
    let thread = wb.submit_comment(session, "Too dark").unwrap();
    assert_eq!(
        review_tab(&workspace(wb, session)),
        (1, false),
        "one to send"
    );
    let tree = wb.replica(session).unwrap().structure_panel();
    let row = tree.rows.iter().find(|r| r.node == panel).unwrap();
    let badge = row.review.as_ref().unwrap();
    assert_eq!(badge.count, 1);
    assert_eq!(badge.label, "1 open thread on Panel");
    assert!(tree.rows.iter().filter(|r| r.review.is_some()).count() == 1);

    wb.send_review(session).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(review_tab(&workspace(wb, session)), (0, false));
    body(bench.agent(Command::ReviewCommentAdd {
        session,
        thread,
        author: ReviewAuthor::Agent {
            id: "agent-1".into(),
            name: "Fixer".into(),
        },
        body: "Lighter now".into(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: Vec::new(),
    }));
    bench.workbench.pump();
    let wb = &bench.workbench;
    assert_eq!(
        review_tab(&workspace(wb, session)),
        (1, true),
        "a reply to read"
    );
    let tree = wb.replica(session).unwrap().structure_panel();
    let row = tree.rows.iter().find(|r| r.node == panel).unwrap();
    assert!(row.review.as_ref().unwrap().attention);
}

#[test]
fn viewing_a_version_holds_every_edit_but_review() {
    let (mut bench, session, panel) = rig();
    bench.workbench.save_version(session, "first").unwrap();
    bench.settle();
    let live = workspace(&bench.workbench, session);
    assert!(!live.viewing && !live.side_inert);
    assert!(live.versions && live.save_version);
    assert!(bench.workbench.menus().file[1][0].enabled);

    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let viewing = workspace(wb, session);
    assert!(viewing.viewing && viewing.structure_inert && viewing.side_inert);
    assert!(
        viewing.versions,
        "the trigger goes back or to another version"
    );
    assert!(!viewing.save_version);
    let toolbar = wb.toolbar();
    assert!(
        !wb.menus().file[1][0].enabled
            && !toolbar.undo.unwrap().enabled
            && !toolbar.redo.unwrap().enabled
    );
    assert_eq!(wb.status_bar().save.unwrap().text, VIEWING_STATE);
    let modes = wb.replica(session).unwrap().mode_buttons();
    assert!(modes[0].enabled && !modes[1].enabled && !modes[2].enabled);
    assert!(wb.versions_view(session, 0).unwrap().banner.is_some());
    let shown = wb.shown(session).unwrap();
    assert!(shown.read_only() && shown.session() != session);
    assert!(shown.structure_panel().inert);
    match wb.replica(session).unwrap().properties_panel() {
        PropertiesView::Node(node) => assert!(node.inert),
        PropertiesView::Empty(_) => panic!("a node is selected"),
    }
    assert!(wb.replica(session).unwrap().structure_panel().inert);

    let held = |refused: catchlight_editor_workbench::Refusal| {
        assert_eq!(refused.message, VIEWING_HOLDS);
    };
    held(
        wb.commit_node_name(session, panel.clone(), "Renamed")
            .unwrap_err(),
    );
    held(wb.add_binding(session).unwrap_err());
    held(wb.set_mode(session, Mode::Mesh).unwrap_err());
    held(wb.set_mode(session, Mode::Record).unwrap_err());
    held(wb.undo(session).unwrap_err());
    held(wb.save(session).unwrap_err());
    held(wb.redo(session).unwrap_err());
    held(wb.save_version(session, "second").unwrap_err());
    assert!(!wb.versions_view(session, 0).unwrap().save.enabled);

    wb.choose_side_tab(SideTab::Review);
    let review = workspace(wb, session);
    assert!(review.viewing && !review.side_inert, "review stays live");

    wb.back_to_current(session).unwrap();
    let back = workspace(wb, session);
    assert!(!back.viewing && back.save_version);
    assert!(wb.menus().file[1][0].enabled);
    assert!(wb.replica(session).unwrap().mode_buttons()[2].enabled);
    wb.commit_node_name(session, panel, "Renamed").unwrap();
}

#[test]
fn with_no_model_open_the_panels_keep_their_tabs_and_take_nothing() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let shown = wb.no_model().unwrap();
    let labels = |tabs: &[catchlight_editor_workbench::workspace::TabButton<LeftTab>]| {
        tabs.iter()
            .map(|t| (t.label, t.active, t.enabled))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(&shown.left_tabs),
        [("Structure", true, true), ("Artwork", false, true)]
    );
    match &shown.left {
        NoModelLeft::Structure {
            add_enabled,
            empty,
            import,
            duplicate,
            delete,
        } => {
            assert!(!add_enabled);
            assert_eq!(*empty, NO_MODEL_STRUCTURE);
            assert_eq!(
                (import.control.action, import.control.enabled),
                (WindowAction::ImportArtwork, false)
            );
            assert_eq!(
                (duplicate.action, duplicate.label, duplicate.enabled),
                (WindowAction::Duplicate, "Duplicate selected node", false)
            );
            assert_eq!(
                (delete.action, delete.icon, delete.enabled),
                (WindowAction::Delete, "trash", false)
            );
        }
        other => panic!("{other:?}"),
    }
    let side: Vec<_> = shown
        .side_tabs
        .iter()
        .map(|t| (t.label, t.active, t.enabled, t.count))
        .collect();
    assert_eq!(
        side,
        [
            ("Properties", true, true, 0),
            ("Model", false, true, 0),
            ("Review", false, true, 0)
        ]
    );
    assert_eq!(shown.side, NO_MODEL_SIDE);
    let dock: Vec<_> = shown.dock_tabs.iter().map(|t| t.label).collect();
    assert_eq!(
        dock,
        [
            "Params",
            "Bindings",
            "Controls",
            "Expressions",
            "Animations",
            "Scene"
        ]
    );
    assert!(shown.dock_open && !shown.reset_pose);
    assert_eq!(
        (shown.sweep.enabled, shown.sweep.label, shown.sweep.icon),
        (false, "Play sweep", "play")
    );
    assert_eq!(shown.dock, NO_MODEL_DOCK);

    let changes = wb.changes();
    wb.choose_left_tab(LeftTab::Artwork);
    wb.choose_side_tab(SideTab::Review);
    wb.set_dock_open(false);
    wb.choose_dock_tab(DockTab::Animations);
    assert!(wb.changes() > changes, "a choice redraws");
    let shown = wb.no_model().unwrap();
    assert_eq!(
        shown.left,
        NoModelLeft::Artwork {
            empty: NO_MODEL_ARTWORK,
            import: wb.artwork_import(),
        }
    );
    assert!(shown.side_tabs[2].active, "the choice is remembered");
    assert!(shown.dock_open && shown.dock_tabs[4].active);

    wb.new_session().unwrap();
    assert!(wb.no_model().is_none(), "a model draws its own panels");
}

#[test]
fn the_tab_choice_is_the_windows_across_models() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = wb.new_session().unwrap();
    wb.choose_left_tab(LeftTab::Artwork);
    assert!(wb.choose_side_tab(SideTab::Model));
    assert!(wb.choose_dock_tab(DockTab::Expressions));
    wb.toggle_focus();

    let second = wb.new_session().unwrap();
    assert_eq!(wb.active(), Some(second));
    let shown = workspace(wb, second);
    assert!(shown.left_tabs[1].active, "the left tab holds");
    assert_eq!(shown.side, SidePanel::Model);
    assert_eq!(shown.dock, DockPanel::Expressions);
    assert!(shown.focus);
    wb.switch_to(first).unwrap();
    assert_eq!(workspace(wb, first).dock, DockPanel::Expressions);

    // Showing a model in record mode follows its mode, as switching back
    // to one in arrange mode does.
    wb.set_mode(second, Mode::Record).unwrap();
    wb.switch_to(second).unwrap();
    assert_eq!(workspace(wb, second).dock, DockPanel::RecordKeys);
    wb.switch_to(first).unwrap();
    assert_eq!(workspace(wb, first).dock, DockPanel::Params);
}

#[test]
fn the_tab_choice_outlives_the_last_model() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    let wb = &mut bench.workbench;
    wb.choose_left_tab(LeftTab::Artwork);
    wb.choose_side_tab(SideTab::Review);
    wb.set_dock_open(false);
    wb.close(session).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.active(), None);
    let none = wb.no_model().unwrap();
    assert!(none.left_tabs[1].active && none.side_tabs[2].active);
    assert!(!none.dock_open);
    assert!(matches!(none.left, NoModelLeft::Artwork { .. }));

    let next = wb.new_session().unwrap();
    let shown = workspace(wb, next);
    assert!(shown.left_tabs[1].active);
    assert_eq!(shown.side, SidePanel::Review);
    assert!(!shown.dock_open);
}

#[test]
fn a_modes_panel_gives_way_to_the_chosen_tab_when_it_ends() {
    let (mut bench, session, _) = rig();
    let wb = &mut bench.workbench;
    assert!(wb.choose_side_tab(SideTab::Model));
    wb.set_mode(session, Mode::Mesh).unwrap();
    assert_eq!(workspace(wb, session).side, SidePanel::MeshInspector);
    wb.cancel_mesh(session).unwrap();
    assert_eq!(workspace(wb, session).side, SidePanel::Model);

    wb.set_mode(session, Mode::Record).unwrap();
    assert_eq!(workspace(wb, session).side, SidePanel::RecordInspector);
    wb.set_mode(session, Mode::Arrange).unwrap();
    assert_eq!(workspace(wb, session).side, SidePanel::Model);
}

#[test]
fn the_tool_and_grid_are_the_windows_across_models() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = wb.new_session().unwrap();
    let second = wb.new_session().unwrap();
    assert_eq!(wb.active(), Some(second));
    wb.set_tool(Tool::Hand);
    wb.toggle_grid();
    let shown = |wb: &Workbench, session| {
        let scene = wb.replica(session).unwrap().scene().lock();
        (scene.tool(), scene.background() == Background::Dots)
    };
    assert_eq!(shown(wb, second), (Tool::Hand, true));

    wb.switch_to(first).unwrap();
    assert_eq!(
        shown(wb, first),
        (Tool::Hand, true),
        "the switch keeps both"
    );
    let canvas = wb.canvas_chrome();
    assert_eq!(canvas.tools.unwrap()[1].pressed, Some(true));
    assert_eq!(canvas.grid.pressed, Some(true));

    let third = wb.new_session().unwrap();
    assert_eq!(
        shown(wb, third),
        (Tool::Hand, true),
        "a new model takes them"
    );
    wb.set_tool(Tool::Select);
    wb.toggle_grid();
    assert_eq!(shown(wb, first), (Tool::Select, false));
}
