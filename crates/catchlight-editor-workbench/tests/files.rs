#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! Opening, saving and closing, with the questions closing asks.

mod common;

use catchlight_core::Model;
use catchlight_editor_protocol::{Command, ErrorCode, Reply};
use catchlight_editor_workbench::{Answer, NoticeLevel, PromptKind, Workbench};

use common::{Bench, add_group, gated, granted, model_file, root};

fn nodes_in(path: &std::path::Path) -> usize {
    Model::from_clm_bytes(&std::fs::read(path).unwrap())
        .unwrap()
        .node_count()
}

fn only_prompt(wb: &Workbench) -> (catchlight_editor_workbench::PromptId, PromptKind) {
    let prompts: Vec<_> = wb.prompts().cloned().collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    (prompts[0].id, prompts[0].kind.clone())
}

fn last_notice(wb: &Workbench) -> (NoticeLevel, String) {
    let notice = wb.notices().last().unwrap();
    (notice.level, notice.text.clone())
}

#[test]
fn open_edit_save_save_as_and_close() {
    let root_dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let file = elsewhere.path().join("lan.clm");
    model_file(&file);
    let (host, storage) = granted(root_dir.path());
    let mut bench = Bench::over(host, storage);

    let job = bench.workbench.open_file(&file).unwrap();
    assert!(job.is_some());
    assert_eq!(bench.workbench.jobs()[0].label, "Opening lan.clm");
    bench.settle();
    let wb = &mut bench.workbench;
    let session = wb.active().unwrap();
    assert_eq!(wb.tabs().len(), 1);
    assert_eq!(wb.tabs()[0].title, "lan");
    assert_eq!(
        wb.open_file(&file).unwrap(),
        None,
        "an open file is shown, not opened again"
    );
    assert_eq!(wb.tabs().len(), 1);

    let parent = root(wb, session);
    wb.send(add_group(session, parent.clone(), "Head")).unwrap();
    assert!(wb.replica(session).unwrap().dirty());
    assert!(wb.save(session).unwrap().is_some());
    bench.settle();
    let wb = &mut bench.workbench;
    assert!(!wb.replica(session).unwrap().dirty());
    assert!(!wb.tabs()[0].dirty);
    assert_eq!(nodes_in(&file), 2);
    assert_eq!(last_notice(wb), (NoticeLevel::Info, "Saved lan.clm".into()));

    let copy = elsewhere.path().join("copy.clm");
    wb.send(add_group(session, parent, "Arm")).unwrap();
    wb.save_as(session, &copy).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(nodes_in(&copy), 3);
    assert_eq!(nodes_in(&file), 2, "the old file is left as it was");
    assert_eq!(
        wb.replica(session).unwrap().status().file.as_deref(),
        copy.to_str()
    );

    wb.close(session).unwrap();
    assert!(wb.tabs().is_empty());
    assert!(wb.replica(session).is_none());
    assert_eq!(wb.active(), None);
}

#[test]
fn closing_with_unsaved_changes_asks_and_each_answer_is_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kept.clm");
    model_file(&file);
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let session = wb.active().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();

    wb.close(session).unwrap();
    let (prompt, kind) = only_prompt(wb);
    assert_eq!(
        kind,
        PromptKind::UnsavedChanges {
            session,
            title: "kept".into()
        }
    );
    wb.close(session).unwrap();
    assert_eq!(wb.prompts().count(), 1, "asked once");
    assert!(
        wb.answer(prompt, Answer::Cancel).is_err(),
        "not an answer to this"
    );

    wb.answer(prompt, Answer::KeepEditing).unwrap();
    assert_eq!(wb.prompts().count(), 0);
    assert_eq!(wb.tabs().len(), 1, "still open");
    assert!(wb.answer(prompt, Answer::KeepEditing).is_err(), "answered");

    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Save).unwrap();
    assert_eq!(wb.jobs().len(), 1, "saving");
    bench.settle();
    let wb = &mut bench.workbench;
    assert!(wb.tabs().is_empty(), "closed once saved");
    assert_eq!(nodes_in(&file), 2);

    // Discarding closes without writing.
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Discard).unwrap();
    assert!(wb.tabs().is_empty());
}

#[test]
fn saving_a_session_with_no_file_asks_where() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();

    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Save).unwrap();
    let (prompt, kind) = only_prompt(wb);
    assert!(matches!(kind, PromptKind::SaveLocation { .. }), "{kind:?}");
    assert!(wb.answer(prompt, Answer::Save).is_err());
    let path = dir.path().join("new.clm");
    wb.answer(prompt, Answer::Location(path.clone())).unwrap();
    bench.settle();
    assert!(bench.workbench.tabs().is_empty(), "closed once saved");
    assert_eq!(nodes_in(&path), 2);

    // Asked from a plain save, a cancel leaves it unsaved.
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    assert_eq!(wb.save(session).unwrap(), None);
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Cancel).unwrap();
    assert!(wb.jobs().is_empty());
    assert_eq!(wb.tabs().len(), 1);
}

#[test]
fn a_failed_save_is_a_notice_and_leaves_the_session_open_and_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    // A folder stands where the file would go.
    let taken = dir.path().join("taken.clm");
    std::fs::create_dir(&taken).unwrap();

    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Save).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Location(taken)).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let (level, text) = last_notice(wb);
    assert_eq!(level, NoticeLevel::Error);
    assert!(text.starts_with("Could not save "), "{text}");
    assert_eq!(wb.tabs().len(), 1, "not closed");
    assert!(wb.replica(session).unwrap().dirty());
    assert_eq!(wb.replica(session).unwrap().status().file, None);

    let notice = wb.notices().last().unwrap().id;
    wb.dismiss(notice);
    assert!(wb.notices().iter().all(|n| n.id != notice));

    let missing = dir.path().join("no-such-folder").join("x.clm");
    let refusal = wb.save_as(session, &missing).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::Io);
    assert!(wb.jobs().is_empty());
}

#[test]
fn an_edit_goes_through_while_a_save_is_writing() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage.clone());
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent.clone(), "Head")).unwrap();

    storage.hold();
    let path = std::env::temp_dir().join("held").join("slow.clm");
    wb.save_as(session, &path).unwrap();
    storage.wait_for_writer();

    wb.send(add_group(session, parent, "Arm")).unwrap();
    let replica = wb.replica(session).unwrap();
    assert_eq!(replica.rev(), 2, "the edit landed while the save waits");
    assert_eq!(wb.jobs().len(), 1);

    storage.release();
    bench.settle();
    let wb = &bench.workbench;
    let saved = storage.file(path.to_str().unwrap()).unwrap();
    assert_eq!(Model::from_clm_bytes(&saved).unwrap().node_count(), 2);
    assert!(
        wb.replica(session).unwrap().dirty(),
        "the edit made during the save is not in the file"
    );
    assert_eq!(last_notice(wb).0, NoticeLevel::Info);
}

#[test]
fn a_file_outside_the_root_opens_once_its_folder_is_granted_and_no_other_does() {
    let root_dir = tempfile::tempdir().unwrap();
    let given = tempfile::tempdir().unwrap();
    let never = tempfile::tempdir().unwrap();
    let file = given.path().join("given.clm");
    model_file(&file);
    let hidden = never.path().join("hidden.clm");
    model_file(&hidden);
    let (host, storage) = granted(root_dir.path());
    let mut bench = Bench::over(host, storage);

    let refused = bench.agent(Command::SessionOpen {
        path: file.to_str().unwrap().into(),
    });
    assert!(matches!(
        refused,
        Reply::Err {
            code: ErrorCode::Io,
            ..
        }
    ));

    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    assert_eq!(bench.workbench.tabs().len(), 1);
    assert_eq!(
        bench.workbench.tabs()[0].file.as_deref(),
        file.to_str(),
        "the path is the storage key"
    );

    let refused = bench.agent(Command::SessionOpen {
        path: hidden.to_str().unwrap().into(),
    });
    match refused {
        Reply::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::Io);
            assert!(message.contains("outside"), "{message}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_file_that_will_not_open_is_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("broken.clm");
    std::fs::write(&file, b"not a model").unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    assert!(bench.workbench.tabs().is_empty());
    assert_eq!(last_notice(&bench.workbench).0, NoticeLevel::Error);
}
