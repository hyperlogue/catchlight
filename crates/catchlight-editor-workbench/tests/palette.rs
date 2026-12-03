//! The command palette as the workbench gives it: the web's commands in
//! their order and states, then the nodes, matched in Rust as the person
//! types, and run through the window's actions.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use catchlight_editor_protocol::{NodeId, ResponseBody, SessionId};
use catchlight_editor_workbench::chrome::{PROMPT_WAITS, Ran, WindowAction, shortcut};
use catchlight_editor_workbench::palette::PaletteRun;
use catchlight_editor_workbench::{Key, KeyEvent, PromptKind, Workbench};

use common::{Bench, add_group, gated, root};

fn group(wb: &mut Workbench, session: SessionId, parent: NodeId, name: &str) -> NodeId {
    match wb.send(add_group(session, parent, name)).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

fn labels(wb: &Workbench, query: &str) -> Vec<String> {
    wb.palette(query)
        .unwrap()
        .results
        .into_iter()
        .map(|entry| entry.label)
        .collect()
}

#[test]
fn the_palette_lists_enabled_commands_then_nodes_and_filters_as_typed() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    assert!(wb.palette("").is_none(), "closed");
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let head = group(wb, session, top, "Head");
    group(wb, session, head, "Brow");

    let all = wb.palette_commands();
    let names: Vec<&str> = all.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(names[..3], ["Open model…", "New model", "Save model"]);
    assert_eq!(names.last(), Some(&"Toggle focus mode"));
    let redo = all.iter().find(|c| c.label == "Redo").unwrap();
    assert!(!redo.enabled, "nothing to redo");
    let open = all.iter().find(|c| c.label == "Open model…").unwrap();
    assert_eq!(open.shortcut, shortcut(WindowAction::OpenModel));

    assert_eq!(
        wb.window_action(WindowAction::CommandPalette),
        Ok(Ran::Done)
    );
    assert!(wb.palette_open());
    let everything = labels(wb, "");
    assert!(
        !everything.contains(&"Redo".to_owned()),
        "disabled is left out"
    );
    assert!(everything.contains(&"Undo".to_owned()));
    let tail = &everything[everything.len() - 3..];
    assert_eq!(tail[1..], ["Head", "Brow"], "nodes last, in tree order");
    assert_eq!(labels(wb, "FIT"), ["Fit model in view"]);
    let groups = labels(wb, "group");
    assert!(groups.ends_with(&["Head".to_owned(), "Brow".to_owned()]));
    assert_eq!(groups.len(), 3, "the root, then its groups");
    let none = wb.palette("zzz").unwrap();
    assert!(none.results.is_empty());
    assert_eq!(none.empty.unwrap().0, "No matches");

    let refused = wb
        .key_down(session, KeyEvent::plain(Key::Char('g')))
        .unwrap_err();
    assert_eq!(refused.message, PROMPT_WAITS, "the palette is modal");
    let brow = wb
        .palette("brow")
        .unwrap()
        .results
        .into_iter()
        .next()
        .unwrap();
    assert!(matches!(brow.run, PaletteRun::Select(_)));
    let again = wb.palette("").unwrap().results;
    assert_eq!(
        again.iter().filter(|entry| entry.id == brow.id).count(),
        1,
        "the row keeps its id across queries"
    );
    wb.run_palette(&brow.run).unwrap();
    assert!(!wb.palette_open());
    assert!(wb.replica(session).unwrap().selection().is_some());
    assert_eq!(
        wb.palette_commands()
            .iter()
            .find(|c| c.run == PaletteRun::Action(WindowAction::Comment))
            .unwrap()
            .label,
        "Comment on selection"
    );
}

#[test]
fn running_a_command_closes_the_palette_and_goes_through_the_windows_action() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    wb.window_action(WindowAction::CommandPalette).unwrap();
    let help = wb.palette("shortcut").unwrap().results.into_iter().next();
    assert!(help.is_none(), "the web's palette has no shortcuts entry");
    let focus = wb
        .palette("focus")
        .unwrap()
        .results
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(wb.run_palette(&focus.run), Ok(Ran::Done));
    assert!(wb.replica(session).unwrap().workspace().focus);
    assert!(!wb.palette_open());

    wb.window_action(WindowAction::CommandPalette).unwrap();
    let open = wb.palette("open model").unwrap().results.remove(0);
    assert_eq!(wb.run_palette(&open.run), Ok(Ran::Window));
    wb.window_action(WindowAction::ShowShortcuts).unwrap();
    let prompt = wb.prompts().next().unwrap().clone();
    assert!(matches!(prompt.kind, PromptKind::Panel { .. }));
    let rows = wb.prompt_wording(&prompt).help;
    let mut groups: Vec<&str> = rows.iter().map(|row| row.group).collect();
    groups.dedup();
    assert_eq!(groups, ["Tools", "Modes", "Review", "Files", "Editing"]);
    let find = rows
        .iter()
        .find(|row| row.label == "Find a command or node")
        .unwrap();
    assert_eq!(find.keys[0].text(true), "⌘ K");
    let pan = rows
        .iter()
        .find(|row| row.label == "Pan temporarily")
        .unwrap();
    assert_eq!((pan.keys[0].key, pan.then), ("Space", Some("+ drag")));
}
