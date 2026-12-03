#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The expressions panel: rows and live weights, the name step and draft
//! rows, the lip sync list and the standard visemes.

mod common;

use catchlight_editor_protocol::{Command, ExpressionGroup, SessionId};
use catchlight_editor_workbench::panels::Question;
use catchlight_editor_workbench::panels::expressions::{
    ExpressionsPanel, ExpressionsView, LipSyncEntry, SettingKind, SettingTarget,
};
use catchlight_editor_workbench::panels::official::Sent;
use catchlight_editor_workbench::{Answer, PromptId, PromptKind, Workbench};
use catchlight_extension_expressions::{LIP_SYNC_VISEMES, VISEMES};

use common::{Bench, add_param, gated};

fn empty() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    (bench, session)
}

fn read(wb: &Workbench, session: SessionId) -> ExpressionsPanel {
    match wb.replica(session).unwrap().expressions() {
        ExpressionsView::Read(panel) => *panel,
        ExpressionsView::Unread(unread) => panic!("unread: {unread:?}"),
    }
}

fn undo_steps(wb: &Workbench, session: SessionId) -> usize {
    wb.replica(session).unwrap().undo_steps()
}

fn only_question(wb: &Workbench) -> (PromptId, Question) {
    let prompts: Vec<_> = wb.prompts().cloned().collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    match prompts[0].kind.clone() {
        PromptKind::Panel { question, .. } => (prompts[0].id, question),
        other => panic!("expected a panel question, got {other:?}"),
    }
}

#[test]
fn an_empty_model_misses_every_lip_sync_viseme() {
    let (bench, session) = empty();
    let panel = read(&bench.workbench, session);
    assert!(panel.expressions.is_empty() && panel.visemes.is_empty());
    assert!(panel.expressions_hint.is_some() && panel.visemes_hint.is_some());
    let missing: Vec<_> = panel
        .lip_sync
        .iter()
        .map(|entry| match entry {
            LipSyncEntry::Missing { name, .. } => name.as_str(),
            LipSyncEntry::Present(row) => panic!("{} is not there", row.name),
        })
        .collect();
    assert_eq!(missing, LIP_SYNC_VISEMES);
    assert!(panel.naming.is_none() && panel.draft.is_none() && panel.report.is_none());
}

#[test]
fn an_expression_is_named_set_edited_and_deleted_through_draft_rows() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    let replica = wb.replica_mut(session).unwrap();
    replica.start_naming(ExpressionGroup::Expression);
    let naming = read(wb, session).naming.unwrap();
    assert_eq!(naming.title, "New expression");
    assert!(naming.standard.iter().any(|n| n == "happy"));
    assert_eq!(naming.check("  "), Ok(None), "no problem while empty");
    assert!(!wb.replica_mut(session).unwrap().name_member(" ").unwrap());

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.name_member(" happy ").unwrap());
    let panel = read(wb, session);
    assert!(panel.naming.is_none());
    let draft = panel.draft.unwrap();
    assert_eq!(draft.title, "New expression “happy”");
    assert!(draft.rows.is_empty() && !draft.can_save);
    assert_eq!(
        draft.empty_hint.as_deref(),
        Some("Add at least one setting to save this expression.")
    );
    let rev = wb.replica(session).unwrap().rev();
    assert!(wb.save_draft(session).is_err(), "no settings yet");

    let replica = wb.replica_mut(session).unwrap();
    replica.add_draft_setting().unwrap();
    replica.add_draft_setting().unwrap();
    let draft = read(wb, session).draft.unwrap();
    let [first, second] = &draft.rows[..] else {
        panic!("two rows");
    };
    assert_eq!(
        (first.target.clone(), first.value, first.range),
        (
            SettingTarget::Control("head_yaw".into()),
            1.0,
            Some((-1.0, 1.0))
        )
    );
    assert_ne!(
        first.target, second.target,
        "a fresh row takes an unused control"
    );

    let replica = wb.replica_mut(session).unwrap();
    replica
        .set_draft_kind(second.key, SettingKind::Param)
        .unwrap();
    replica.set_draft_value(second.key, 0.5).unwrap();
    replica.set_draft_control(first.key, "mouth_open").unwrap();
    replica.set_draft_value(first.key, -3.0).unwrap();
    let draft = read(wb, session).draft.unwrap();
    assert_eq!(
        (
            draft.rows[0].target.clone(),
            draft.rows[0].value,
            draft.rows[0].range
        ),
        (
            SettingTarget::Control("mouth_open".into()),
            0.0,
            Some((0.0, 1.0))
        ),
        "clamped into the one-sided range"
    );
    assert_eq!(
        draft.rows[1].target,
        SettingTarget::Param {
            param,
            removed: false,
            label: "Angle".into()
        }
    );
    assert_eq!(
        (
            draft.rows[1].value_label.as_str(),
            draft.rows[1].remove_label.as_str()
        ),
        ("Setting 2 value", "Remove setting 2")
    );
    assert_eq!(draft.rows[1].value, 0.5);
    assert_eq!(
        wb.replica(session).unwrap().rev(),
        rev,
        "a draft is no edit"
    );

    let before = undo_steps(wb, session);
    assert_eq!(wb.save_draft(session).unwrap(), Sent::Done);
    assert_eq!(undo_steps(wb, session), before + 1);
    let panel = read(wb, session);
    assert!(panel.draft.is_none());
    let happy = &panel.expressions[0];
    assert_eq!(
        (
            happy.name.as_str(),
            happy.settings,
            happy.settings_text.as_str()
        ),
        ("happy", 2, "2 settings")
    );

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.edit_member(ExpressionGroup::Expression, "happy"));
    let draft = read(wb, session).draft.unwrap();
    assert_eq!(draft.title, "Edit expression “happy”");
    assert_eq!(draft.rows.len(), 2);
    let replica = wb.replica_mut(session).unwrap();
    replica.remove_draft_setting(draft.rows[0].key).unwrap();
    wb.save_draft(session).unwrap();
    assert_eq!(undo_steps(wb, session), before + 2);
    assert_eq!(read(wb, session).expressions[0].settings, 1);

    let replica = wb.replica_mut(session).unwrap();
    replica.start_naming(ExpressionGroup::Expression);
    assert_eq!(
        replica.name_member("happy").unwrap_err().to_string(),
        "There is already an expression named “happy”. Edit it from its row."
    );
    replica.cancel_naming();

    replica.set_member_weight(ExpressionGroup::Expression, "happy", 0.4);
    let row = &read(wb, session).expressions[0];
    assert_eq!((row.live, row.weight_text.as_str()), (Some(0.4), "0.40"));
    wb.delete_expression(session, ExpressionGroup::Expression, "happy")
        .unwrap();
    assert_eq!(undo_steps(wb, session), before + 3);
    let replica = wb.replica(session).unwrap();
    assert!(
        replica.inputs().expressions.is_empty(),
        "its weight went too"
    );
    assert!(read(wb, session).expressions.is_empty());
}

#[test]
fn a_live_weight_poses_without_an_edit_and_zero_clears_it() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    wb.add_standard_visemes(session).unwrap();
    let rev = wb.replica(session).unwrap().rev();
    let replica = wb.replica_mut(session).unwrap();
    replica.set_member_weight(ExpressionGroup::Viseme, "ae", 0.75);
    let LipSyncEntry::Present(ae) = &read(wb, session).lip_sync[0] else {
        panic!("ae is standard");
    };
    assert_eq!(ae.live, Some(0.75));
    assert_eq!(wb.replica(session).unwrap().rev(), rev);
    wb.replica_mut(session)
        .unwrap()
        .set_member_weight(ExpressionGroup::Viseme, "ae", 0.0);
    assert!(wb.replica(session).unwrap().inputs().visemes.is_empty());
}

#[test]
fn the_standard_visemes_on_a_model_with_none_are_added_at_once() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let before = undo_steps(wb, session);
    wb.add_standard_visemes(session).unwrap();
    assert_eq!(wb.prompts().count(), 0);
    assert_eq!(undo_steps(wb, session), before + 1);
    let panel = read(wb, session);
    assert_eq!(
        panel.report.as_deref(),
        Some(
            format!(
                "Standard visemes: {} added, 0 replaced, 0 skipped.",
                VISEMES.len()
            )
            .as_str()
        )
    );
    assert!(
        panel
            .lip_sync
            .iter()
            .all(|e| matches!(e, LipSyncEntry::Present(_)))
    );
    assert_eq!(panel.visemes.len(), VISEMES.len() - LIP_SYNC_VISEMES.len());
}

#[test]
fn the_standard_visemes_on_a_model_with_some_ask_and_each_answer_is_carried_out() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    // A missing lip sync viseme, made from its row.
    wb.replica_mut(session).unwrap().add_lip_sync_viseme("ae");
    let draft = read(wb, session).draft.unwrap();
    assert_eq!(draft.title, "New viseme “ae”");
    wb.replica_mut(session)
        .unwrap()
        .add_draft_setting()
        .unwrap();
    wb.save_draft(session).unwrap();
    let panel = read(wb, session);
    assert!(matches!(&panel.lip_sync[0], LipSyncEntry::Present(row) if row.settings == 1));
    assert!(matches!(&panel.lip_sync[1], LipSyncEntry::Missing { .. }));
    let before = undo_steps(wb, session);

    wb.add_standard_visemes(session).unwrap();
    let (id, question) = only_question(wb);
    let Question::StandardVisemes(question) = question else {
        panic!("expected the standard visemes question");
    };
    assert!(
        question
            .text
            .starts_with("This model already has 1 viseme.")
    );
    wb.answer(id, Answer::Cancel).unwrap();
    assert_eq!(undo_steps(wb, session), before);

    wb.add_standard_visemes(session).unwrap();
    let (id, _) = only_question(wb);
    wb.answer(id, Answer::Keep).unwrap();
    assert_eq!(undo_steps(wb, session), before + 1);
    let added = VISEMES.len() - 1;
    assert_eq!(
        read(wb, session).report.unwrap(),
        format!("Standard visemes: {added} added, 0 replaced, 1 skipped.")
    );
    let LipSyncEntry::Present(ae) = &read(wb, session).lip_sync[0] else {
        panic!("ae stays");
    };
    assert_eq!(ae.settings, 1, "kept as it was");

    wb.add_standard_visemes(session).unwrap();
    let (id, _) = only_question(wb);
    wb.answer(id, Answer::Replace).unwrap();
    assert_eq!(undo_steps(wb, session), before + 2);
    assert_eq!(
        read(wb, session).report.unwrap(),
        format!(
            "Standard visemes: 0 added, {} replaced, 0 skipped.",
            VISEMES.len()
        )
    );
}

#[test]
fn a_control_outside_the_standard_asks_before_the_draft_is_saved() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let replica = wb.replica_mut(session).unwrap();
    replica.start_naming(ExpressionGroup::Expression);
    replica.name_member("wag").unwrap();
    replica.add_draft_setting().unwrap();
    let key = read(wb, session).draft.unwrap().rows[0].key;
    let replica = wb.replica_mut(session).unwrap();
    replica.set_draft_control(key, "tail_wag").unwrap();
    let draft = read(wb, session).draft.unwrap();
    assert!(
        draft.controls.iter().any(|c| c == "tail_wag"),
        "it stays choosable"
    );

    assert_eq!(wb.save_draft(session).unwrap(), Sent::Asking);
    assert!(read(wb, session).draft.is_some(), "the draft waits");
    let (id, question) = only_question(wb);
    assert!(matches!(question, Question::Nonstandard(_)));
    wb.answer(id, Answer::Keep).unwrap();
    let panel = read(wb, session);
    assert!(panel.draft.is_none());
    assert_eq!(panel.expressions[0].name, "wag");
}

#[test]
fn a_draft_row_over_a_removed_param_says_so() {
    let (mut bench, session) = empty();
    let wb = &mut bench.workbench;
    let param = add_param(wb, session);
    let replica = wb.replica_mut(session).unwrap();
    replica.start_naming(ExpressionGroup::Expression);
    replica.name_member("sad").unwrap();
    replica.add_draft_setting().unwrap();
    let key = read(wb, session).draft.unwrap().rows[0].key;
    let replica = wb.replica_mut(session).unwrap();
    replica.set_draft_kind(key, SettingKind::Param).unwrap();
    wb.send(Command::ParamDelete {
        session,
        param: param.clone(),
    })
    .unwrap();
    let draft = read(wb, session).draft.unwrap();
    assert_eq!(
        draft.rows[0].target,
        SettingTarget::Param {
            label: format!("{param} (removed)"),
            param,
            removed: true,
        }
    );
}
