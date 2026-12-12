#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! A version is kept in the session's project, which its host writes with
//! the session unlocked: edits go on while the store is slow, and a save
//! the store refuses is made again with the next.

use std::collections::HashMap;

use catchlight_editor_protocol::{
    Command, Kept, NodeId, NodeKindArg, Reply, Request, ResponseBody, ReviewAuthor, SessionId,
    VersionInfo,
};
use catchlight_editor_server::{Attachments, Editor, ProjectPlan};
use catchlight_project::{MemoryStore, ProjectStore, Query, Revision};

const KEY: &str = "lib/m.clp";

struct Fixture {
    editor: Editor,
    session: SessionId,
}

const fn req(command: Command) -> Request {
    Request { id: 1, command }
}

fn ok(reply: Reply) -> ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

/// What a host that owns the store does with a plan.
fn write(store: &dyn ProjectStore, plan: &ProjectPlan) -> u64 {
    for (hash, bytes) in &plan.blobs {
        store.put_blob(*hash, bytes).unwrap();
    }
    store
        .commit(Revision(plan.expected), &plan.changes)
        .unwrap()
        .0
}

impl Fixture {
    /// A session kept in a project its host writes into `store`.
    fn kept(store: &dyn ProjectStore) -> Self {
        let editor = Editor::new().with_pumped_projects();
        let session = match ok(editor.handle(req(Command::SessionNew {
            name: None,
            source: None,
        }))) {
            ResponseBody::Session { session, .. } => session,
            other => panic!("{other:?}"),
        };
        let f = Self { editor, session };
        f.edit();
        ok(f.editor.handle(req(Command::Save {
            session,
            path: Some(KEY.into()),
        })));
        f.pump(store);
        f
    }

    /// The first session of the project in `store`, opened by another host.
    fn reopened(store: &dyn ProjectStore) -> Self {
        let editor = Editor::new().with_pumped_projects();
        let snapshot = store.read(&Editor::project_queries()).unwrap();
        let blobs: HashMap<_, _> = Editor::project_blobs(&snapshot)
            .unwrap()
            .into_iter()
            .map(|hash| (hash, store.get_blob(hash, None).unwrap()))
            .collect();
        let session = editor
            .open_project_pumped(KEY, snapshot, &blobs, None)
            .unwrap();
        Self { editor, session }
    }

    fn pump(&self, store: &dyn ProjectStore) {
        while let Some(plan) = self.editor.project_plan(KEY).unwrap() {
            let revision = write(store, &plan);
            self.editor.project_saved(KEY, revision);
        }
    }

    fn edit(&self) -> u64 {
        match self.editor.handle(req(Command::NodeAdd {
            session: self.session,
            parent: NodeId::new("root").unwrap(),
            kind: NodeKindArg::Group,
            name: None,
            node: None,
        })) {
            Reply::Ok { rev: Some(rev), .. } => rev,
            other => panic!("{other:?}"),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        self.editor.save_bytes(self.session).unwrap()
    }

    fn save_version(&self) -> VersionInfo {
        match ok(self.editor.handle(req(Command::VersionSave {
            session: self.session,
            label: None,
            summary: None,
            author: ReviewAuthor::Agent {
                id: "agent:1".into(),
                name: "agent".into(),
            },
            key: None,
        }))) {
            ResponseBody::Version { version } => version,
            other => panic!("{other:?}"),
        }
    }

    fn versions(&self) -> (Vec<VersionInfo>, Kept) {
        match ok(self.editor.handle(req(Command::VersionList {
            session: self.session,
        }))) {
            ResponseBody::Versions { versions, kept, .. } => (versions, kept),
            other => panic!("{other:?}"),
        }
    }

    fn version_bytes(&self, version: u64) -> Vec<u8> {
        let (reply, payload) = self.editor.handle_with(
            req(Command::VersionGet {
                session: self.session,
                version,
            }),
            Attachments::none(),
        );
        ok(reply);
        payload.unwrap().bytes
    }
}

fn file_names(store: &dyn ProjectStore) -> Vec<String> {
    store
        .read(&[Query::all("model.file")])
        .unwrap()
        .records
        .into_iter()
        .map(|record| record.key)
        .collect()
}

#[test]
fn an_edit_proceeds_while_a_version_is_written() {
    let store = MemoryStore::new();
    let f = Fixture::kept(&store);
    let at = f.edit();
    let snapshot = f.bytes();
    let version = f.save_version();
    assert_eq!((version.version, version.rev), (1, at));

    // The host has the version to write and has not written it yet.
    let plan = f.editor.project_plan(KEY).unwrap().unwrap();
    assert!(f.edit() > at, "an edit waits for no write");
    assert_eq!(f.versions(), (vec![version.clone()], Kept::Stored));
    assert_eq!(f.version_bytes(1), snapshot);
    f.editor.project_saved(KEY, write(&store, &plan));
    f.pump(&store);

    let g = Fixture::reopened(&store);
    assert_eq!(g.versions().0, [version]);
    assert_eq!(g.version_bytes(1), snapshot);
}

#[test]
fn a_version_the_store_refuses_is_written_with_the_next_save() {
    let store = MemoryStore::new();
    let f = Fixture::kept(&store);
    let version = f.save_version();
    let refused = f.editor.project_plan(KEY).unwrap().unwrap();
    f.editor.project_failed(KEY, "the disk is full".into());
    drop(refused);
    assert!(file_names(&store).is_empty());

    f.pump(&store);
    assert!(
        file_names(&store)
            .iter()
            .any(|name| name.ends_with("/versions/1.json")),
        "{:?}",
        file_names(&store)
    );
    assert_eq!(Fixture::reopened(&store).versions().0, [version]);
}
