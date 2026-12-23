#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! Opening, saving and closing: a `.clm` shows read-only, a `.clp`
//! Project saves itself, and closing asks only about what would be lost.

mod common;

use catchlight_core::Model;
use catchlight_editor_protocol::{Command, ErrorCode, ReadOnly, Reply};
use catchlight_editor_workbench::chrome::WindowAction;
use catchlight_editor_workbench::{Answer, NoticeLevel, PromptKind, Workbench};
use catchlight_project::{Change, Contents, Project, ProjectStore, Record};
use catchlight_project_file::ClpFile;

use common::{Bench, add_group, granted, groups_in, model_file, open_copy, root, until};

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
fn a_clm_opens_read_only_and_edit_a_copy_takes_its_tab() {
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
    let shown = wb.active().unwrap();
    assert_eq!(wb.tabs().len(), 1);
    assert_eq!(wb.tabs()[0].title, "lan");
    assert_eq!(wb.tabs()[0].read_only, Some(ReadOnly::Model));
    assert_eq!(
        wb.open_file(&file).unwrap(),
        None,
        "an open file is shown, not opened again"
    );

    let parent = root(wb, shown);
    let refused = wb.send(add_group(shown, parent, "Head")).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ReadOnly);
    let toolbar = wb.toolbar();
    assert_eq!(wb.status_bar().save.unwrap().text, "Read-only · .clm model");
    assert!(!wb.menus().file[1][0].enabled);
    assert!(!toolbar.tabs[0].dirty);
    let edit_copy = toolbar.edit_copy.unwrap();
    assert_eq!(edit_copy.action, WindowAction::EditCopy);
    let refused = wb.save(shown).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ReadOnly);
    assert!(
        refused.message.contains("Edit a copy"),
        "{}",
        refused.message
    );
    assert_eq!(last_notice(wb).1, refused.message);
    wb.close(shown).unwrap();
    assert!(wb.prompts().next().is_none(), "nothing to lose");
    assert!(wb.tabs().is_empty());

    let copy = open_copy(&mut bench, &file);
    let wb = &mut bench.workbench;
    assert_ne!(copy, shown);
    assert_eq!(wb.active(), Some(copy));
    assert_eq!(
        wb.tabs().len(),
        1,
        "the copy takes the read-only tab's place"
    );
    assert_eq!(wb.tabs()[0].title, "lan");
    assert_eq!(wb.tabs()[0].read_only, None);
    assert_eq!(wb.tabs()[0].file, None, "kept nowhere");
    assert!(wb.toolbar().edit_copy.is_none());
    assert_eq!(wb.save_state(Some(copy)).text, "No changes");

    let parent = root(wb, copy);
    wb.send(add_group(copy, parent, "Head")).unwrap();
    let toolbar = wb.toolbar();
    assert_eq!(wb.status_bar().save.unwrap().text, "Not saved yet");
    assert!(wb.status_bar().save.unwrap().dirty);
    assert!(toolbar.tabs[0].dirty);
    let save = wb.model_save(copy).unwrap();
    assert_eq!(save.directory, elsewhere.path());
    assert_eq!(save.file_name, "lan.clp");
    assert_eq!(
        Model::from_clm_bytes(&std::fs::read(&file).unwrap())
            .unwrap()
            .node_count(),
        1,
        "the model file is left as it was"
    );
}

#[test]
fn a_project_saves_each_edit_by_itself_and_closes_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent.clone(), "Head")).unwrap();

    assert!(
        wb.save_as(session, &dir.path().join("kept"))
            .unwrap()
            .is_some()
    );
    bench.settle();
    let path = dir.path().join("kept.clp");
    let wb = &mut bench.workbench;
    assert_eq!(
        last_notice(wb),
        (NoticeLevel::Info, "Saved kept.clp".into())
    );
    assert_eq!(wb.tabs()[0].file.as_deref(), path.to_str());
    assert!(!wb.tabs()[0].dirty);
    assert_eq!(wb.save_state(Some(session)).text, "All changes saved");
    assert_eq!(groups_in(&path), [["Head"]]);

    wb.send(add_group(session, parent.clone(), "Arm")).unwrap();
    let toolbar = wb.toolbar();
    if wb.tabs()[0].dirty {
        assert_eq!(wb.status_bar().save.unwrap().text, "Saving…");
        assert!(!wb.status_bar().save.unwrap().dirty);
    }
    assert!(!toolbar.tabs[0].dirty, "no mark for a save under way");
    until(
        &mut bench,
        "the edit is saved with no save asked for",
        |wb| !wb.tabs()[0].dirty,
    );
    let wb = &mut bench.workbench;
    assert!(
        !wb.replica(session).unwrap().dirty(),
        "the replica hears of the save"
    );
    assert_eq!(wb.save_state(Some(session)).text, "All changes saved");
    assert_eq!(groups_in(&path), [["Head", "Arm"]]);

    // Asking to save waits for the Project and says nothing.
    let notices = wb.notices().len();
    wb.send(add_group(session, parent, "Leg")).unwrap();
    assert!(wb.save(session).unwrap().is_some());
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.notices().len(), notices);
    assert_eq!(groups_in(&path), [["Head", "Arm", "Leg"]]);

    wb.close(session).unwrap();
    assert!(wb.prompts().next().is_none());
    assert!(wb.tabs().is_empty());

    // Opened again, it is edited where it is.
    bench.workbench.open_file(&path).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(wb.tabs()[0].read_only, None);
    assert_eq!(wb.tabs()[0].title, "kept", "named by its file");
}

#[test]
fn save_as_takes_only_a_project_and_export_only_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    wb.set_compress_exports(false);
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();

    let refused = wb
        .save_as(session, &dir.path().join("lan.clm"))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert!(refused.message.contains("Export"), "{}", refused.message);
    assert_eq!(last_notice(wb), (NoticeLevel::Error, refused.message));
    assert!(wb.jobs().is_empty());
    assert!(!dir.path().join("lan.clm").exists());

    let refused = wb
        .export_clm(session, &dir.path().join("lan.clp"))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert!(refused.message.contains("Save as"), "{}", refused.message);

    assert!(
        wb.export_clm(session, &dir.path().join("out"))
            .unwrap()
            .is_some()
    );
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(
        last_notice(wb),
        (NoticeLevel::Info, "Exported out.clm".into())
    );
    let written = Model::from_clm_bytes(&std::fs::read(dir.path().join("out.clm")).unwrap());
    assert_eq!(written.unwrap().node_count(), 2);
    assert_eq!(wb.tabs()[0].file, None, "an export is not a save");
    assert!(wb.tabs()[0].dirty);
}

#[test]
fn closing_a_session_kept_nowhere_asks_and_each_answer_is_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();

    wb.close(session).unwrap();
    let (prompt, kind) = only_prompt(wb);
    assert_eq!(
        kind,
        PromptKind::UnsavedChanges {
            session,
            title: "untitled-1".into()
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
    let (prompt, kind) = only_prompt(wb);
    assert!(matches!(kind, PromptKind::SaveLocation { .. }), "{kind:?}");
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    assert_eq!(wording.extensions, ["clp"]);
    assert_eq!(wording.file_name.as_deref(), Some("untitled-1.clp"));
    assert!(wb.answer(prompt, Answer::Save).is_err());
    let path = dir.path().join("new.clp");
    wb.answer(prompt, Answer::Location(path.clone())).unwrap();
    bench.settle();
    assert!(bench.workbench.tabs().is_empty(), "closed once saved");
    assert_eq!(groups_in(&path), [["Head"]]);

    // Discarding closes without writing.
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Discard).unwrap();
    assert!(wb.tabs().is_empty());

    // Asked from a plain save, a cancel leaves it unsaved.
    let session = wb.new_session().unwrap();
    assert_eq!(wb.save(session).unwrap(), None);
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Cancel).unwrap();
    assert!(wb.jobs().is_empty());
    assert_eq!(wb.tabs().len(), 1);
}

#[test]
fn a_failed_save_to_a_new_place_is_a_notice_and_leaves_the_session_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let parent = root(wb, session);
    wb.send(add_group(session, parent, "Head")).unwrap();
    // A folder stands where the file would go.
    let taken = dir.path().join("taken.clp");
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
    assert!(wb.tabs()[0].dirty);
    assert_eq!(wb.tabs()[0].file, None);

    let notice = wb.notices().last().unwrap().id;
    wb.dismiss(notice);
    assert!(wb.notices().iter().all(|n| n.id != notice));

    let missing = dir.path().join("no-such-folder").join("x.clp");
    let refusal = wb.save_as(session, &missing).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::Io);
    assert!(wb.jobs().is_empty());
}

#[test]
fn a_project_whose_saves_fail_says_why_and_asks_before_closing() {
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
    until(&mut bench, "the failed save is told", |wb| {
        wb.tabs()[0].save_problem.is_some()
    });
    let wb = &mut bench.workbench;
    let toolbar = wb.toolbar();
    assert!(
        wb.status_bar()
            .save
            .unwrap()
            .text
            .starts_with("Not saved: "),
        "{}",
        wb.status_bar().save.unwrap().text
    );
    assert!(wb.status_bar().save.unwrap().dirty);
    assert!(toolbar.tabs[0].dirty);

    wb.close(session).unwrap();
    let (prompt, kind) = only_prompt(wb);
    assert!(matches!(kind, PromptKind::SaveFailed { .. }), "{kind:?}");
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    let labels: Vec<_> = wording.answers.iter().map(|a| a.label).collect();
    assert_eq!(labels, ["Keep editing", "Close without saving"]);
    wb.answer(prompt, Answer::KeepEditing).unwrap();
    assert_eq!(wb.tabs().len(), 1);

    wb.close(session).unwrap();
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::Discard).unwrap();
    assert!(wb.tabs().is_empty());
}

#[test]
fn a_project_open_elsewhere_opens_read_only_until_taken_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let elsewhere = ClpFile::create(&path).unwrap();
    Project::create(&elsewhere, &Contents::of("p", Model::new())).unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);

    bench.workbench.open_file(&path).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    let reading = wb.active().unwrap();
    assert!(matches!(
        wb.tabs()[0].read_only,
        Some(ReadOnly::OpenElsewhere { .. })
    ));
    let warnings: Vec<_> = wb
        .notices()
        .iter()
        .filter(|n| n.level == NoticeLevel::Warning)
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].text.contains("read-only"),
        "{}",
        warnings[0].text
    );
    let toolbar = wb.toolbar();
    assert_eq!(
        wb.status_bar().save.unwrap().text,
        "Read-only · open elsewhere"
    );
    assert!(!wb.menus().file[1][0].enabled);
    assert!(toolbar.edit_copy.is_none());
    let (prompt, kind) = only_prompt(wb);
    assert!(matches!(kind, PromptKind::OpenElsewhere { .. }), "{kind:?}");
    let wording = wb.prompt_wording(wb.prompts().next().unwrap());
    assert!(
        wording.text.contains("one of them will fail to save"),
        "{}",
        wording.text
    );

    wb.answer(prompt, Answer::Keep).unwrap();
    let parent = root(wb, reading);
    let refused = wb.send(add_group(reading, parent, "Head")).unwrap_err();
    assert_eq!(refused.code, ErrorCode::ReadOnly);
    assert_eq!(wb.save(reading).unwrap_err().code, ErrorCode::ReadOnly);

    // Opening it again offers taking it over again.
    assert_eq!(wb.open_file(&path).unwrap(), None);
    let (prompt, _) = only_prompt(wb);
    wb.answer(prompt, Answer::TakeOver).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    assert_eq!(wb.tabs().len(), 1, "the tab that only read is gone");
    let writing = wb.active().unwrap();
    assert_ne!(writing, reading);
    assert_eq!(wb.tabs()[0].read_only, None);
    let parent = root(wb, writing);
    wb.send(add_group(writing, parent, "Head")).unwrap();
    wb.save(writing).unwrap();
    bench.settle();
    assert_eq!(groups_in(&path), [["Head"]]);
    drop(elsewhere);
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
        unlocked: false,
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
        unlocked: false,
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
