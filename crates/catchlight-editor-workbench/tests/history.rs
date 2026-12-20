//! Who changed what: the round card's "what changed" between its version
//! and the round before, with the agent's notes, and History's list of
//! edits under the version saved after them, in Inspect and in manual
//! mode alike.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use catchlight_editor_protocol::{
    Command, EditStamp, Request, ResponseBody, ReviewAuthor, ReviewTarget, SessionId,
};
use catchlight_editor_workbench::room::InspectTab;
use catchlight_editor_workbench::room::history::FIRST_CHANGES;
use catchlight_editor_workbench::room::view::Side;
use catchlight_editor_workbench::workspace::LeftTab;

use common::{Bench, add_group, body, gated, root};

fn claude() -> ReviewAuthor {
    ReviewAuthor::Agent {
        id: "claude:s1".into(),
        name: "Claude".into(),
    }
}

/// An edit from the agent, signed with `note`.
fn by_claude(bench: &Bench, command: Command, note: &str) {
    body(
        bench
            .host
            .handle(Request::new(9000, command).stamped(EditStamp {
                author: Some(claude()),
                note: Some(note.into()),
            })),
    );
}

fn save(bench: &mut Bench, session: SessionId, label: &str) -> u64 {
    let saved = body(bench.host.handle(Request::new(
        9001,
        Command::VersionSave {
            session,
            label: Some(label.into()),
            summary: None,
            author: claude(),
            key: None,
        },
    )));
    bench.settle();
    match saved {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    }
}

/// v1 holds a head. Before v2 the agent fitted the hair twice and added a
/// scarf, and the person added four bows by hand; after it, the agent tidied
/// the hat.
fn rounds() -> (Bench, SessionId, [u64; 2]) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = bench.workbench.new_session().unwrap();
    let top = root(&bench.workbench, session);
    by_claude(
        &bench,
        add_group(session, top.clone(), "Head"),
        "block in the head",
    );
    let v1 = save(&mut bench, session, "first pass");
    by_claude(
        &bench,
        add_group(session, top.clone(), "Hair"),
        "fit hair sway",
    );
    by_claude(
        &bench,
        add_group(session, top.clone(), "Fringe"),
        "fit hair sway",
    );
    by_claude(
        &bench,
        add_group(session, top.clone(), "Scarf"),
        "add a scarf",
    );
    for bow in ["Bow 1", "Bow 2", "Bow 3", "Bow 4"] {
        bench
            .workbench
            .send(add_group(session, top.clone(), bow))
            .unwrap();
    }
    let v2 = save(&mut bench, session, "calmer hair");
    by_claude(&bench, add_group(session, top, "Hat"), "tidy the hat");
    bench.settle();
    (bench, session, [v1, v2])
}

#[test]
fn the_round_card_says_what_changed_since_the_round_before() {
    let (mut bench, session, [v1, v2]) = rounds();
    let card = bench.workbench.round_card(session).unwrap();
    assert_eq!(card.version, v2);
    let changed = card.changed.unwrap();
    assert_eq!(changed.heading, format!("What changed since v{v1}"));
    assert_eq!(
        changed.notes,
        ["Claude: fit hair sway (2 edits)", "Claude: add a scarf"],
        "the agent's notes between the two versions, by author; unsigned edits and later ones \
         are not among them"
    );
    assert_eq!(changed.lines.len(), FIRST_CHANGES, "{:?}", changed.lines);
    let more = changed.more.unwrap();
    assert!(more.all);
    assert_eq!(more.label, "Show all 7", "a node for each edit");
    let count = 7;

    bench.workbench.show_all_changes(session, true);
    let changed = bench
        .workbench
        .round_card(session)
        .unwrap()
        .changed
        .unwrap();
    assert_eq!(changed.lines.len(), count);
    for added in ["Hair", "Fringe", "Scarf", "Bow 4"] {
        let line = format!("{added} added");
        assert!(changed.lines.contains(&line), "{line}: {:?}", changed.lines);
    }
    assert!(
        !changed.lines.iter().any(|l| l.ends_with("Hat")),
        "after v2"
    );
    assert_eq!(changed.more.unwrap().label, "Show fewer");
    bench.workbench.show_all_changes(session, false);
    let changed = bench
        .workbench
        .round_card(session)
        .unwrap()
        .changed
        .unwrap();
    assert_eq!(changed.lines.len(), FIRST_CHANGES);

    // A new round is read anew, on a job.
    body(bench.host.handle(Request::new(
        9002,
        Command::VersionSave {
            session,
            label: None,
            summary: None,
            author: claude(),
            key: None,
        },
    )));
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert_eq!(card.version, v2 + 1);
    let reading = card.changed.unwrap();
    assert_eq!(reading.heading, format!("What changed since v{v2}"));
    assert_eq!(reading.note.as_deref(), Some("Reading what changed…"));
    assert!(reading.lines.is_empty());
    bench.settle();
    let changed = bench
        .workbench
        .round_card(session)
        .unwrap()
        .changed
        .unwrap();
    assert_eq!(changed.notes, ["Claude: tidy the hat"]);
    assert_eq!(changed.lines.len(), 1);
    assert_eq!(changed.lines, ["Hat added"], "by its name, in plain words");
    assert!(changed.more.is_none() && changed.note.is_none());
}

#[test]
fn history_lists_each_edit_under_the_version_saved_after_it() {
    let (mut bench, session, [v1, v2]) = rounds();
    let wb = &mut bench.workbench;
    wb.set_inspect_open(true);
    let layout = wb.room_layout().unwrap();
    assert_eq!(
        layout
            .inspect_tabs
            .iter()
            .map(|tab| (tab.label, tab.active))
            .collect::<Vec<_>>(),
        [("Model", true), ("History", false)]
    );
    wb.choose_inspect_tab(InspectTab::History);
    wb.pump();
    assert_eq!(
        wb.history_view(session).unwrap().note.as_deref(),
        Some("Reading the history…")
    );
    bench.settle();
    let history = bench.workbench.history_view(session).unwrap();
    assert_eq!(
        history
            .groups
            .iter()
            .map(|g| (g.version, g.entries.len()))
            .collect::<Vec<_>>(),
        [(None, 1), (Some(v2), 7), (Some(v1), 1)],
        "newest first"
    );
    assert_eq!(history.groups[0].heading, "Live, not saved yet");
    assert_eq!(history.groups[1].heading, format!("v{v2} · calmer hair"));
    assert!(
        history.changes.is_none(),
        "the round card says what changed in plain words"
    );
    let latest = &history.groups[0].entries[0];
    assert_eq!(
        (latest.author.as_str(), latest.agent, latest.note.as_str()),
        ("Claude", true, "tidy the hat")
    );
    assert!(latest.revision_text.starts_with('r'));
    let by_hand = &history.groups[1].entries[0];
    assert_eq!(
        (by_hand.author.as_str(), by_hand.agent, by_hand.noted),
        ("You", false, false)
    );
    assert_eq!(by_hand.note, "No note");
    let fitted = &history.groups[1].entries[6];
    assert_eq!(fitted.note, "fit hair sway");
    assert!(
        fitted.revision < by_hand.revision,
        "newest first in a group"
    );

    // An edit since is read again.
    let top = root(&bench.workbench, session);
    by_claude(&bench, add_group(session, top, "Ribbon"), "add a ribbon");
    bench.settle();
    let history = bench.workbench.history_view(session).unwrap();
    assert_eq!(history.groups[0].entries[0].note, "add a ribbon");

    // Manual mode keeps the same list in its left panel, and the round's
    // changes as the agent reads them.
    let wb = &mut bench.workbench;
    wb.set_manual_mode(true).unwrap();
    let tabs = wb.workspace(session).unwrap().left_tabs;
    assert_eq!(
        tabs.iter().map(|t| t.label).collect::<Vec<_>>(),
        ["Structure", "Artwork", "History"]
    );
    wb.choose_left_tab(LeftTab::History);
    bench.settle();
    let manual = bench.workbench.history_view(session).unwrap();
    assert_eq!(manual.groups, history.groups);
    let raw = manual.changes.as_ref().unwrap();
    assert_eq!(raw.heading, format!("v{v2}: every change since v{v1}"));
    assert!(raw.lines.contains(&"added node Hair".to_owned()), "{raw:?}");
}

#[test]
fn versions_the_host_saved_on_its_own_are_no_rounds() {
    let (mut bench, session, [v1, v2]) = rounds();
    let before_rerig = save(
        &mut bench,
        session,
        catchlight_editor_server::character_job::BEFORE_RERIG,
    );
    let top = root(&bench.workbench, session);
    by_claude(&bench, add_group(session, top, "Cape"), "add a cape");
    let v4 = save(&mut bench, session, "round 3");
    bench.settle();

    let wb = &bench.workbench;
    let chips: Vec<u64> = wb
        .versions_view(session, 0)
        .unwrap()
        .rows
        .iter()
        .rev()
        .map(|r| r.version)
        .collect();
    assert_eq!(
        chips,
        [v1, v2, v4],
        "the versions menu leaves out the version saved before a re-rig"
    );
    let card = wb.round_card(session).unwrap();
    assert_eq!(card.version, v4);
    assert_eq!(
        card.changed.unwrap().heading,
        format!("What changed since v{v2}"),
        "counted from the round before, not the automatic version"
    );
    assert!(
        !wb.compare_default(session).is_some_and(
            |(a, b)| a == Side::Version(before_rerig) || b == Side::Version(before_rerig)
        )
    );

    // Once a comment points at it, it is a round of its own.
    body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: "This is how it looked before I re-rigged.".into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version: Some(before_rerig),
        place: None,
        options: Vec::new(),
    }));
    bench.workbench.pump();
    let chips: Vec<u64> = bench
        .workbench
        .versions_view(session, 0)
        .unwrap()
        .rows
        .iter()
        .rev()
        .map(|r| r.version)
        .collect();
    assert_eq!(chips, [v1, v2, before_rerig, v4]);
}
