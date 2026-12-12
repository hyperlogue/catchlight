#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! Quitting, with the questions it asks about unsaved changes.

mod common;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::chrome::Choice;
use catchlight_editor_workbench::{Answer, NoticeLevel, PromptId, PromptKind, Workbench};
use catchlight_project::{Change, ProjectStore, Record};
use catchlight_project_sqlite::ClpFile;

use common::{Bench, add_group, granted, groups_in, root};

fn edited(wb: &mut Workbench) -> SessionId {
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    session
}

fn asked(wb: &Workbench) -> Vec<(PromptId, PromptKind)> {
    wb.prompts().map(|p| (p.id, p.kind.clone())).collect()
}

fn unsaved(session: SessionId, title: &str) -> PromptKind {
    PromptKind::UnsavedChanges {
        session,
        title: title.into(),
    }
}

#[test]
fn with_nothing_unsaved_the_quit_goes_ahead_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    assert!(!wb.may_quit(), "nobody asked");
    wb.quit();
    assert!(wb.may_quit(), "no tabs");

    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    wb.new_session().unwrap();
    wb.quit();
    assert_eq!(wb.prompts().count(), 0);
    assert!(wb.may_quit());
}

#[test]
fn each_tab_with_unsaved_changes_is_asked_about_and_discarding_closes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = edited(wb);
    let clean = wb.new_session().unwrap();
    let second = edited(wb);
    let titles: Vec<String> = [first, second]
        .iter()
        .map(|&s| wb.replica(s).unwrap().title().to_owned())
        .collect();

    wb.quit();
    let questions = asked(wb);
    assert_eq!(
        questions.iter().map(|(_, k)| k.clone()).collect::<Vec<_>>(),
        vec![unsaved(first, &titles[0]), unsaved(second, &titles[1])],
        "{clean:?} has nothing to ask about"
    );
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    let labels: Vec<_> = wording.answers.iter().map(|a| a.label).collect();
    assert_eq!(
        labels,
        ["Save and quit", "Keep editing", "Quit without saving"]
    );
    assert!(!wb.may_quit());

    wb.answer(questions[0].0, Answer::Discard).unwrap();
    assert!(!wb.may_quit(), "one question is left");
    wb.answer(questions[1].0, Answer::Discard).unwrap();
    assert!(wb.may_quit());
    assert_eq!(wb.tabs().len(), 3, "the quit takes them all at once");
    assert!(wb.replica(first).unwrap().dirty());
}

#[test]
fn keeping_editing_calls_the_quit_off_and_withdraws_its_other_questions() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = edited(wb);
    let second = edited(wb);

    wb.quit();
    let questions = asked(wb);
    assert_eq!(questions.len(), 2);
    wb.answer(questions[0].0, Answer::Discard).unwrap();
    wb.answer(questions[1].0, Answer::KeepEditing).unwrap();
    assert_eq!(wb.prompts().count(), 0);
    assert!(!wb.may_quit());
    assert_eq!(wb.tabs().len(), 2, "a discard on the way closed nothing");
    assert!(wb.replica(first).unwrap().dirty());
    assert!(wb.replica(second).unwrap().dirty());

    wb.quit();
    let questions = asked(wb);
    assert_eq!(questions.len(), 2, "asked again");
    wb.answer(questions[0].0, Answer::KeepEditing).unwrap();
    assert_eq!(wb.prompts().count(), 0, "the other is withdrawn");
    assert!(!wb.may_quit());

    // Out of a quit, the question reads as a close's again.
    wb.close(first).unwrap();
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    assert_eq!(wording.answers[0].label, "Save and close");
}

#[test]
fn a_tab_already_asked_about_by_a_close_is_part_of_the_quit() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = edited(wb);
    let second = edited(wb);

    wb.close(first).unwrap();
    wb.quit();
    let questions = asked(wb);
    assert_eq!(
        questions.len(),
        2,
        "the close's question is not asked twice"
    );
    wb.answer(questions[1].0, Answer::Discard).unwrap();
    assert!(!wb.may_quit(), "the close's question still stands");
    wb.answer(questions[0].0, Answer::KeepEditing).unwrap();
    assert!(!wb.may_quit(), "keeping editing calls the quit off");
    assert_eq!(wb.tabs().len(), 2);
    assert!(wb.replica(second).unwrap().dirty());
}

#[test]
fn saving_lets_the_quit_go_once_the_saves_have_finished() {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("kept.clp");
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    wb.save_as(session, &kept).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    let untitled = edited(wb);

    wb.quit();
    let questions = asked(wb);
    assert_eq!(
        questions.iter().map(|(_, k)| k.clone()).collect::<Vec<_>>(),
        vec![unsaved(untitled, wb.replica(untitled).unwrap().title())],
        "a Project is not asked about"
    );
    wb.answer(questions[0].0, Answer::Save).unwrap();
    let (location, kind) = asked(wb).remove(0);
    assert!(matches!(kind, PromptKind::SaveLocation { .. }), "{kind:?}");
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    assert!(matches!(wording.answers[0].choice, Choice::SaveDialog));
    let elsewhere = dir.path().join("new.clp");
    wb.answer(location, Answer::Location(elsewhere.clone()))
        .unwrap();
    assert!(!wb.may_quit(), "the save is running");

    bench.settle();
    let wb = &bench.workbench;
    assert!(wb.may_quit());
    assert_eq!(groups_in(&kept), [["Head"]]);
    assert_eq!(groups_in(&elsewhere), [["Head"]]);
}

#[test]
fn a_project_that_will_not_save_asks_before_the_quit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    wb.save_as(session, &path).unwrap();
    bench.settle();
    // Another writer got past the lock and moved the file on.
    let other = ClpFile::open_unlocked(&path).unwrap();
    let at = other.read(&[]).unwrap().revision;
    other
        .commit(
            at,
            &[Change::Put(Record {
                collection: "other".into(),
                key: "k".into(),
                value: b"v".to_vec(),
            })],
        )
        .unwrap();
    let wb = &mut bench.workbench;
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();

    wb.quit();
    bench.settle();
    let wb = &mut bench.workbench;
    let questions = asked(wb);
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert!(
        matches!(questions[0].1, PromptKind::SaveFailed { .. }),
        "{questions:?}"
    );
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    let labels: Vec<_> = wording.answers.iter().map(|a| a.label).collect();
    assert_eq!(labels, ["Keep editing", "Quit without saving"]);
    assert!(!wb.may_quit());
    wb.answer(questions[0].0, Answer::Discard).unwrap();
    assert!(wb.may_quit());
    assert_eq!(wb.tabs().len(), 1, "the quit closes nothing itself");
}

#[test]
fn a_failed_save_calls_the_quit_off() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let first = edited(wb);
    edited(wb);
    // A folder stands where the file would go.
    let taken = dir.path().join("taken.clp");
    std::fs::create_dir(&taken).unwrap();

    wb.quit();
    let questions = asked(wb);
    wb.answer(questions[0].0, Answer::Save).unwrap();
    let (location, _) = asked(wb)
        .into_iter()
        .find(|(_, k)| matches!(k, PromptKind::SaveLocation { .. }))
        .unwrap();
    wb.answer(location, Answer::Location(taken)).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(wb.notices().last().unwrap().level, NoticeLevel::Error);
    assert!(!wb.may_quit());
    assert_eq!(wb.prompts().count(), 0, "the other question is withdrawn");
    assert!(wb.replica(first).unwrap().dirty());
}

#[test]
fn cancelling_where_to_save_calls_the_quit_off() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    edited(wb);
    edited(wb);

    wb.quit();
    let questions = asked(wb);
    wb.answer(questions[0].0, Answer::Save).unwrap();
    let (location, _) = asked(wb)
        .into_iter()
        .find(|(_, k)| matches!(k, PromptKind::SaveLocation { .. }))
        .unwrap();
    wb.answer(location, Answer::Cancel).unwrap();
    assert!(!wb.may_quit());
    assert_eq!(wb.prompts().count(), 0);
}
