//! The `.clp` file: a catchlight Project kept in one SQLite database.
//!
//! While a file is open its write-ahead log sits beside it as `-wal` and
//! `-shm`, and holds commits the main file does not have yet: copying the
//! main file alone can lose them. Closing the last handle folds the log in
//! and removes both.
//!
//! One handle writes a file at a time, the others read: see [`ClpFile::open`].
//!
//! A `.clp` can also be held in memory, from its bytes and back to them:
//! how a browser, which has no file to open, reads and writes one.

#[cfg(any(unix, windows))]
mod lock;

#[cfg(any(unix, windows))]
use std::fs::File;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use catchlight_project::{
    BlobHash, BlobStat, Change, ProjectStore, Query, Record, Revision, Select, Snapshot,
    StoreError, clamp_range,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

/// "CLP1", in SQLite's `application_id`.
const APPLICATION_ID: i64 = 0x434C_5031;

/// The table layout, in SQLite's `user_version`. What the records mean is
/// versioned apart from it, inside them.
const CONTAINER: i64 = 1;

const SCHEMA: &str = "
    CREATE TABLE project (revision INTEGER NOT NULL);
    INSERT INTO project (revision) VALUES (0);
    CREATE TABLE records (
        collection TEXT NOT NULL,
        key TEXT NOT NULL,
        value BLOB NOT NULL,
        PRIMARY KEY (collection, key)
    );
    -- A rowid table, so a range of `data` is read without the rest.
    CREATE TABLE blobs (
        id INTEGER PRIMARY KEY,
        hash BLOB NOT NULL UNIQUE,
        data BLOB NOT NULL
    );
";

#[derive(Debug)]
pub struct ClpFile {
    /// `None` for one held in memory.
    path: Option<PathBuf>,
    connection: Mutex<Connection>,
    read_only: bool,
    /// After `connection`, so the file is closed before it is let go.
    #[cfg(any(unix, windows))]
    _lock: Option<lock::WriterLock>,
    /// After `connection` too: see [`Tidy`].
    #[cfg(any(unix, windows))]
    _tidy: Option<Tidy>,
}

/// A reader cannot fold the log into the file, so the last handle to close
/// being a reader would leave `-wal` and `-shm` beside a file nobody has
/// open. Once its own connection is closed, a reader opens the file as a
/// writer would and closes it again, unless a writer is there to do it.
#[cfg(any(unix, windows))]
#[derive(Debug)]
struct Tidy(PathBuf);

#[cfg(any(unix, windows))]
impl Drop for Tidy {
    fn drop(&mut self) {
        let left = ["-wal", "-shm"].iter().any(|suffix| {
            let mut name = self.0.as_os_str().to_owned();
            name.push(suffix);
            Path::new(&name).exists()
        });
        if !left {
            return;
        }
        if let Ok(lock::Taken::Held(_lock)) = lock::take(&self.0)
            && let Ok(connection) = connect(&self.0)
        {
            // Reading is what opens the log, and closing then folds it in.
            let _ = revision(&connection);
        }
    }
}

impl ClpFile {
    /// A new, empty Project at `path`, where there must be no file yet,
    /// open for writing.
    #[cfg(any(unix, windows))]
    pub fn create(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        // SQLite takes an empty file for a new database.
        File::create_new(path).map_err(StoreError::backend)?;
        let lock = writer_lock(path)?;
        let mut file = Self::over(Some(path), set_up(connect(path)?)?);
        file._lock = Some(lock);
        Ok(file)
    }

    /// Opens the file to write it, which one handle at a time may do:
    /// refused with [`StoreError::Locked`] while another has it, whatever
    /// process that is in. The file can still be read then, with
    /// [`open_read_only`](Self::open_read_only).
    ///
    /// A writer that ended without closing holds nothing: the operating
    /// system let go of its lock with it.
    #[cfg(any(unix, windows))]
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        there(path)?;
        let lock = writer_lock(path)?;
        let mut file = Self::open_unlocked(path)?;
        file._lock = Some(lock);
        Ok(file)
    }

    /// Opens the file to write it without asking whether another handle
    /// does: for when a lock is held by something that will never let go.
    /// If another writer is in fact at work, the two find out by
    /// [`StoreError::Conflict`], and neither overwrites the other.
    pub fn open_unlocked(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        there(path)?;
        let connection = connect(path)?;
        recognise(&connection, &path.display().to_string())?;
        Ok(Self::over(Some(path), connection))
    }

    /// Opens the file to read it, alongside whoever writes it. Every
    /// change is refused with [`StoreError::ReadOnly`].
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        there(path)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags).map_err(StoreError::backend)?;
        recognise(&connection, &path.display().to_string())?;
        let mut file = Self::over(Some(path), connection);
        file.read_only = true;
        #[cfg(any(unix, windows))]
        {
            file._tidy = Some(Tidy(path.to_path_buf()));
        }
        Ok(file)
    }

    #[must_use]
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// A new, empty Project held in memory.
    pub fn in_memory() -> Result<Self, StoreError> {
        let connection = Connection::open_in_memory().map_err(StoreError::backend)?;
        Ok(Self::over(None, set_up(connection)?))
    }

    /// The Project in a `.clp` file's bytes, held in memory. The file must
    /// have been closed: its bytes alone lack what its log still held.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, StoreError> {
        let mut bytes = bytes.to_vec();
        // The header's two journal fields: a file written with a log says
        // so there, and a database in memory cannot have one.
        if let Some(journal) = bytes.get_mut(18..20) {
            journal.fill(1);
        }
        let mut connection = Connection::open_in_memory().map_err(StoreError::backend)?;
        connection
            .deserialize_read_exact(rusqlite::MAIN_DB, bytes.as_slice(), bytes.len(), false)
            .map_err(StoreError::backend)?;
        recognise(&connection, "this")?;
        Ok(Self::over(None, connection))
    }

    /// The `.clp` file this Project is, as [`from_bytes`](Self::from_bytes)
    /// and [`open`](Self::open) read it.
    pub fn to_bytes(&self) -> Result<Vec<u8>, StoreError> {
        let mut connection = self.connection();
        let bytes = connection
            .serialize(rusqlite::MAIN_DB)
            .map_err(StoreError::backend)?;
        Ok(bytes.to_vec())
    }

    fn over(path: Option<&Path>, connection: Connection) -> Self {
        Self {
            path: path.map(Path::to_path_buf),
            connection: Mutex::new(connection),
            read_only: false,
            #[cfg(any(unix, windows))]
            _lock: None,
            #[cfg(any(unix, windows))]
            _tidy: None,
        }
    }

    /// What SQLite finds wrong with the file itself; nothing, when it is
    /// sound. What the Project in it holds is `catchlight_project::check`'s
    /// to say.
    pub fn integrity(&self) -> Result<Vec<String>, StoreError> {
        let connection = self.connection();
        let mut check = connection
            .prepare("PRAGMA integrity_check")
            .map_err(StoreError::backend)?;
        let found = check
            .query_map([], |row| row.get::<_, String>(0))
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(StoreError::backend)?;
        Ok(found.into_iter().filter(|line| line != "ok").collect())
    }

    /// Gives back to the file system the room deleted records and blobs
    /// left. Rewrites the whole file: not for every save.
    pub fn compact(&self) -> Result<(), StoreError> {
        self.writable()?;
        self.connection()
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(StoreError::backend)
    }

    /// `None` for a Project held in memory.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    const fn writable(&self) -> Result<(), StoreError> {
        if self.read_only {
            Err(StoreError::ReadOnly)
        } else {
            Ok(())
        }
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        // A panic mid-transaction rolled it back when the transaction dropped.
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Refuses a path with no file, before anything is made beside it.
fn there(path: &Path) -> Result<(), StoreError> {
    if path.is_file() {
        Ok(())
    } else {
        Err(StoreError::backend(format!(
            "{} is not a file",
            path.display()
        )))
    }
}

#[cfg(any(unix, windows))]
fn writer_lock(path: &Path) -> Result<lock::WriterLock, StoreError> {
    match lock::take(path).map_err(StoreError::backend)? {
        lock::Taken::Held(lock) => Ok(lock),
        lock::Taken::Elsewhere(holder) => Err(StoreError::Locked { holder }),
    }
}

fn set_up(mut connection: Connection) -> Result<Connection, StoreError> {
    let setup = connection.transaction().map_err(StoreError::backend)?;
    setup.execute_batch(SCHEMA).map_err(StoreError::backend)?;
    setup
        .pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(StoreError::backend)?;
    setup
        .pragma_update(None, "user_version", CONTAINER)
        .map_err(StoreError::backend)?;
    setup.commit().map_err(StoreError::backend)?;
    Ok(connection)
}

/// Refuses a database that is not a `.clp` this catchlight reads.
fn recognise(connection: &Connection, name: &str) -> Result<(), StoreError> {
    let pragma = |pragma: &str| {
        connection
            .pragma_query_value(None, pragma, |row| row.get::<_, i64>(0))
            .map_err(StoreError::backend)
    };
    if pragma("application_id")? != APPLICATION_ID {
        return Err(StoreError::backend(format!("{name} is not a .clp file")));
    }
    let container = pragma("user_version")?;
    if container != CONTAINER {
        return Err(StoreError::backend(format!(
            "{name} has container layout {container}; this catchlight reads {CONTAINER}"
        )));
    }
    Ok(())
}

fn connect(path: &Path) -> Result<Connection, StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags).map_err(StoreError::backend)?;
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(StoreError::backend)?;
    // With a write-ahead log, a power cut can lose the last commits but
    // never corrupts the file.
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(StoreError::backend)?;
    Ok(connection)
}

fn revision(connection: &Connection) -> Result<Revision, StoreError> {
    let revision: i64 = connection
        .query_row("SELECT revision FROM project", [], |row| row.get(0))
        .map_err(StoreError::backend)?;
    u64::try_from(revision)
        .map(Revision)
        .map_err(StoreError::backend)
}

fn select(
    connection: &Connection,
    query: &Query,
    into: &mut Vec<Record>,
) -> Result<(), rusqlite::Error> {
    let record = |key: String, value: Vec<u8>| Record {
        collection: query.collection.clone(),
        key,
        value,
    };
    let from = |prefix: &str, into: &mut Vec<Record>| {
        // `key` compares as bytes, so the keys with a prefix are one run
        // starting at the prefix itself.
        let mut rows = connection.prepare_cached(
            "SELECT key, value FROM records WHERE collection = ?1 AND key >= ?2 ORDER BY key",
        )?;
        let mut rows = rows.query(params![query.collection, prefix])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            if !key.starts_with(prefix) {
                break;
            }
            into.push(record(key, row.get(1)?));
        }
        Ok(())
    };
    match &query.select {
        Select::All => from("", into),
        Select::Prefix(prefix) => from(prefix, into),
        Select::Keys(keys) => {
            let mut keys: Vec<&String> = keys.iter().collect();
            keys.sort();
            keys.dedup();
            let mut one = connection
                .prepare_cached("SELECT value FROM records WHERE collection = ?1 AND key = ?2")?;
            for key in keys {
                let value = one
                    .query_row(params![query.collection, key], |row| row.get(0))
                    .optional()?;
                if let Some(value) = value {
                    into.push(record(key.clone(), value));
                }
            }
            Ok(())
        }
    }
}

/// A blob's row and its length.
fn blob_row(connection: &Connection, hash: BlobHash) -> Result<Option<(i64, u64)>, StoreError> {
    let found: Option<(i64, i64)> = connection
        .prepare_cached("SELECT id, length(data) FROM blobs WHERE hash = ?1")
        .and_then(|mut one| {
            one.query_row([hash.as_bytes()], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(StoreError::backend)?;
    found
        .map(|(id, len)| Ok((id, u64::try_from(len).map_err(StoreError::backend)?)))
        .transpose()
}

impl ProjectStore for ClpFile {
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError> {
        let mut connection = self.connection();
        // One transaction, so another process's commit cannot land between
        // the revision and the records.
        let reading = connection.transaction().map_err(StoreError::backend)?;
        let revision = revision(&reading)?;
        let mut records = Vec::new();
        for query in queries {
            select(&reading, query, &mut records).map_err(StoreError::backend)?;
        }
        Ok(Snapshot { revision, records })
    }

    fn collections(&self) -> Result<Vec<String>, StoreError> {
        let connection = self.connection();
        let mut all = connection
            .prepare_cached("SELECT DISTINCT collection FROM records ORDER BY collection")
            .map_err(StoreError::backend)?;
        all.query_map([], |row| row.get(0))
            .and_then(Iterator::collect)
            .map_err(StoreError::backend)
    }

    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
        self.writable()?;
        let mut connection = self.connection();
        let writing = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::backend)?;
        let actual = revision(&writing)?;
        if actual != expected {
            return Err(StoreError::Conflict { expected, actual });
        }
        let apply = || -> Result<(), rusqlite::Error> {
            let mut put = writing.prepare_cached(
                "INSERT INTO records (collection, key, value) VALUES (?1, ?2, ?3)
                 ON CONFLICT (collection, key) DO UPDATE SET value = excluded.value",
            )?;
            let mut delete =
                writing.prepare_cached("DELETE FROM records WHERE collection = ?1 AND key = ?2")?;
            for change in changes {
                match change {
                    Change::Put(record) => {
                        put.execute(params![record.collection, record.key, record.value])?;
                    }
                    Change::Delete { collection, key } => {
                        delete.execute(params![collection, key])?;
                    }
                }
            }
            Ok(())
        };
        apply().map_err(StoreError::backend)?;
        let next = expected.next();
        let stored = i64::try_from(next.0).map_err(StoreError::backend)?;
        writing
            .execute("UPDATE project SET revision = ?1", [stored])
            .map_err(StoreError::backend)?;
        writing.commit().map_err(StoreError::backend)?;
        Ok(next)
    }

    fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError> {
        let connection = self.connection();
        hashes
            .iter()
            .map(|hash| Ok(blob_row(&connection, *hash)?.map(|(_, len)| len)))
            .collect()
    }

    fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
        self.writable()?;
        if BlobHash::of(bytes) != hash {
            return Err(StoreError::HashMismatch(hash));
        }
        self.connection()
            .prepare_cached("INSERT INTO blobs (hash, data) VALUES (?1, ?2) ON CONFLICT DO NOTHING")
            .and_then(|mut put| put.execute(params![hash.as_bytes(), bytes]))
            .map_err(StoreError::backend)?;
        Ok(())
    }

    fn get_blob(&self, hash: BlobHash, range: Option<Range<u64>>) -> Result<Vec<u8>, StoreError> {
        let connection = self.connection();
        let (id, len) = blob_row(&connection, hash)?.ok_or(StoreError::MissingBlob(hash))?;
        let range = clamp_range(range, len);
        let mut bytes =
            vec![0; usize::try_from(range.end - range.start).map_err(StoreError::backend)?];
        let start = usize::try_from(range.start).map_err(StoreError::backend)?;
        connection
            .blob_open(rusqlite::MAIN_DB, "blobs", "data", id, true)
            .and_then(|blob| blob.read_at_exact(&mut bytes, start))
            .map_err(StoreError::backend)?;
        Ok(bytes)
    }

    fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError> {
        let connection = self.connection();
        let mut all = connection
            .prepare_cached("SELECT hash, length(data) FROM blobs ORDER BY hash")
            .map_err(StoreError::backend)?;
        let rows = all
            .query_map([], |row| {
                Ok((row.get::<_, [u8; 32]>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(StoreError::backend)?;
        rows.map(|row| {
            let (hash, len) = row.map_err(StoreError::backend)?;
            Ok(BlobStat {
                hash: BlobHash::from_bytes(hash),
                len: u64::try_from(len).map_err(StoreError::backend)?,
            })
        })
        .collect()
    }

    fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError> {
        self.writable()?;
        let mut connection = self.connection();
        let deleting = connection.transaction().map_err(StoreError::backend)?;
        for hash in hashes {
            deleting
                .prepare_cached("DELETE FROM blobs WHERE hash = ?1")
                .and_then(|mut delete| delete.execute([hash.as_bytes()]))
                .map_err(StoreError::backend)?;
        }
        deleting.commit().map_err(StoreError::backend)
    }
}
