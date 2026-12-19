use std::io;
use std::path::Path;

use super::*;
use crate::kept::on_disk;

/// A directory of its own for a test's projects.
#[derive(Debug)]
struct Models(tempfile::TempDir, crate::FileStorage);

impl Default for Models {
    fn default() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::FileStorage::new(dir.path()).unwrap();
        Self(dir, files)
    }
}

impl Models {
    fn at(&self, key: &str) -> std::path::PathBuf {
        self.0.path().join(key)
    }
}

impl crate::Storage for Models {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.1.read(key)
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.1.write(key, bytes)
    }

    fn path(&self, key: &str) -> io::Result<std::path::PathBuf> {
        self.1.path(key)
    }
}

/// Larger than a file kept inline in a Project.
fn large_png() -> Vec<u8> {
    let mut png = PNG.to_vec();
    png.extend((0..40_000u32).map(|i| (i * 13) as u8));
    png
}

impl Fixture {
    fn on(editor: Editor, session: SessionId) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        editor
            .subscribe(Box::new(move |event| {
                sink.lock().unwrap().push(event.clone());
            }))
            .detach();
        Self {
            editor,
            session,
            events,
            next: 1,
        }
    }

    /// A new session on an editor that keeps projects in `models`.
    fn keeping(models: &Arc<Models>) -> Self {
        let editor = Editor::with_storage(models.clone());
        let session = match editor.handle(Request::new(
            1,
            Command::SessionNew {
                name: None,
                source: None,
            },
        )) {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => session,
            other => panic!("{other:?}"),
        };
        Self::on(editor, session)
    }

    /// The first session of the project at `key`, opened by a fresh editor.
    fn reopened(models: &Arc<Models>, key: &str) -> Self {
        let editor = Editor::with_storage(models.clone());
        let session = match editor.handle(Request::new(
            1,
            Command::SessionOpen {
                path: key.into(),
                unlocked: false,
            },
        )) {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => session,
            other => panic!("{other:?}"),
        };
        Self::on(editor, session)
    }

    fn save(&mut self, key: &str) -> Reply {
        let session = self.session;
        self.send(Command::Save {
            session,
            path: Some(key.into()),
        })
    }

    /// Closes the session, which saves it, and lets go of its project.
    fn close(mut self) {
        let session = self.session;
        self.ok(Command::SessionClose {
            session,
            force: false,
        });
    }

    fn thread_with_image(&mut self, bytes: &[u8]) -> ReviewThread {
        let image = self.image(bytes).image;
        match self.say(vec![image], "see this") {
            Reply::Ok {
                body: ResponseBody::ReviewThread { thread },
                ..
            } => thread,
            other => panic!("{other:?}"),
        }
    }
}

fn names(path: &Path) -> Vec<String> {
    on_disk::names(path)
        .into_iter()
        .map(|key| key.split_once('/').unwrap().1.to_owned())
        .collect()
}

#[test]
fn a_kept_review_is_there_when_another_editor_opens_the_project() {
    let models = Arc::<Models>::default();
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    assert_eq!(f.review().kept, Kept::Unsaved);
    assert!(matches!(f.save("m.clp"), Reply::Ok { .. }));
    assert_eq!(f.review().kept, Kept::Stored);

    let large = large_png();
    let first = f.thread_with_image(&large);
    let second = f.open(ReviewTarget::Model, human());
    f.take("claude");
    assert!(matches!(
        f.keyed(agent("claude"), second.thread.0, "on it", "retry"),
        Reply::Ok { .. }
    ));
    f.ok(Command::ReviewThreadSet {
        session,
        thread: second.thread,
        status: ThreadStatus::Resolved,
    });
    let before = f.review();
    f.close();

    let mut g = Fixture::reopened(&models, "m.clp");
    let after = g.review();
    assert_eq!(after.kept, Kept::Stored);
    assert_eq!(
        after.agents,
        [],
        "an agent belongs to the session it joined"
    );
    assert_eq!(after.threads.len(), 2);
    for (was, now) in before.threads.iter().zip(&after.threads) {
        assert_eq!(was.thread, now.thread);
        assert_eq!(was.status, now.status);
        assert_eq!(was.comments, now.comments);
        assert_eq!(
            now.holder, None,
            "a claim belongs to the session that took it"
        );
    }
    let image = first.comments[0].images[0].image;
    assert_eq!(
        g.bytes(image).unwrap().bytes,
        large,
        "read from the project when asked for"
    );
    assert!(
        matches!(
            g.keyed(agent("claude"), second.thread.0, "on it", "retry"),
            Reply::Ok { body: ResponseBody::ReviewThread { thread }, .. } if thread.comments.len() == 2
        ),
        "a retry key outlives the editor"
    );

    let next = g.thread_with_image(PNG);
    assert_eq!(next.thread, ThreadId(3), "thread Ids continue");
    assert_eq!(next.comments[0].comment, 4, "comment Ids continue");
    assert_eq!(
        next.comments[0].images[0].image,
        image + 1,
        "image Ids continue"
    );
}

#[test]
fn only_a_change_to_what_is_kept_is_saved() {
    let models = Arc::<Models>::default();
    let path = models.at("m.clp");
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    f.save("m.clp");
    f.ok(Command::ReviewPoll {
        session,
        agent: who("claude"),
    });
    f.review();
    f.save("m.clp");
    assert!(names(&path).is_empty(), "an empty review is not kept");

    f.open(ReviewTarget::Model, human());
    f.save("m.clp");
    assert_eq!(names(&path), ["review.json"]);
    let kept = on_disk::revision(&path);
    f.image(PNG);
    f.ok(Command::ReviewPoll {
        session,
        agent: who("claude"),
    });
    f.ok(Command::ReviewFetch {
        session,
        agent: who("claude"),
    });
    f.save("m.clp");
    assert_eq!(
        on_disk::revision(&path),
        kept,
        "presence, a held image and a re-save keep nothing new"
    );
    assert_eq!(names(&path), ["review.json"], "a held image is not kept");

    f.ok(Command::ReviewSubmit { session });
    f.save("m.clp");
    assert_ne!(on_disk::revision(&path), kept);
}

#[test]
fn deleting_a_comment_drops_its_kept_images() {
    let models = Arc::<Models>::default();
    let path = models.at("m.clp");
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    f.save("m.clp");
    let thread = f.thread_with_image(PNG);
    f.thread_with_image(&large_png());
    f.save("m.clp");
    assert_eq!(names(&path), ["1.png", "2.png", "review.json"]);

    f.ok(Command::ReviewThreadDelete {
        session,
        thread: thread.thread,
    });
    f.save("m.clp");
    assert_eq!(names(&path), ["2.png", "review.json"]);
}

#[test]
fn a_review_kept_nowhere_goes_into_the_project_it_is_first_saved_to() {
    let models = Arc::<Models>::default();
    let mut f = Fixture::keeping(&models);
    let large = large_png();
    let thread = f.thread_with_image(&large);
    let events = f.review_events();

    assert!(matches!(f.save("a.clp"), Reply::Ok { .. }));
    assert_eq!(f.review_events(), events + 1, "how long it is kept changed");
    assert_eq!(names(&models.at("a.clp")), ["1.png", "review.json"]);
    assert_eq!(on_disk::read(&models.at("a.clp"), "1.png"), large);
    f.close();

    // Reopened, the image is only in the project: saving elsewhere must
    // still carry it.
    let mut g = Fixture::reopened(&models, "a.clp");
    assert!(matches!(g.save("b.clp"), Reply::Ok { .. }));
    g.close();
    let mut h = Fixture::reopened(&models, "b.clp");
    assert_eq!(h.review().threads[0].comments, thread.comments);
    assert_eq!(
        h.bytes(thread.comments[0].images[0].image).unwrap().bytes,
        large
    );
    h.open(ReviewTarget::Model, human());
    h.close();
    assert_eq!(
        Fixture::reopened(&models, "a.clp").review().threads.len(),
        1,
        "the project saved from is untouched"
    );
}

#[test]
fn a_review_that_cannot_be_read_is_left_alone() {
    let models = Arc::<Models>::default();
    let path = models.at("m.clp");
    let mut f = Fixture::keeping(&models);
    f.open(ReviewTarget::Model, human());
    f.save("m.clp");
    f.close();
    for bad in [&b"{ not json"[..], br#"{"version": 99, "threads": []}"#] {
        on_disk::replace(&path, "review.json", bad);
        let mut f = Fixture::reopened(&models, "m.clp");
        let review = f.review();
        assert_eq!(review.kept, Kept::Unreadable);
        assert!(review.kept_problem.is_some());
        assert!(review.threads.is_empty());

        f.open(ReviewTarget::Model, human());
        f.save("m.clp");
        assert_eq!(
            f.review().threads.len(),
            1,
            "comments still work, in memory"
        );
        assert!(matches!(f.save("copy.clp"), Reply::Ok { .. }));
        assert_eq!(f.review().kept, Kept::Unreadable);
        f.close();
        assert_eq!(on_disk::read(&path, "review.json"), bad);
        assert_eq!(on_disk::read(&models.at("copy.clp"), "review.json"), bad);
        std::fs::remove_file(models.at("copy.clp")).unwrap();
    }
}

#[test]
fn a_kept_thread_finds_a_target_renamed_after_the_last_save() {
    let models = Arc::<Models>::default();
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    let node = f.group("arm");
    f.save("m.clp");
    f.open(ReviewTarget::Node { node: node.clone() }, human());
    let renamed = NodeId::new("limb").unwrap();
    f.ok(Command::RenameId {
        session,
        rename: Rename::Node {
            from: node,
            to: renamed.clone(),
        },
    });
    f.close();

    let mut g = Fixture::reopened(&models, "m.clp");
    let thread = &g.review().threads[0];
    assert_eq!(thread.target, ReviewTarget::Node { node: renamed });
    assert!(!thread.target_missing);
}

#[test]
fn a_session_saved_nowhere_keeps_its_review_for_as_long_as_it_is_open() {
    let mut f = Fixture::keeping(&Arc::default());
    let thread = f.thread_with_image(PNG);
    let review = f.review();
    assert_eq!(review.kept, Kept::Unsaved);
    assert_eq!(
        f.bytes(thread.comments[0].images[0].image).unwrap().bytes,
        PNG
    );
}

#[test]
fn a_review_clip_and_its_sound_are_kept_with_the_project() {
    use super::clips::{put, wav};
    let models = Arc::<Models>::default();
    let path = models.at("m.clp");
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    f.save("m.clp");
    let sound = wav();
    f.put_clip(put(session, None, "head turn", Some("k")), Some(&sound))
        .unwrap();
    f.put_clip(put(session, None, "blink", None), None).unwrap();
    f.save("m.clp");
    assert_eq!(
        names(&path),
        ["clips/1.json", "clips/1.wav", "clips/2.json", "review.json"]
    );
    let before = f.clip(1);
    f.close();

    let mut g = Fixture::reopened(&models, "m.clp");
    let session = g.session;
    assert_eq!(g.clip(1), before);
    assert_eq!(g.clips().len(), 2);
    assert_eq!(
        g.sound(1).unwrap().bytes,
        sound,
        "read from the project when asked for"
    );
    assert_eq!(
        g.put_clip(put(session, None, "head turn", Some("k")), Some(&sound)),
        Ok((1, 1)),
        "a retry key outlives the editor"
    );
    assert_eq!(
        g.put_clip(put(session, None, "next", None), None),
        Ok((3, 1)),
        "clip Ids continue"
    );
    g.ok(Command::ReviewClipRemove { session, clip: 1 });
    g.save("m.clp");
    assert_eq!(
        names(&path),
        ["clips/2.json", "clips/3.json", "review.json"]
    );
}

#[test]
fn an_earlier_clip_revision_and_its_sound_are_kept_with_the_project() {
    use super::clips::{put, wav};
    let models = Arc::<Models>::default();
    let path = models.at("m.clp");
    let mut f = Fixture::keeping(&models);
    let session = f.session;
    f.save("m.clp");
    let first = wav();
    f.put_clip(put(session, None, "line", None), Some(&first))
        .unwrap();
    f.save("m.clp");
    f.close();

    let mut g = Fixture::reopened(&models, "m.clp");
    let session = g.session;
    let tone: Vec<f32> = (0..4000).map(|i| ((i % 40) as f32 / 40.0) - 0.5).collect();
    let second = catchlight_player::write_wav(&tone, 8000, 1);
    assert_eq!(
        g.put_clip(put(session, Some(1), "line again", None), Some(&second)),
        Ok((1, 2))
    );
    g.save("m.clp");
    assert_eq!(
        names(&path),
        [
            "clips/1.json",
            "clips/1.r1.wav",
            "clips/1.wav",
            "review.json"
        ],
        "the sound revision 1 played is kept beside the latest"
    );
    let older = match g.ok(Command::ReviewClipGet {
        session,
        clip: 1,
        revision: Some(1),
    }) {
        ResponseBody::ReviewClip { clip } => clip,
        other => panic!("{other:?}"),
    };
    assert_eq!((older.revision, older.title.as_str()), (1, "line"));
    assert_eq!(
        g.refused(Command::ReviewClipGet {
            session,
            clip: 1,
            revision: Some(3),
        }),
        ErrorCode::BadRequest
    );
    g.close();

    let mut h = Fixture::reopened(&models, "m.clp");
    let session = h.session;
    let played = |h: &Fixture, revision| {
        h.editor
            .with_session(session, |s| Editor::review_clip(s, 1, revision))
            .unwrap()
            .1
            .unwrap()
            .to_vec()
    };
    assert_eq!(played(&h, Some(1)), first);
    assert_eq!(played(&h, None), second);
    let mut silent = put(session, Some(1), "silent", None);
    if let Command::ReviewClipPut { no_sound, .. } = &mut silent {
        *no_sound = true;
    }
    h.put_clip(silent, None).unwrap();
    h.save("m.clp");
    assert_eq!(
        names(&path),
        [
            "clips/1.json",
            "clips/1.r1.wav",
            "clips/1.r2.wav",
            "review.json"
        ]
    );
    assert_eq!(played(&h, Some(2)), second);
    h.ok(Command::ReviewClipRemove { session, clip: 1 });
    h.save("m.clp");
    assert_eq!(names(&path), ["review.json"]);
}
