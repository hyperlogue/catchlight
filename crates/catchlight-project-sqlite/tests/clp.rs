use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catchlight_project::conformance::{self, Harness};
use catchlight_project::{BlobHash, Change, ProjectStore, Query, Record, Revision, StoreError};
use catchlight_project_sqlite::ClpFile;

struct Files {
    dir: tempfile::TempDir,
    made: AtomicU32,
}

impl Harness for Files {
    type Store = ClpFile;

    fn create(&self) -> Result<ClpFile, StoreError> {
        let nth = self.made.fetch_add(1, Ordering::Relaxed);
        ClpFile::create(self.dir.path().join(format!("{nth}.clp")))
    }

    fn reopen(&self, store: ClpFile) -> Result<ClpFile, StoreError> {
        let path = store
            .path()
            .ok_or_else(|| StoreError::backend("held in memory"))?
            .to_path_buf();
        drop(store);
        ClpFile::open(path)
    }
}

#[test]
fn a_clp_file_conforms() {
    let files = Files {
        dir: tempfile::tempdir().unwrap(),
        made: AtomicU32::new(0),
    };
    let failures = conformance::run(&files);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn put(key: &str, value: &str) -> Change {
    Change::Put(Record {
        collection: "a".to_string(),
        key: key.to_string(),
        value: value.as_bytes().to_vec(),
    })
}

#[test]
fn the_log_sits_beside_an_open_file_and_is_gone_once_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let file = ClpFile::create(&path).unwrap();
    file.commit(Revision(0), &[put("k", "v")]).unwrap();
    assert!(sidecar(&path, "-wal").exists());

    drop(file);
    assert!(!sidecar(&path, "-wal").exists());
    assert!(!sidecar(&path, "-shm").exists());
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["p.clp"]);
}

#[test]
fn a_file_copied_after_closing_is_the_whole_project() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let file = ClpFile::create(&path).unwrap();
    file.commit(Revision(0), &[put("k", "v")]).unwrap();
    file.put_blob(BlobHash::of(b"blob"), b"blob").unwrap();
    drop(file);

    let copy = dir.path().join("copy.clp");
    std::fs::copy(&path, &copy).unwrap();
    let copy = ClpFile::open(&copy).unwrap();
    let read = copy.read(&[Query::all("a")]).unwrap();
    assert_eq!(read.revision, Revision(1));
    assert_eq!(read.records.len(), 1);
    assert_eq!(copy.get_blob(BlobHash::of(b"blob"), None).unwrap(), b"blob");
}

#[test]
fn create_refuses_a_path_that_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    std::fs::write(&path, b"someone's file").unwrap();
    assert!(ClpFile::create(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"someone's file");
}

#[test]
fn open_refuses_what_is_not_a_clp_file() {
    let dir = tempfile::tempdir().unwrap();
    assert!(ClpFile::open(dir.path().join("missing.clp")).is_err());
    assert!(!dir.path().join("missing.clp").exists());

    let other = dir.path().join("other.sqlite");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE t (x)")
        .unwrap();
    let refused = ClpFile::open(&other).unwrap_err();
    assert!(refused.to_string().contains("not a .clp file"), "{refused}");

    let text = dir.path().join("text.clp");
    std::fs::write(&text, b"not a database at all, just some text").unwrap();
    assert!(ClpFile::open(&text).is_err());
}

#[test]
fn open_refuses_a_container_layout_it_does_not_know() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    drop(ClpFile::create(&path).unwrap());
    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 2)
        .unwrap();
    let refused = ClpFile::open(&path).unwrap_err();
    assert!(
        refused.to_string().contains("container layout 2"),
        "{refused}"
    );
}

#[test]
fn two_handles_on_one_file_see_each_other_and_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let first = ClpFile::create(&path).unwrap();
    let second = ClpFile::open(&path).unwrap();
    first.commit(Revision(0), &[put("k", "first")]).unwrap();
    let refused = second
        .commit(Revision(0), &[put("k", "second")])
        .unwrap_err();
    assert!(matches!(
        refused,
        StoreError::Conflict {
            actual: Revision(1),
            ..
        }
    ));
    let read = second.read(&[Query::all("a")]).unwrap();
    assert_eq!(read.records[0].value, b"first");
}

#[test]
fn compacting_gives_back_what_deleted_blobs_took() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let file = ClpFile::create(&path).unwrap();
    let big = vec![7u8; 4 << 20];
    file.put_blob(BlobHash::of(&big), &big).unwrap();
    file.put_blob(BlobHash::of(b"kept"), b"kept").unwrap();
    file.delete_blobs(&[BlobHash::of(&big)]).unwrap();
    assert!(file.integrity().unwrap().is_empty());

    file.compact().unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() < 1 << 20);
    assert!(file.integrity().unwrap().is_empty());
    assert_eq!(file.get_blob(BlobHash::of(b"kept"), None).unwrap(), b"kept");
}

struct Memory;

impl Harness for Memory {
    type Store = ClpFile;

    fn create(&self) -> Result<ClpFile, StoreError> {
        ClpFile::in_memory()
    }

    fn reopen(&self, store: ClpFile) -> Result<ClpFile, StoreError> {
        ClpFile::from_bytes(&store.to_bytes()?)
    }
}

#[test]
fn a_clp_held_in_memory_conforms_across_its_bytes() {
    let failures = conformance::run(&Memory);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn bytes_and_files_are_the_same_clp() {
    let dir = tempfile::tempdir().unwrap();

    let memory = ClpFile::in_memory().unwrap();
    memory
        .commit(Revision(0), &[put("k", "from memory")])
        .unwrap();
    memory.put_blob(BlobHash::of(b"blob"), b"blob").unwrap();
    let path = dir.path().join("written.clp");
    std::fs::write(&path, memory.to_bytes().unwrap()).unwrap();
    let file = ClpFile::open(&path).unwrap();
    assert_eq!(
        file.read(&[Query::all("a")]).unwrap().records[0].value,
        b"from memory"
    );
    file.commit(Revision(1), &[put("k", "from the file")])
        .unwrap();
    drop(file);

    let memory = ClpFile::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
    let read = memory.read(&[Query::all("a")]).unwrap();
    assert_eq!(
        (read.revision, read.records[0].value.as_slice()),
        (Revision(2), &b"from the file"[..])
    );
    assert_eq!(
        memory.get_blob(BlobHash::of(b"blob"), None).unwrap(),
        b"blob"
    );
    assert!(memory.path().is_none());
}

#[test]
fn bytes_that_are_not_a_clp_are_refused() {
    assert!(ClpFile::from_bytes(b"").is_err());
    assert!(ClpFile::from_bytes(b"not a database at all, just some text").is_err());
    let other = rusqlite::Connection::open_in_memory().unwrap();
    other.execute_batch("CREATE TABLE t (x)").unwrap();
    let mut other = other;
    let bytes = other.serialize(rusqlite::MAIN_DB).unwrap().to_vec();
    let refused = ClpFile::from_bytes(&bytes).unwrap_err();
    assert!(refused.to_string().contains("not a .clp file"), "{refused}");
}
