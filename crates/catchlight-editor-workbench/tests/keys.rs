//! The keyboard as the workbench owns it: the web editor's plain keys, the
//! shortcut table every control draws from, and prompts holding the
//! viewport and the window's actions as the web's modal dialogs do.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::collections::HashSet;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{ResponseBody, SessionId};
use catchlight_editor_workbench::chrome::{
    PROMPT_WAITS, Ran, SHORTCUTS, Shortcut, WindowAction, shortcut,
};
use catchlight_editor_workbench::panels::Question;
use catchlight_editor_workbench::workspace::SidePanel;
use catchlight_editor_workbench::{
    Answer, GestureKind, Key, KeyEvent, Modifiers, PointerEvent, PromptKind, Workbench,
};

use common::{Bench, add_group, gated, root};

fn key(wb: &mut Workbench, session: SessionId, key: Key, modifiers: Modifiers) -> bool {
    wb.key_down(session, KeyEvent::new(key, modifiers)).unwrap()
}

/// A session with a group `Head` under the root, selected.
fn with_head(bench: &mut Bench) -> SessionId {
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let head = match wb.send(add_group(session, top, "Head")).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    };
    wb.select(session, Some(head)).unwrap();
    session
}

#[test]
fn the_web_editors_plain_keys_all_land_in_the_workbench() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = with_head(&mut bench);
    let wb = &mut bench.workbench;

    assert!(key(wb, session, Key::Char('F'), Modifiers::SHIFT));
    assert!(wb.workspace(session).unwrap().focus, "Shift F");

    assert!(key(wb, session, Key::Char('c'), Modifiers::NONE));
    let workspace = wb.workspace(session).unwrap();
    assert!(!workspace.focus && workspace.side == SidePanel::Review);
    assert!(wb.review_panel(session).unwrap().composer.is_some());

    assert!(key(wb, session, Key::Delete, Modifiers::NONE));
    assert_eq!(wb.replica(session).unwrap().selection(), None);
    assert!(wb.replica(session).unwrap().can_undo());

    assert!(key(wb, session, Key::Char('?'), Modifiers::SHIFT));
    let prompt = wb.prompts().next().unwrap().clone();
    assert!(matches!(
        prompt.kind,
        PromptKind::Panel {
            question: Question::Shortcuts,
            ..
        }
    ));
    let wording = wb.prompt_wording(&prompt);
    assert_eq!(wording.title, "Keyboard shortcuts");
    let save = wording
        .help
        .iter()
        .find(|row| row.label == "Save version")
        .unwrap();
    assert_eq!(save.keys[0].text(true), "⌥ ⌘ S");
    for (action, shortcut) in SHORTCUTS {
        assert!(
            wording.help.iter().any(|row| row.keys.contains(&shortcut)),
            "{action:?} is listed"
        );
    }
    let rename = wording
        .help
        .iter()
        .find(|row| row.label == "Rename a tree node")
        .unwrap();
    assert_eq!(
        (rename.keys[0].text(true), rename.then),
        ("F2".to_owned(), Some("/ double-click"))
    );
    wb.answer(prompt.id, Answer::Cancel).unwrap();
    assert!(wb.prompts().next().is_none());
}

#[test]
fn a_waiting_prompt_holds_the_viewport_and_the_windows_actions() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = with_head(&mut bench);
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    replica.set_viewport([400, 400]);
    wb.key_down(session, KeyEvent::plain(Key::Space)).unwrap();
    wb.pointer_down(session, PointerEvent::primary(Vec2::new(200.0, 200.0)))
        .unwrap();
    assert_eq!(wb.replica(session).unwrap().gesture(), GestureKind::Panning);

    wb.window_action(WindowAction::ShowShortcuts).unwrap();
    let held = |refused: catchlight_editor_workbench::Refusal| {
        assert_eq!(refused.message, PROMPT_WAITS);
    };
    held(
        wb.pointer_move(session, PointerEvent::primary(Vec2::new(250.0, 200.0)))
            .unwrap_err(),
    );
    assert_eq!(
        wb.replica(session).unwrap().gesture(),
        GestureKind::Idle,
        "the pan ended"
    );
    held(
        wb.key_down(session, KeyEvent::plain(Key::Delete))
            .unwrap_err(),
    );
    held(
        wb.wheel(
            session,
            catchlight_editor_workbench::WheelEvent {
                position: Vec2::new(200.0, 200.0),
                delta_y: 1.0,
                unit: catchlight_editor_workbench::WheelUnit::Pixels,
            },
        )
        .unwrap_err(),
    );
    held(wb.window_action(WindowAction::Undo).unwrap_err());
    held(wb.window_action(WindowAction::NewModel).unwrap_err());
    assert!(wb.replica(session).unwrap().selection().is_some());
    assert_eq!(wb.tabs().len(), 1);

    let prompt = wb.prompts().next().unwrap().id;
    wb.answer(prompt, Answer::Cancel).unwrap();
    assert!(matches!(
        wb.window_action(WindowAction::Delete),
        Ok(Ran::Done)
    ));
    assert_eq!(wb.replica(session).unwrap().selection(), None);
    assert!(matches!(
        wb.window_action(WindowAction::OpenModel),
        Ok(Ran::Window)
    ));
}

#[test]
fn every_shortcut_is_written_once_and_every_control_draws_from_it() {
    let actions: HashSet<WindowAction> = SHORTCUTS.iter().map(|(action, _)| *action).collect();
    assert_eq!(actions.len(), SHORTCUTS.len(), "one shortcut per action");
    let keys: HashSet<Shortcut> = SHORTCUTS.iter().map(|(_, keys)| *keys).collect();
    assert_eq!(keys.len(), SHORTCUTS.len(), "no two actions share keys");
    assert_eq!(
        shortcut(WindowAction::SaveVersion).unwrap().text(false),
        "Alt Ctrl S"
    );

    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    with_head(&mut bench);
    let wb = &bench.workbench;
    let menus = wb.menus();
    let toolbar = wb.toolbar();
    let canvas = wb.canvas_chrome();
    let controls = [menus.file, menus.edit, menus.view]
        .concat()
        .concat()
        .into_iter()
        .chain([
            toolbar.undo,
            toolbar.redo,
            toolbar.save,
            canvas.grid,
            canvas.focus,
        ])
        .chain(canvas.tools.unwrap())
        .chain([canvas.zoom.zoom_in, canvas.zoom.zoom_out, canvas.zoom.fit]);
    for control in controls {
        assert_eq!(control.shortcut, shortcut(control.action), "{control:?}");
    }
}
