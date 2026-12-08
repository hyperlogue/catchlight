#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The controls panel: cards, mappings and stops, live input, the
//! nonstandard question, zones and landmarks.

mod common;

use std::path::Path;

use catchlight_core::formats::clm::{self, ClmExtension, ClmPayload};
use catchlight_core::{ExtensionKey, Model};
use catchlight_editor_protocol::{Command, NodeId, SessionId};
use catchlight_editor_workbench::panels::controls::{
    AddKeyProblem, Controls, ControlsView, LandmarkPin, MarkKind, VertexProblem,
};
use catchlight_editor_workbench::panels::official::{Nonstandard, Sent};
use catchlight_editor_workbench::{Answer, NoticeLevel, PromptKind, Workbench, panels::Question};

use common::{Bench, add_param, gated, granted};

fn lan() -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    (bench, session, dir)
}

fn empty() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    (bench, session)
}

fn read(wb: &Workbench, session: SessionId) -> Controls {
    match wb.replica(session).unwrap().controls() {
        ControlsView::Read(controls) => *controls,
        ControlsView::Unread(unread) => panic!("unread: {unread:?}"),
    }
}

fn card(
    controls: &Controls,
    name: &str,
) -> catchlight_editor_workbench::panels::controls::ControlCard {
    controls
        .groups
        .iter()
        .flat_map(|g| &g.cards)
        .find(|c| c.name == name)
        .cloned()
        .unwrap_or_else(|| panic!("no card {name}"))
}

fn undo_steps(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().undo_steps()
}

#[test]
fn an_empty_model_lists_every_standard_control_unmapped() {
    let (bench, session) = empty();
    let controls = read(&bench.workbench, session);
    assert_eq!(controls.mapped, 0);
    assert_eq!(controls.count, format!("0 of {} mapped", controls.total));
    assert_eq!(
        controls.total,
        catchlight_extension_humanoid::CONTROLS.len()
    );
    let titles: Vec<_> = controls.groups.iter().map(|g| g.title).collect();
    assert_eq!(titles[..2], ["Head", "Body"]);
    assert!(controls.warnings.messages.is_empty());
    assert!(controls.empty.is_none());
    let head = &controls.groups[0].cards[0];
    assert!(head.mapping.is_none() && !head.slider_enabled);
    assert_eq!(head.live_text, "–");

    let mut wb = bench.workbench;
    wb.replica_mut(session)
        .unwrap()
        .set_controls_mapped_only(true);
    let controls = read(&wb, session);
    assert!(controls.groups.is_empty());
    assert_eq!(controls.empty.unwrap().title, "No controls mapped yet");
    let full_body = controls
        .zones
        .iter()
        .find(|z| z.key == "full_body")
        .unwrap();
    assert_eq!(
        (full_body.label.as_str(), full_body.unmarked_text),
        ("Full body", "Every part")
    );
}

#[test]
fn mapping_setting_stops_and_unmapping_are_one_step_each() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    let before = undo_steps(wb, session);

    assert_eq!(
        wb.choose_control_param(session, "head_yaw", Some(param.clone()))
            .unwrap(),
        Sent::Done
    );
    assert_eq!(undo_steps(wb, session), before + 1);
    let controls = read(wb, session);
    assert_eq!(
        (controls.mapped, controls.count.starts_with("1 of")),
        (1, true)
    );
    let head = card(&controls, "head_yaw");
    let mapping = head.mapping.unwrap();
    assert_eq!((mapping.param, mapping.label.as_str()), (param, "Angle"));
    assert_eq!(mapping.stops, [-1.0, 0.0, 1.0]);
    assert!(head.slider_enabled);

    wb.set_control_stop(session, "head_yaw", 2, 0.5).unwrap();
    assert_eq!(undo_steps(wb, session), before + 2);
    let mapping = card(&read(wb, session), "head_yaw").mapping.unwrap();
    assert_eq!(mapping.stops, [-1.0, 0.0, 0.5]);
    assert!(wb.set_control_stop(session, "head_yaw", 3, 0.5).is_err());

    wb.replica_mut(session)
        .unwrap()
        .set_controls_mapped_only(true);
    let controls = read(wb, session);
    assert_eq!(controls.groups.len(), 1);
    assert_eq!(controls.groups[0].cards.len(), 1);

    wb.choose_control_param(session, "head_yaw", None).unwrap();
    assert_eq!(undo_steps(wb, session), before + 3);
    assert_eq!(read(wb, session).mapped, 0);
    assert!(wb.set_control_stop(session, "head_yaw", 0, 0.0).is_err());
}

#[test]
fn a_live_input_poses_without_an_edit() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    wb.choose_control_param(session, "head_yaw", Some(param.clone()))
        .unwrap();
    let rev = wb.replica(session).unwrap().rev();
    let replica = wb.replica_mut(session).unwrap();
    replica.set_control("head_yaw", Some(0.25));
    let head = card(&read(wb, session), "head_yaw");
    assert_eq!((head.live, head.slider), (Some(0.25), 0.25));
    assert_eq!(head.live_text, "0.25");
    assert_eq!(wb.replica(session).unwrap().param_value(&param), Some(0.25));
    assert_eq!(wb.replica(session).unwrap().rev(), rev, "posing is no edit");

    wb.replica_mut(session)
        .unwrap()
        .set_control("head_yaw", None);
    assert_eq!(card(&read(wb, session), "head_yaw").live, None);
    assert_eq!(card(&read(wb, session), "mouth_open").range, (0.0, 1.0));
}

fn only_question(wb: &Workbench) -> (catchlight_editor_workbench::PromptId, Question) {
    let prompts: Vec<_> = wb.prompts().cloned().collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    match prompts[0].kind.clone() {
        PromptKind::Panel { question, .. } => (prompts[0].id, question),
        other => panic!("expected a panel question, got {other:?}"),
    }
}

fn nonstandard(question: Question) -> Nonstandard {
    match question {
        Question::Nonstandard(question) => question,
        other => panic!("expected the nonstandard question, got {other:?}"),
    }
}

#[test]
fn a_nonstandard_control_asks_and_each_answer_is_carried_out() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    let before = undo_steps(wb, session);

    let sent = wb
        .choose_control_param(session, "tail_wag", Some(param.clone()))
        .unwrap();
    assert_eq!(sent, Sent::Asking);
    assert!(wb.notices().is_empty(), "the question is no notice");
    let (id, question) = only_question(wb);
    let question = nonstandard(question);
    assert_eq!(question.title, "Keep a control outside the standard?");
    assert!(
        question
            .text
            .ends_with("Apps that speak the humanoid standard will not drive it.")
    );
    assert!(
        wb.answer(id, Answer::Replace).is_err(),
        "not an answer here"
    );
    wb.answer(id, Answer::Cancel).unwrap();
    assert_eq!(wb.prompts().count(), 0);
    assert_eq!(undo_steps(wb, session), before);
    assert_eq!(read(wb, session).mapped, 0);

    wb.choose_control_param(session, "tail_wag", Some(param))
        .unwrap();
    let (id, _) = only_question(wb);
    wb.answer(id, Answer::Keep).unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let controls = read(wb, session);
    let other = controls.groups.last().unwrap();
    assert_eq!(other.title, "Other");
    let tail = card(&controls, "tail_wag");
    assert!(!tail.standard && tail.mapping.is_some());

    // Kept once, the name is sent as such from then on.
    assert_eq!(
        wb.set_control_stop(session, "tail_wag", 0, -2.0).unwrap(),
        Sent::Done
    );
    assert_eq!(wb.prompts().count(), 0);
}

#[test]
fn deleting_a_mapped_param_drops_its_card_mapping() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    wb.choose_control_param(session, "head_yaw", Some(param.clone()))
        .unwrap();
    wb.send(Command::ParamDelete { session, param }).unwrap();
    let controls = read(wb, session);
    assert!(card(&controls, "head_yaw").mapping.is_none());
    assert_eq!(controls.mapped, 0);
}

#[test]
fn zones_on_a_real_model() {
    let (mut bench, session, _dir) = lan();
    let wb = &mut bench.workbench;
    let controls = read(wb, session);
    assert_eq!(controls.mapped, 30);
    let head = controls.zones.iter().find(|z| z.key == "head").unwrap();
    assert!(head.marked);
    assert_eq!(head.nodes.len(), 4);
    assert!(!head.can_use_selection && !head.can_add);
    assert_eq!(head.use_selection_hint, "Select a node to mark it");

    let topwear = NodeId::new("topwear").unwrap();
    wb.select(session, Some(topwear)).unwrap();
    let controls = read(wb, session);
    let head = controls.zones.iter().find(|z| z.key == "head").unwrap();
    assert!(head.can_use_selection && head.can_add);
    assert!(head.use_selection_hint.starts_with("Mark Head as "));
    let before = undo_steps(wb, session);

    wb.mark_zone_with_selection(session, "head", true).unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let controls = read(wb, session);
    let head = controls.zones.iter().find(|z| z.key == "head").unwrap();
    assert_eq!(head.nodes.len(), 5);
    assert!(head.nodes.last().unwrap().selected);
    assert!(!head.can_add, "it has the selection now");

    wb.mark_zone_with_selection(session, "head", false).unwrap();
    let controls = read(wb, session);
    let head = controls.zones.iter().find(|z| z.key == "head").unwrap();
    assert_eq!(head.nodes.len(), 1);

    wb.clear_zone(session, "head").unwrap();
    let controls = read(wb, session);
    let head = controls.zones.iter().find(|z| z.key == "head").unwrap();
    assert!(!head.marked && !head.can_clear);
    assert_eq!(undo_steps(wb, session), before + 3);
}

#[test]
fn a_custom_zone_row_and_a_nonstandard_key() {
    let (mut bench, session, _dir) = lan();
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    assert_eq!(
        replica.add_mark_row(MarkKind::Zone, "  "),
        Err(AddKeyProblem::Empty)
    );
    assert_eq!(
        replica.add_mark_row(MarkKind::Zone, "head"),
        Err(AddKeyProblem::Listed)
    );
    replica
        .add_mark_row(MarkKind::Zone, " mystudio.tail ")
        .unwrap();
    let rev = replica.rev();
    let controls = read(wb, session);
    let tail = controls.zones.last().unwrap();
    assert_eq!(
        (
            tail.key.as_str(),
            tail.label.as_str(),
            tail.standard,
            tail.marked
        ),
        ("mystudio.tail", "mystudio.tail", false, false)
    );
    assert!(tail.can_clear, "an added row can be dropped");
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "adding a row is no edit"
    );

    wb.select(session, Some(NodeId::new("topwear").unwrap()))
        .unwrap();
    assert_eq!(
        wb.mark_zone_with_selection(session, "mystudio.tail", false)
            .unwrap(),
        Sent::Done,
        "a key with a dot is the author's own"
    );
    assert!(read(wb, session).zones.last().unwrap().marked);

    wb.replica_mut(session)
        .unwrap()
        .add_mark_row(MarkKind::Zone, "tail")
        .unwrap();
    assert_eq!(
        wb.mark_zone_with_selection(session, "tail", false).unwrap(),
        Sent::Asking
    );
    let (id, question) = only_question(wb);
    let question = nonstandard(question);
    assert_eq!(question.title, "Keep a key outside the standard?");
    wb.answer(id, Answer::Keep).unwrap();
    let controls = read(wb, session);
    assert!(controls.zones.iter().any(|z| z.key == "tail" && z.marked));

    wb.clear_zone(session, "tail").unwrap();
    assert!(!read(wb, session).zones.iter().any(|z| z.key == "tail"));

    // A malformed key is the host's to refuse, as a notice.
    wb.replica_mut(session)
        .unwrap()
        .add_mark_row(MarkKind::Zone, "Bad Key")
        .unwrap();
    assert!(
        wb.mark_zone_with_selection(session, "Bad Key", false)
            .is_err()
    );
    assert_eq!(wb.notices().last().unwrap().level, NoticeLevel::Error);
}

#[test]
fn landmarks_set_on_the_selected_part_and_clear() {
    let (mut bench, session, _dir) = lan();
    let wb = &mut bench.workbench;
    let controls = read(wb, session);
    assert!(controls.landmark_part.is_none());
    let chest = controls
        .landmarks
        .iter()
        .find(|l| l.key == "chest")
        .unwrap();
    let LandmarkPin::Pinned { part, vertex, .. } = &chest.pin else {
        panic!("chest is pinned in the fixture");
    };
    assert_eq!((part.node.as_str(), *vertex), ("topwear", Some(141)));
    assert_eq!(chest.pin.text(), "vertex 141");
    assert!(
        wb.mark_landmark(session, "chest", 3).is_err(),
        "no part is selected"
    );

    let topwear = NodeId::new("topwear").unwrap();
    wb.select(session, Some(topwear.clone())).unwrap();
    let part = read(wb, session).landmark_part.unwrap();
    assert_eq!(part.node, topwear);
    assert!(part.vertices > 10);
    assert_eq!(part.vertex("10"), Ok(10));
    assert_eq!(
        part.vertex(&part.vertices.to_string()),
        Err(VertexProblem::OutOfRange {
            last: i64::from(part.vertices) - 1
        })
    );
    assert!(part.vertex("x").is_err());
    assert!(
        part.set_hint("Chest", "10")
            .starts_with("Pin Chest to vertex 10 of ")
    );

    let before = undo_steps(wb, session);
    wb.mark_landmark(session, "chest", 10).unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let controls = read(wb, session);
    let chest = controls
        .landmarks
        .iter()
        .find(|l| l.key == "chest")
        .unwrap();
    assert_eq!(chest.pin.text(), "vertex 10");

    wb.clear_landmark(session, "chest").unwrap();
    let controls = read(wb, session);
    let chest = controls
        .landmarks
        .iter()
        .find(|l| l.key == "chest")
        .unwrap();
    assert_eq!(chest.pin, LandmarkPin::NotMarked);
    assert!(!chest.can_clear);
    assert_eq!(undo_steps(wb, session), before + 2);
}

#[test]
fn an_unreadable_humanoid_is_kept_and_said_so() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("future.clm");
    let mut clm = clm::decode(&Model::new().to_clm_bytes().unwrap()).unwrap();
    clm.doc.extensions.insert(
        ExtensionKey::new("catchlight.humanoid").unwrap(),
        ClmExtension::Maintained {
            version: 99,
            refs: Vec::new(),
            payload: ClmPayload::Json(serde_json::json!({"future": true})),
        },
    );
    std::fs::write(&file, clm.encode().unwrap()).unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    let ControlsView::Unread(unread) = bench.workbench.replica(session).unwrap().controls() else {
        panic!("a future humanoid reads as unread");
    };
    assert!(
        unread
            .text
            .starts_with("This build cannot read the model’s humanoid control mappings")
    );
    assert!(!unread.why.is_empty());
}

#[test]
fn two_controls_on_one_param_are_warned_about_on_both_cards() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    wb.choose_control_param(session, "head_yaw", Some(param.clone()))
        .unwrap();
    wb.choose_control_param(session, "head_pitch", Some(param))
        .unwrap();
    let controls = read(wb, session);
    assert_eq!(controls.warnings.messages.len(), 1);
    assert_eq!(controls.warnings.summary, "1 warning");
    let yaw = card(&controls, "head_yaw");
    assert_eq!(yaw.warnings, controls.warnings.messages);
    assert_eq!(card(&controls, "head_pitch").warnings, yaw.warnings);
    assert!(card(&controls, "head_roll").warnings.is_empty());
}
