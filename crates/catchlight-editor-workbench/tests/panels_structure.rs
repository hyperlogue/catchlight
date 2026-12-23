#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The structure panel: the tree, its edits, artwork import and the artwork
//! tab.

mod common;

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use catchlight_editor_protocol::{
    Command, NodeId, NodeKind, NodeKindArg, ResponseBody, SessionId, TexId,
};
use catchlight_editor_workbench::NoticeLevel;
use catchlight_editor_workbench::panels::structure::{self, Disclosure, DropAt, Landing};
use catchlight_editor_workbench::{Clock, Mode, Workbench};

use common::{Bench, add_group, gated, root};

/// A 4 × 4 opaque red PNG.
const SOLID_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00, 0x00, 0xa9, 0xf1, 0x9e,
    0x7e, 0x00, 0x00, 0x00, 0x12, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x19, 0x33, 0x90, 0x2e, 0x00, 0x00, 0x3c, 0x40, 0x1f, 0xe1, 0xe0, 0x81, 0x77, 0xb4, 0x00,
    0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// A 4 × 4 fully transparent PNG: it decodes, but nothing in it can be
/// meshed.
const CLEAR_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00, 0x00, 0xa9, 0xf1, 0x9e,
    0x7e, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0xa0, 0x1c, 0x00,
    0x00, 0x00, 0x44, 0x00, 0x01, 0xd7, 0xe3, 0x48, 0xfd, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

fn bench() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    (bench, session)
}

fn added(wb: &mut Workbench, session: SessionId, parent: &NodeId, name: &str) -> NodeId {
    match wb
        .send(add_group(session, parent.clone(), name))
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

/// Root ─ Body ─ Head ─ Eye
///             └ Arm
///      └ Tail
fn puppet(wb: &mut Workbench, session: SessionId) -> [NodeId; 6] {
    let root = root(wb, session);
    let body = added(wb, session, &root, "Body");
    let head = added(wb, session, &body, "Head");
    let eye = added(wb, session, &head, "Eye");
    let arm = added(wb, session, &body, "Arm");
    let tail = added(wb, session, &root, "Tail");
    [root, body, head, eye, arm, tail]
}

fn names(wb: &Workbench, session: SessionId) -> Vec<(String, usize)> {
    wb.replica(session)
        .unwrap()
        .structure_panel()
        .rows
        .iter()
        .map(|row| (row.name.clone(), row.depth))
        .collect()
}

fn children(wb: &Workbench, session: SessionId, node: &NodeId) -> Vec<String> {
    let replica = wb.replica(session).unwrap();
    let model = replica.model();
    model
        .node(node)
        .unwrap()
        .children()
        .iter()
        .map(|child| model.node(child).unwrap().properties.name.to_string())
        .collect()
}

#[test]
fn a_search_keeps_matches_their_ancestors_and_what_lies_under_them() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [_, body, head, ..] = puppet(wb, session);
    let all = names(wb, session);
    assert_eq!(all.len(), 6);
    assert_eq!(all[0].1, 0);
    assert_eq!(
        &all[1..],
        &[
            ("Body".to_owned(), 1),
            ("Head".to_owned(), 2),
            ("Eye".to_owned(), 3),
            ("Arm".to_owned(), 2),
            ("Tail".to_owned(), 1),
        ]
    );

    let replica = wb.replica_mut(session).unwrap();
    replica.set_tree_search("  HEAD ");
    let shown: Vec<String> = names(wb, session).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        shown[1..],
        ["Body", "Head", "Eye"],
        "Arm and Tail are hidden"
    );

    // Collapsing under a search lasts only for that search.
    let replica = wb.replica_mut(session).unwrap();
    replica.set_tree_expanded(&head, false);
    let view = replica.structure_panel();
    assert_eq!(view.rows.len(), 3);
    assert_eq!(view.rows[2].disclosure, Disclosure::Collapsed);
    replica.set_tree_search("hea");
    assert_eq!(
        replica.structure_panel().rows.len(),
        4,
        "a new search starts expanded"
    );

    replica.set_tree_search("nothing like it");
    let view = replica.structure_panel();
    assert!(view.rows.is_empty());
    assert_eq!(view.empty, Some(structure::NO_MATCHING_NODES));

    // Collapsing with no search outlives a search.
    replica.set_tree_search("");
    replica.set_tree_expanded(&body, false);
    let shown: Vec<String> = names(wb, session).into_iter().map(|(n, _)| n).collect();
    assert_eq!(shown[1..], ["Body", "Tail"]);
    let replica = wb.replica_mut(session).unwrap();
    replica.set_tree_search("eye");
    replica.set_tree_search("");
    assert_eq!(
        replica.structure_panel().rows[1].disclosure,
        Disclosure::Collapsed
    );
}

#[test]
fn the_view_is_rebuilt_only_when_something_it_shows_moved() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [_, body, ..] = puppet(wb, session);
    let replica = wb.replica(session).unwrap();
    let first = replica.structure_panel();
    assert!(Arc::ptr_eq(&first, &replica.structure_panel()));
    wb.select(session, Some(body)).unwrap();
    let selected = wb.replica(session).unwrap().structure_panel();
    assert!(!Arc::ptr_eq(&first, &selected));
    assert!(selected.rows[1].selected);
    assert!(selected.can_delete && selected.can_duplicate);
}

#[test]
fn every_drop_rule() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [root, body, head, eye, arm, tail] = puppet(wb, session);
    let replica = wb.replica(session).unwrap();

    // Never into its own subtree, nor onto itself.
    assert_eq!(replica.drop_placement(&body, &eye, 0.5), None);
    assert_eq!(replica.drop_placement(&body, &body, 0.1), None);
    assert_eq!(replica.drop_landing(&body, &head, DropAt::Into), None);
    // The root takes only "into", wherever the pointer is.
    assert_eq!(
        replica.drop_placement(&tail, &root, 0.1),
        Some(DropAt::Into)
    );
    assert_eq!(replica.drop_landing(&tail, &root, DropAt::Before), None);
    assert_eq!(replica.drop_landing(&tail, &root, DropAt::After), None);
    assert!(replica.can_drop_node(&tail, &root, DropAt::Into));
    assert!(!replica.can_drop_node(&tail, &root, DropAt::After));
    assert!(!replica.can_drop_node(&body, &eye, DropAt::Before));
    // Outer quarters beside, the middle half into.
    assert_eq!(
        replica.drop_placement(&tail, &head, 0.2),
        Some(DropAt::Before)
    );
    assert_eq!(
        replica.drop_placement(&tail, &head, 0.5),
        Some(DropAt::Into)
    );
    assert_eq!(
        replica.drop_placement(&tail, &head, 0.8),
        Some(DropAt::After)
    );
    // Into goes last.
    assert_eq!(
        replica.drop_landing(&tail, &body, DropAt::Into),
        Some(Landing {
            parent: body.clone(),
            index: 2
        })
    );
    // Beside counts the siblings without the dragged node.
    assert_eq!(
        replica.drop_landing(&head, &arm, DropAt::After),
        Some(Landing {
            parent: body.clone(),
            index: 1
        })
    );
    assert_eq!(
        replica.drop_landing(&arm, &head, DropAt::Before),
        Some(Landing {
            parent: body.clone(),
            index: 0
        })
    );

    let steps = replica.undo_steps();
    wb.drop_node(session, tail, &head, DropAt::Before).unwrap();
    assert_eq!(children(wb, session, &body), ["Tail", "Head", "Arm"]);
    assert_eq!(children(wb, session, &root), ["Body"]);
    assert_eq!(
        wb.replica(session).unwrap().undo_steps(),
        steps + 1,
        "one edit"
    );

    let rev = wb.replica(session).unwrap().rev();
    wb.drop_node(session, body.clone(), &eye, DropAt::Into)
        .unwrap();
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "a refused drop sends nothing"
    );

    wb.drop_node(session, head.clone(), &arm, DropAt::After)
        .unwrap();
    assert_eq!(children(wb, session, &body), ["Tail", "Arm", "Head"]);
    wb.drop_node(session, eye, &root, DropAt::Into).unwrap();
    assert_eq!(children(wb, session, &root), ["Body", "Eye"]);
}

#[test]
fn rename_and_visibility() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [_, body, ..] = puppet(wb, session);

    wb.replica_mut(session).unwrap().begin_rename(&body);
    assert!(wb.replica(session).unwrap().structure_panel().rows[1].renaming);
    let rev = wb.replica(session).unwrap().rev();
    wb.rename_node(session, body.clone(), "  ").unwrap();
    wb.rename_node(session, body.clone(), " Body ").unwrap();
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "blank or unchanged sends nothing"
    );
    assert!(!wb.replica(session).unwrap().structure_panel().rows[1].renaming);

    wb.rename_node(session, body.clone(), " Torso ").unwrap();
    let row = wb.replica(session).unwrap().structure_panel().rows[1].clone();
    assert_eq!(row.name, "Torso");
    assert_eq!(
        (
            row.visibility_hint,
            row.visibility_icon,
            row.visibility_pinned
        ),
        ("Hide node", "eye", false)
    );
    assert_eq!((row.icon, row.fixed), ("group", false));
    let top = wb.replica(session).unwrap().structure_panel().rows[0].clone();
    assert!(top.fixed, "the root is neither dragged nor renamed");

    wb.set_node_enabled(session, body.clone(), false).unwrap();
    let row = wb.replica(session).unwrap().structure_panel().rows[1].clone();
    assert!(!row.enabled);
    assert_eq!(
        (
            row.visibility_hint,
            row.visibility_icon,
            row.visibility_pinned
        ),
        ("Show node", "hidden", true)
    );
    wb.set_node_enabled(session, body.clone(), true).unwrap();
    wb.select(session, Some(body)).unwrap();
    let row = wb.replica(session).unwrap().structure_panel().rows[1].clone();
    assert!(row.visibility_pinned, "the selected row shows its toggle");
}

#[test]
fn add_goes_under_the_selection_or_the_root_and_selects_what_it_added() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [root, body, ..] = puppet(wb, session);

    let group = wb.add_node(session, NodeKindArg::Group).unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&group));
    assert_eq!(children(wb, session, &root).len(), 3, "under the root");

    wb.select(session, Some(body.clone())).unwrap();
    let response = wb.add_node(session, NodeKindArg::MotionResponse).unwrap();
    assert_eq!(children(wb, session, &body).len(), 3, "under the selection");
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&response));
    let kind = wb
        .replica(session)
        .unwrap()
        .structure_panel()
        .rows
        .iter()
        .find(|row| row.node == response)
        .unwrap()
        .kind;
    assert_eq!(kind, NodeKind::MotionResponse);

    // A selection the tree no longer holds adds under the root.
    wb.select(session, Some(NodeId::new("gone").unwrap()))
        .unwrap();
    wb.add_node(session, NodeKindArg::Part).unwrap();
    assert_eq!(children(wb, session, &root).len(), 4);
}

#[test]
fn duplicate_selects_the_copy_and_delete_selects_nothing() {
    let (mut bench, session) = bench();
    let wb = &mut bench.workbench;
    let [root, body, ..] = puppet(wb, session);

    wb.select(session, Some(root.clone())).unwrap();
    let view = wb.replica(session).unwrap().structure_panel();
    assert!(!view.can_delete && !view.can_duplicate, "never the root");
    let rev = wb.replica(session).unwrap().rev();
    wb.delete_selected(session).unwrap();
    assert_eq!(wb.replica(session).unwrap().rev(), rev);

    wb.select(session, Some(body.clone())).unwrap();
    wb.duplicate_selected(session).unwrap();
    let copy = wb.replica(session).unwrap().selection().cloned().unwrap();
    assert_ne!(copy, body);
    assert_eq!(children(wb, session, &root), ["Body", "Body copy", "Tail"]);

    wb.delete_selected(session).unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), None);
    assert_eq!(children(wb, session, &root), ["Body", "Tail"]);
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn artwork_imports_as_meshed_parts_under_the_root_on_a_job() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = bench();
    let [root, body, ..] = puppet(&mut bench.workbench, session);
    bench.workbench.select(session, Some(body)).unwrap();
    let mut webp = Cursor::new(Vec::new());
    image::load_from_memory(SOLID_PNG)
        .unwrap()
        .write_to(&mut webp, image::ImageFormat::WebP)
        .unwrap();
    let files = vec![
        write(dir.path(), "Hair.webp", webp.get_ref()),
        write(dir.path(), "Brow.PNG", SOLID_PNG),
    ];
    bench.workbench.import_artwork(session, files).unwrap();
    assert_eq!(bench.workbench.jobs()[0].label, "Importing 2 images");
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(
        children(wb, session, &root),
        ["Body", "Tail", "Hair", "Brow"]
    );
    let replica = wb.replica(session).unwrap();
    let brow = replica.selection().cloned().unwrap();
    let info = match &*replica
        .query(&Command::NodeInfo {
            session,
            node: brow,
        })
        .unwrap()
    {
        ResponseBody::NodeInfo { node } => (**node).clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(info.name, "Brow", "the last is selected");
    assert!(info.texture.is_some());
    assert_eq!(info.vertex_count, Some(9), "a 2 × 2 grid");

    let artwork = replica.artwork_panel();
    assert_eq!(artwork.rows.len(), 2);
    assert_eq!(artwork.rows[1].name, "Brow");
    assert_eq!(artwork.rows[1].size, "4 × 4 px");
    assert!(artwork.rows[1].pressed);
    assert!(!artwork.rows[0].pressed);
}

#[test]
fn a_failed_import_step_removes_its_part_and_keeps_the_earlier_ones() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = bench();
    let root = root(&bench.workbench, session);

    // Not artwork: refused before anything runs.
    let clm = write(dir.path(), "model.clm", b"");
    let refusal = bench
        .workbench
        .import_artwork(session, vec![clm])
        .unwrap_err();
    assert!(
        refusal
            .message
            .starts_with("Choose PNG, TGA or WebP artwork.")
    );
    assert!(bench.workbench.jobs().is_empty());
    assert_eq!(
        bench.workbench.notices().last().unwrap().level,
        NoticeLevel::Error
    );

    // Nothing to mesh: the texture lands, the mesh fails, the part goes.
    let files = vec![
        write(dir.path(), "Good.png", SOLID_PNG),
        write(dir.path(), "Empty.png", CLEAR_PNG),
        write(dir.path(), "Never.png", SOLID_PNG),
    ];
    bench.workbench.import_artwork(session, files).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(children(wb, session, &root), ["Good"]);
    let notice = wb.notices().last().unwrap();
    assert!(notice.text.contains("Empty.png"), "{}", notice.text);
    assert_eq!(wb.replica(session).unwrap().selection(), None);
    assert_eq!(
        wb.replica(session).unwrap().artwork_panel().rows.len(),
        1,
        "the failed part's texture went with it"
    );

    // Undecodable bytes fail the texture step.
    let broken = write(dir.path(), "Broken.png", b"not a png");
    bench
        .workbench
        .import_artwork(session, vec![broken])
        .unwrap();
    // A file that cannot be read fails after the part is made.
    let missing = dir.path().join("Missing.tga");
    bench
        .workbench
        .import_artwork(session, vec![missing])
        .unwrap();
    bench.settle();
    assert_eq!(children(&bench.workbench, session, &root), ["Good"]);
}

#[test]
fn the_artwork_tab_searches_owners_and_selects_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = bench();
    assert_eq!(
        bench
            .workbench
            .replica(session)
            .unwrap()
            .artwork_panel()
            .empty,
        Some(structure::NO_TEXTURES)
    );
    let files = vec![
        write(dir.path(), "Hair.png", SOLID_PNG),
        write(dir.path(), "Brow.png", SOLID_PNG),
    ];
    bench.workbench.import_artwork(session, files).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    wb.select(session, None).unwrap();
    let replica = wb.replica_mut(session).unwrap();
    replica.set_artwork_search("HAIR");
    let view = replica.artwork_panel();
    assert_eq!(view.rows.len(), 1);
    let hair: TexId = view.rows[0].texture.clone();
    assert_eq!(view.rows[0].tooltip, "Hair");
    replica.set_artwork_search("no such art");
    assert_eq!(
        replica.artwork_panel().empty,
        Some(structure::NO_MATCHING_ARTWORK)
    );
    replica.set_artwork_search("");

    wb.select_artwork_owner(session, &hair).unwrap();
    let replica = wb.replica(session).unwrap();
    let owner = replica.selection().cloned().unwrap();
    let row = replica.artwork_panel().rows[0].clone();
    assert_eq!(row.owners[0].0, owner);
    assert!(row.pressed);
}

#[test]
fn a_thumbnail_decodes_once_on_a_job_and_redraws_when_it_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = bench();
    let file = write(dir.path(), "Hair.png", SOLID_PNG);
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    let replica = bench.workbench.replica(session).unwrap();
    let hair = replica.artwork_panel().rows[0].texture.clone();

    // Asked twice before a pump: nothing yet, and one decode wanted.
    assert!(replica.texture_thumbnail(&hair).is_none());
    assert!(replica.texture_thumbnail(&hair).is_none());
    assert!(
        bench.workbench.jobs().is_empty(),
        "nothing starts outside a pump"
    );
    assert!(
        bench.workbench.next_wake().unwrap() <= bench.clock.now(),
        "a pump is due"
    );

    let wakes = bench.wakes.count();
    bench.workbench.pump();
    assert_eq!(bench.workbench.jobs().len(), 1);
    assert_eq!(bench.workbench.jobs()[0].label, "Previewing artwork");
    let replica = bench.workbench.replica(session).unwrap();
    assert!(replica.texture_thumbnail(&hair).is_none(), "still decoding");
    // The decode may land in the next pump or in the settle.
    let changes = bench.workbench.changes();
    bench.workbench.pump();
    assert!(bench.workbench.jobs().len() <= 1, "no second decode");

    bench.settle();
    assert!(bench.wakes.count() > wakes, "the job's end woke the app");
    assert!(bench.workbench.changes() > changes, "and asks for a redraw");
    let replica = bench.workbench.replica(session).unwrap();
    let thumbnail = replica.texture_thumbnail(&hair).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (4, 4));
    assert_eq!(&thumbnail.rgba[..4], &[255, 0, 0, 255]);
    assert!(
        Arc::ptr_eq(&thumbnail, &replica.texture_thumbnail(&hair).unwrap()),
        "kept"
    );
    bench.workbench.pump();
    assert!(bench.workbench.jobs().is_empty());
}

#[test]
fn mesh_mode_holds_the_tree_and_only_arrange_deletes_or_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = bench();
    let file = write(dir.path(), "Arm.png", SOLID_PNG);
    bench.workbench.import_artwork(session, vec![file]).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let view = wb.replica(session).unwrap().structure_panel();
    assert!(!view.inert && view.can_delete && view.can_duplicate);

    wb.set_mode(session, Mode::Record).unwrap();
    let view = wb.replica(session).unwrap().structure_panel();
    assert!(!view.inert && !view.can_delete && !view.can_duplicate);
    assert!(wb.delete_selected(session).is_err());

    wb.set_mode(session, Mode::Mesh).unwrap();
    let replica = wb.replica(session).unwrap();
    assert!(replica.structure_panel().inert && replica.artwork_panel().inert);
    assert!(replica.structure_panel().rows.iter().all(|row| row.fixed));
    let root = replica.structure_panel().rows[0].node.clone();
    let arm = replica.structure_panel().rows[1].node.clone();
    assert!(!replica.can_drop_node(&arm, &root, DropAt::Into));
    let rev = replica.rev();
    assert!(wb.add_node(session, NodeKindArg::Group).is_err());
    assert!(wb.duplicate_selected(session).is_err());
    assert_eq!(wb.replica(session).unwrap().rev(), rev);
}
