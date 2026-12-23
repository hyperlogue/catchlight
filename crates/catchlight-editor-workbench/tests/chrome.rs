//! The window's chrome as the workbench describes it: the toolbar, menus,
//! status bar, canvas chrome, busy states and the prompts' wording.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Command, MeshSetArgs, NodeId, NodeKindArg, Request, ResponseBody, SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::chrome::{
    self, Choice, Control, Emphasis, Shortcut, WindowAction,
};
use catchlight_editor_workbench::workspace::{LeftTab, SidePanel};
use catchlight_editor_workbench::{Answer, JobKind, Mode, PromptKind, Tool, Workbench};

use common::{Bench, add_group, body, gated, granted, root};

fn node(wb: &mut Workbench, command: Command) -> NodeId {
    match wb.send(command).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

/// A textured square part named `Panel`, in a new session.
fn with_part(bench: &mut Bench) -> (SessionId, NodeId) {
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let panel = node(
        wb,
        Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Part,
            name: Some("Panel".into()),
            node: None,
        },
    );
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
    bench.workbench.pump();
    (session, panel)
}

#[test]
fn with_no_model_open_the_window_says_so_and_offers_a_start() {
    let (host, storage) = gated();
    let bench = Bench::over(host, storage);
    let wb = &bench.workbench;
    let toolbar = wb.toolbar();
    assert!(toolbar.tabs.is_empty());
    let status = wb.status_bar();
    assert_eq!(status.title, "No model open");
    assert_eq!(status.save, None, "said once, on the left");
    assert!(!wb.menus().file[1][0].enabled && !toolbar.undo.unwrap().enabled);
    assert!(toolbar.versions.is_none() && toolbar.review.is_none());
    let file = wb.menus().file;
    assert!(
        file[0][2].enabled && file[0][3].enabled && file[0][4].enabled,
        "creating a character needs no model"
    );
    assert_eq!(file[0][3].action, WindowAction::RecentProjects);
    assert!(!file[0][5].enabled && !file[1][6].enabled);
    let import = wb.artwork_import();
    assert_eq!(
        (
            import.control.action,
            import.control.label,
            import.control.icon,
            import.control.enabled
        ),
        (
            WindowAction::ImportArtwork,
            "Import artwork",
            "upload",
            false
        ),
        "shown with no model, but takes nothing"
    );
    assert_eq!(
        (import.title, import.dialog, import.extensions),
        (None, "Import artwork", &["png", "tga", "webp"][..])
    );
    let status = wb.status_bar();
    assert_eq!(status.title, "No model open");
    assert_eq!(status.selection, None);
    let canvas = wb.canvas_chrome();
    assert!(canvas.hint.is_none() && canvas.modes.is_none());
    let welcome = canvas.welcome.clone().unwrap();
    assert_eq!(welcome.create.action, WindowAction::NewFromDrawing);
    assert_eq!(
        welcome.actions.map(|c| c.action),
        [
            WindowAction::OpenModel,
            WindowAction::NewModel,
            WindowAction::ImportLayers
        ]
    );
    assert!(canvas.tools.is_none() && canvas.scene_label.is_none());
    assert!(!canvas.zoom.fit.enabled && canvas.zoom.zoom_in.enabled);
    let menus = wb.menus();
    let file: Vec<(WindowAction, bool)> = menus
        .file
        .concat()
        .iter()
        .map(|c| (c.action, c.enabled))
        .collect();
    assert_eq!(
        file,
        [
            (WindowAction::NewModel, true),
            (WindowAction::OpenModel, true),
            (WindowAction::NewFromDrawing, true),
            (WindowAction::RecentProjects, true),
            (WindowAction::ImportLayers, true),
            (WindowAction::ImportArtwork, false),
            (WindowAction::Save, false),
            (WindowAction::SaveAs, false),
            (WindowAction::ExportModel, false),
            (WindowAction::ToggleCompressExports, true),
            (WindowAction::EditCopy, false),
            (WindowAction::NewVersion, false),
            (WindowAction::ExportPreview, false),
            (WindowAction::CloseTab, false),
        ]
    );
}

#[test]
fn an_open_model_shows_its_tab_save_state_selection_and_tools() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    assert_eq!(wb.save_state(Some(session)).text, "No changes");
    let top = root(wb, session);
    let body = node(wb, add_group(session, top, "Body"));

    let toolbar = wb.toolbar();
    assert_eq!(toolbar.tabs.len(), 1);
    let tab = &toolbar.tabs[0];
    assert!(tab.current && tab.dirty);
    assert_eq!(tab.close_label, format!("Close {}", tab.title));
    assert_eq!(wb.status_bar().save.unwrap().text, "Not saved yet");
    assert!(
        wb.status_bar().save.unwrap().dirty
            && toolbar.undo.unwrap().enabled
            && !toolbar.redo.unwrap().enabled
    );
    assert_eq!(toolbar.redo.unwrap().shortcut.unwrap().text(true), "⇧ ⌘ Z");
    assert_eq!(
        toolbar.redo.unwrap().shortcut.unwrap().text(false),
        "Shift Ctrl Z"
    );

    let title = toolbar.tabs[0].title.clone();
    assert_eq!(
        wb.canvas_chrome().scene_label.unwrap(),
        format!("SCENE / {title}")
    );
    wb.select(session, Some(body)).unwrap();
    assert_eq!(wb.status_bar().selection.as_deref(), Some("Body"));
    let canvas = wb.canvas_chrome();
    assert_eq!(canvas.scene_label.unwrap(), "SCENE / Body");
    assert_eq!(canvas.hint.unwrap().key, "Space");
    assert!(canvas.welcome.is_none());
    let [select, hand] = canvas.tools.unwrap();
    assert_eq!(select.pressed, Some(true));
    assert_eq!(
        hand.shortcut,
        Some(Shortcut {
            command: false,
            shift: false,
            alt: false,
            key: "H"
        })
    );
    assert_eq!(canvas.grid.pressed, Some(false), "a plain canvas at first");
    assert_eq!(canvas.zoom.readout, "100%");

    wb.set_tool(Tool::Hand);
    assert_eq!(wb.canvas_chrome().tools.unwrap()[1].pressed, Some(true));
    let edit = wb.menus().edit.concat();
    assert!(
        edit.iter()
            .all(|c| c.enabled || c.action == WindowAction::Redo)
    );

    wb.choose_left_tab(LeftTab::Artwork);
    let tabs = wb.workspace(session).unwrap().left_tabs;
    assert!(tabs[1].active && !tabs[0].active);
}

/// An opaque 4 × 4 TGA.
fn tga() -> Vec<u8> {
    let mut artwork = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 32, 0x28];
    for _ in 0..16 {
        artwork.extend_from_slice(&[40, 80, 160, 255]);
    }
    artwork
}

#[test]
fn a_save_leaves_history_and_the_modes_offered_as_the_web_does() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    wb.send(add_group(session, top, "Head")).unwrap();

    wb.save_as(session, &dir.path().join("kept.clp")).unwrap();
    assert_eq!(wb.jobs()[0].kind, JobKind::Save);
    assert!(!wb.busy(session) && wb.can_undo(session) && wb.toolbar().undo.unwrap().enabled);
    let replica = wb.replica(session).unwrap();
    assert!(replica.mode_buttons()[2].enabled);
    wb.undo(session).unwrap();
    bench.settle();
}

#[test]
fn an_artwork_import_holds_history_until_it_lands() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Hair.tga");
    std::fs::write(&file, tga()).unwrap();
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    wb.send(add_group(session, top, "Head")).unwrap();
    assert!(wb.can_undo(session) && !wb.busy(session));

    wb.import_artwork(session, vec![file]).unwrap();
    assert_eq!(wb.jobs()[0].kind, JobKind::ImportArtwork);
    assert!(wb.busy(session));
    assert!(!wb.can_undo(session) && !wb.toolbar().undo.unwrap().enabled);
    assert!(!wb.menus().edit[0][0].enabled);
    let refused = wb.undo(session).unwrap_err();
    assert_eq!(refused.message, chrome::HISTORY_WAITS);

    bench.settle();
    let wb = &bench.workbench;
    assert!(!wb.busy(session) && wb.can_undo(session));
}

#[test]
fn mesh_mode_covers_the_canvas_tools_and_keeps_the_grid_stashed() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let (session, panel) = with_part(&mut bench);
    let wb = &mut bench.workbench;
    wb.select(session, Some(panel)).unwrap();
    assert!(!wb.canvas_chrome().hint.unwrap().over_mesh);
    wb.set_mode(session, Mode::Mesh).unwrap();
    assert!(
        !wb.artwork_import().control.enabled,
        "mesh mode holds the tree"
    );
    let canvas = wb.canvas_chrome();
    assert!(canvas.tools.is_none() && canvas.scene_label.is_none());
    let hint = canvas.hint.unwrap();
    assert!(
        hint.over_mesh,
        "the web keeps the hint over mesh mode's canvas"
    );
    assert_eq!(hint.key_text, "+ drag to pan");
    assert!(!canvas.grid.enabled);
    assert_eq!(canvas.grid.pressed, Some(false));
    wb.toggle_grid();
    assert_eq!(wb.canvas_chrome().grid.pressed, Some(true), "the stash");

    let replica = wb.replica_mut(session).unwrap();
    replica.select_all_vertices();
    replica.nudge_vertices(Vec2::new(1.0, 0.0));
    let state = wb.save_state(Some(session));
    assert_eq!(state.text, "Mesh draft · not applied");
    assert!(state.dirty);

    wb.set_mode(session, Mode::Arrange).unwrap();
    let prompt = wb.prompts().next().unwrap().clone();
    assert!(matches!(prompt.kind, PromptKind::MeshDraft { .. }));
    let wording = wb.prompt_wording(&prompt);
    assert_eq!(wording.title, "Finish your mesh edit");
    assert!(wording.warning.is_none());
    let labels: Vec<&str> = wording.answers.iter().map(|a| a.label).collect();
    assert_eq!(
        labels,
        ["Keep editing", "Discard draft", "Apply & continue"]
    );
    assert!(wording.answers.iter().all(|a| a.enabled));
    assert_eq!(wording.dismiss, Answer::KeepEditing);
}

#[test]
fn closing_and_saving_prompts_have_their_wording() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let title = wb.tabs()[0].title.clone();
    wb.save(session).unwrap();
    let prompt = wb.prompts().next().unwrap().clone();
    let wording = wb.prompt_wording(&prompt);
    assert_eq!(wording.title, "Save the model");
    assert_eq!(wording.answers[0].choice, Choice::SaveDialog);
    assert_eq!(wording.file_name, Some(format!("{title}.clp")));
    assert_eq!(wording.extensions, ["clp"]);
    wb.answer(prompt.id, Answer::Cancel).unwrap();

    let top = root(wb, session);
    wb.send(add_group(session, top, "Head")).unwrap();
    wb.close(session).unwrap();
    let prompt = wb.prompts().next().unwrap().clone();
    let wording = wb.prompt_wording(&prompt);
    assert_eq!(wording.title, "Save your changes?");
    assert_eq!(
        wording.text,
        format!("“{title}” has changes that haven’t been saved.")
    );
    let answers: Vec<(Choice, Emphasis)> = wording
        .answers
        .iter()
        .map(|a| (a.choice.clone(), a.emphasis))
        .collect();
    assert_eq!(
        answers,
        [
            (Choice::Answer(Answer::Save), Emphasis::Primary),
            (Choice::Answer(Answer::KeepEditing), Emphasis::Plain),
            (Choice::Answer(Answer::Discard), Emphasis::Danger),
        ]
    );
}

#[test]
fn a_saved_version_on_show_is_what_the_chrome_describes() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let (session, panel) = with_part(&mut bench);
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    replica.set_viewport([200, 600]);
    assert!(replica.fit_view());
    replica.zoom_in();
    wb.select(session, Some(panel)).unwrap();
    assert!(wb.status_bar().selection.is_some());
    assert_ne!(wb.canvas_chrome().zoom.readout, "100%");
    let toolbar = wb.toolbar();
    assert_eq!(toolbar.versions.unwrap().label.as_deref(), Some("Live"));
    assert_eq!(toolbar.review.unwrap().label, "Connect an agent");
    let file = wb.menus().file;
    assert_eq!(file[0][5].action, WindowAction::ImportArtwork);
    assert!(file[0][5].enabled && file[1][6].enabled);
    assert!(wb.artwork_import().control.enabled);
    wb.save_version(session, "").unwrap();
    bench.settle();
    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();

    let wb = &bench.workbench;
    let shown = wb.shown(session).unwrap();
    assert_ne!(shown.session(), session);
    assert_eq!(wb.status_bar().selection, None);
    let canvas = wb.canvas_chrome();
    assert_eq!(canvas.zoom.readout, "100%");
    assert_eq!(
        canvas.scene_label.unwrap(),
        format!("SCENE / {} · v1", wb.tabs()[0].title),
        "the document's name and the version on show"
    );
    let modes = canvas.modes.unwrap();
    assert!(modes[0].enabled && !modes[1].enabled && !modes[2].enabled);
    let toolbar = wb.toolbar();
    assert_eq!(
        wb.status_bar().save.unwrap().text,
        "Viewing a saved version"
    );
    assert!(!wb.menus().file[1][0].enabled && !toolbar.undo.unwrap().enabled);
    assert_eq!(toolbar.versions.unwrap().badge.as_deref(), Some("v1"));
    assert!(toolbar.review.is_some(), "review stays with the live model");
    let menus = wb.menus();
    assert!(
        !menus.file[0][5].enabled && !wb.artwork_import().control.enabled,
        "artwork goes into the live model"
    );
    assert!(menus.file[1][6].enabled, "the preview shows the version");
    let [save, save_as, _, _, _, version, _] = &menus.file[1][..] else {
        panic!("seven save entries");
    };
    assert!(!save.enabled && save_as.enabled && !version.enabled);
    assert!(
        menus.edit[1].iter().all(|c| !c.enabled),
        "nothing to delete"
    );
}

#[test]
fn focus_mode_hides_the_side_panels_until_review_is_asked_for() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    assert!(!wb.canvas_chrome().focus.enabled, "no model to focus on");
    let session = wb.new_session().unwrap();
    let focus = wb.canvas_chrome().focus;
    assert_eq!(focus.pressed, Some(false));
    assert_eq!(focus.shortcut.unwrap().text(true), "⇧ F");

    wb.toggle_focus();
    let workspace = wb.workspace(session).unwrap();
    assert!(workspace.focus && workspace.dock_open, "the dock stays");
    assert_eq!(wb.canvas_chrome().focus.pressed, Some(true));

    wb.show_review();
    let workspace = wb.workspace(session).unwrap();
    assert!(!workspace.focus);
    assert_eq!(workspace.side, SidePanel::Review);
}

fn labels(group: &[Control]) -> Vec<&'static str> {
    group.iter().map(|c| c.label).collect()
}

#[test]
fn the_menu_bar_carries_file_edit_and_view_whole() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &bench.workbench;
    let menus = wb.menus();
    assert_eq!(labels(&menus.file[2]), ["Close tab"]);
    assert!(
        menus
            .view
            .concat()
            .iter()
            .all(|c| !c.enabled || c.action == WindowAction::ConnectAgent),
        "only connecting an agent needs no model"
    );

    let (session, panel) = with_part(&mut bench);
    let wb = &mut bench.workbench;
    let menus = wb.menus();
    let [
        save,
        save_as,
        export_model,
        compress,
        edit_copy,
        version,
        export,
    ] = &menus.file[1][..]
    else {
        panic!("seven save entries");
    };
    assert!(save.enabled && save_as.enabled && version.enabled && export.enabled);
    assert!(export_model.enabled && !edit_copy.enabled);
    assert!(compress.enabled && compress.pressed == Some(true));
    assert_eq!(
        labels(&menus.file[1]),
        [
            "Save",
            "Save as…",
            "Export model…",
            "Compress exported textures",
            "Edit a copy",
            "New version…",
            "Export preview…"
        ]
    );
    assert_eq!(save_as.shortcut.unwrap().text(true), "⇧ ⌘ S");
    assert_eq!(version.shortcut.unwrap().text(true), "⌥ ⌘ S");
    assert_eq!(version.shortcut.unwrap().text(false), "Alt Ctrl S");
    let close = menus.file[2][0];
    assert_eq!(close.action, WindowAction::CloseTab);
    assert!(close.enabled);
    assert_eq!(
        labels(&menus.view[0]),
        [
            "Arrange the model",
            "Edit mesh on artwork",
            "Record parameter keypoints"
        ]
    );
    let modes = &menus.view[0];
    assert_eq!(modes[0].pressed, Some(true));
    assert!(!modes[1].enabled, "no part with artwork is selected");
    assert_eq!(
        labels(&menus.view[2]),
        ["Fit model in view", "Zoom in", "Zoom out", "Show grid"]
    );
    assert_eq!(
        labels(&menus.view[3]),
        [
            "Focus mode",
            "Show review",
            "Comment on the model",
            "Keyboard shortcuts"
        ]
    );
    assert!(menus.view[4][0].enabled, "reset pose");

    wb.select(session, Some(panel)).unwrap();
    wb.set_mode(session, Mode::Mesh).unwrap();
    let view = wb.menus().view;
    assert_eq!(view[0][1].pressed, Some(true));
    assert!(
        view[1].iter().all(|c| !c.enabled),
        "the canvas covers the tools"
    );
    assert!(
        !view[2][3].enabled && !view[4][0].enabled,
        "grid and pose held"
    );
}

#[test]
fn a_file_dialog_that_cannot_open_is_one_notice() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    wb.file_dialog_failed(None, "no portal");
    let notice = wb.notices().last().unwrap();
    assert_eq!(
        notice.level,
        catchlight_editor_workbench::NoticeLevel::Error
    );
    assert_eq!(notice.text, "The file dialog could not open: no portal");
}

#[test]
fn the_model_dialogs_carry_their_wording_and_start() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let open = wb.model_open();
    assert_eq!(
        (open.dialog, open.extensions),
        ("Open model", &["clp", "clm"][..])
    );

    let session = wb.new_session().unwrap();
    let save = wb.model_save(session).unwrap();
    assert_eq!(save.directory, std::path::Path::new("."));
    assert_eq!(save.file_name, format!("{}.clp", wb.tabs()[0].title));
    assert_eq!(save.extensions, &["clp"]);
    let export = wb.model_export(session).unwrap();
    assert_eq!(export.file_name, format!("{}.clm", wb.tabs()[0].title));
    assert_eq!(export.extensions, &["clm"]);

    let file = dir.path().join("Lan.clp");
    wb.save_as(session, &file).unwrap();
    bench.settle();
    let save = bench.workbench.model_save(session).unwrap();
    assert_eq!(
        (save.directory.as_path(), save.file_name.as_str()),
        (dir.path(), "Lan.clp")
    );
    let export = bench.workbench.model_export(session).unwrap();
    assert_eq!(
        (export.directory.as_path(), export.file_name.as_str()),
        (dir.path(), "Lan.clm")
    );
}

#[test]
fn a_saved_document_is_named_by_its_file_over_untitled() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    wb.send(add_group(session, top, "Head")).unwrap();
    let untitled = wb.tabs()[0].title.clone();
    assert!(untitled.starts_with("untitled-"), "{untitled}");
    assert_eq!(
        wb.status_bar().title,
        untitled,
        "kept nowhere, it has no other name"
    );

    wb.save_as(session, &dir.path().join("hero.clp")).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(
        wb.tabs()[0].title,
        "hero",
        "the file's name, not untitled-N"
    );
    assert_eq!(wb.status_bar().title, "hero");
    assert_eq!(
        wb.canvas_chrome().scene_label.as_deref(),
        Some("SCENE / hero")
    );
    assert_eq!(
        catchlight_editor_workbench::document_name("Lan", Some("/models/hero.clp")),
        "Lan",
        "a name of its own stays"
    );
}
