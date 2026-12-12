#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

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

#[test]
fn one_handle_writes_and_the_rest_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let writer = ClpFile::create(&path).unwrap();
    writer.commit(Revision(0), &[put("k", "v")]).unwrap();
    assert!(sidecar(&path, "-lock").exists());

    let refused = ClpFile::open(&path).unwrap_err();
    let StoreError::Locked { holder } = &refused else {
        panic!("{refused}");
    };
    if cfg!(unix) {
        assert!(
            holder.contains(&format!("process {}", std::process::id())),
            "{holder}"
        );
    }

    let reader = ClpFile::open_read_only(&path).unwrap();
    assert!(reader.is_read_only());
    assert_eq!(
        reader.read(&[Query::all("a")]).unwrap().records[0].value,
        b"v"
    );
    assert!(matches!(
        reader.commit(Revision(1), &[]),
        Err(StoreError::ReadOnly)
    ));
    assert!(matches!(
        reader.put_blob(BlobHash::of(b"x"), b"x"),
        Err(StoreError::ReadOnly)
    ));
    assert!(matches!(
        reader.delete_blobs(&[]),
        Err(StoreError::ReadOnly)
    ));
    assert!(matches!(reader.compact(), Err(StoreError::ReadOnly)));

    // What the writer commits next, the reader sees.
    writer.commit(Revision(1), &[put("k", "w")]).unwrap();
    assert_eq!(
        reader.read(&[Query::all("a")]).unwrap().records[0].value,
        b"w"
    );

    drop(writer);
    assert!(!sidecar(&path, "-lock").exists());
    let next = ClpFile::open(&path).unwrap();
    assert_eq!(next.commit(Revision(2), &[]).unwrap(), Revision(3));
    assert_eq!(reader.read(&[]).unwrap().revision, Revision(3));
}

#[test]
fn a_lock_file_nobody_holds_is_no_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    drop(ClpFile::create(&path).unwrap());
    // What a writer that was killed leaves on a system that keeps the file.
    std::fs::write(sidecar(&path, "-lock"), "someone, process 1\n").unwrap();
    let writer = ClpFile::open(&path).unwrap();
    writer.commit(Revision(0), &[put("k", "v")]).unwrap();
}

#[test]
fn opening_unlocked_gets_past_a_lock_and_two_writers_conflict_rather_than_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let held = ClpFile::create(&path).unwrap();
    let forced = ClpFile::open_unlocked(&path).unwrap();
    forced.commit(Revision(0), &[put("k", "forced")]).unwrap();
    assert!(matches!(
        held.commit(Revision(0), &[put("k", "held")]),
        Err(StoreError::Conflict {
            actual: Revision(1),
            ..
        })
    ));
    drop(forced);
    // The lock is still the first handle's.
    assert!(matches!(
        ClpFile::open(&path),
        Err(StoreError::Locked { .. })
    ));
}

#[test]
fn a_lock_passes_between_threads_that_all_want_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    drop(ClpFile::create(&path).unwrap());
    let commits: usize = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = 0;
                    for _ in 0..200 {
                        match ClpFile::open(&path) {
                            Ok(file) => {
                                let at = file.read(&[]).unwrap().revision;
                                // No other writer: nothing can be in the way.
                                file.commit(at, &[]).unwrap();
                                mine += 1;
                            }
                            Err(StoreError::Locked { .. }) => std::thread::yield_now(),
                            Err(e) => panic!("{e}"),
                        }
                    }
                    mine
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum()
    });
    assert!(commits > 0);
    let file = ClpFile::open(&path).unwrap();
    assert_eq!(file.read(&[]).unwrap().revision, Revision(commits as u64));
}

#[test]
fn opening_a_missing_file_makes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.clp");
    assert!(ClpFile::open(&path).is_err());
    assert!(ClpFile::open_read_only(&path).is_err());
    assert!(ClpFile::open_unlocked(&path).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_reader_leaves_one_file_whether_it_closes_before_or_after_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.clp");
    let writer = ClpFile::create(&path).unwrap();
    writer.commit(Revision(0), &[put("k", "v")]).unwrap();
    drop(writer);

    let alone = ClpFile::open_read_only(&path).unwrap();
    assert_eq!(alone.read(&[]).unwrap().revision, Revision(1));
    drop(alone);
    assert_eq!(names(dir.path()), ["p.clp"]);

    let writer = ClpFile::open(&path).unwrap();
    let reader = ClpFile::open_read_only(&path).unwrap();
    writer.commit(Revision(1), &[put("k", "w")]).unwrap();
    assert_eq!(reader.read(&[]).unwrap().revision, Revision(2));
    drop(writer);
    // The reader still has the log open, and reads what it holds.
    assert_eq!(
        reader.read(&[Query::all("a")]).unwrap().records[0].value,
        b"w"
    );
    drop(reader);
    assert_eq!(names(dir.path()), ["p.clp"]);

    let writer = ClpFile::open(&path).unwrap();
    let reader = ClpFile::open_read_only(&path).unwrap();
    assert_eq!(reader.read(&[]).unwrap().revision, Revision(2));
    drop(reader);
    writer.commit(Revision(2), &[]).unwrap();
    drop(writer);
    assert_eq!(names(dir.path()), ["p.clp"]);
    assert_eq!(
        ClpFile::open(&path).unwrap().read(&[]).unwrap().revision,
        Revision(3)
    );
}
