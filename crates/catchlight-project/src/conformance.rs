//! What every [`ProjectStore`] must do, as cases any backend in any
//! language can run: [`CASES`] is the same file the TypeScript stores are
//! held to.

use serde::Deserialize;

use crate::store::{
    BlobHash, BlobStat, Change, ProjectStore, Query, Record, Revision, Select, StoreError,
};

/// A JSON array of cases, each a name and its steps. Bytes are written as a
/// string for its UTF-8, `{"hex": "…"}`, or `{"pattern": [start, end]}` for
/// the bytes `i % 251` over that range of `i`. A blob is named by its bytes.
pub const CASES: &str = include_str!("conformance/cases.json");

pub trait Harness {
    type Store: ProjectStore;

    /// A new, empty store.
    fn create(&self) -> Result<Self::Store, StoreError>;

    /// `store` as a later run of the program finds it.
    fn reopen(&self, store: Self::Store) -> Result<Self::Store, StoreError>;
}

/// Runs every case on a store of its own, and returns what failed.
pub fn run<H: Harness>(harness: &H) -> Vec<String> {
    let cases: Vec<Case> = match serde_json::from_str(CASES) {
        Ok(cases) => cases,
        Err(e) => return vec![format!("the cases do not parse: {e}")],
    };
    cases
        .iter()
        .filter_map(|case| {
            run_case(harness, case)
                .err()
                .map(|why| format!("{}: {why}", case.name))
        })
        .collect()
}

fn run_case<H: Harness>(harness: &H, case: &Case) -> Result<(), String> {
    let mut store = harness.create().map_err(|e| format!("create: {e}"))?;
    for (at, step) in case.steps.iter().enumerate() {
        let failed = |why: String| format!("step {}: {why}", at + 1);
        if matches!(step, Step::Reopen) {
            store = harness
                .reopen(store)
                .map_err(|e| failed(format!("reopen: {e}")))?;
        } else {
            step.run(&store).map_err(failed)?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Case {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Read {
        queries: Vec<QuerySpec>,
        revision: u64,
        records: Vec<(String, String, Bytes)>,
    },
    Collections {
        collections: Vec<String>,
    },
    /// Succeeds at `revision`, or is refused with the store at `conflict`.
    Commit {
        expected: u64,
        changes: Vec<ChangeSpec>,
        #[serde(default)]
        revision: Option<u64>,
        #[serde(default)]
        conflict: Option<u64>,
    },
    /// Sent under the hash of `claim` when there is one, and then refused.
    PutBlob {
        bytes: Bytes,
        #[serde(default)]
        claim: Option<Bytes>,
    },
    StatBlobs {
        blobs: Vec<Bytes>,
        lens: Vec<Option<u64>>,
    },
    /// Returns `bytes`, or with none is refused as missing.
    GetBlob {
        blob: Bytes,
        #[serde(default)]
        range: Option<(u64, u64)>,
        #[serde(default)]
        bytes: Option<Bytes>,
    },
    ListBlobs {
        blobs: Vec<Bytes>,
    },
    DeleteBlobs {
        blobs: Vec<Bytes>,
    },
    Reopen,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuerySpec {
    collection: String,
    #[serde(default)]
    keys: Option<Vec<String>>,
    #[serde(default)]
    prefix: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChangeSpec {
    Put(String, String, Bytes),
    Delete(String, String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Bytes {
    Text(String),
    Spec(BytesSpec),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BytesSpec {
    Hex(String),
    Pattern(u64, u64),
}

impl Bytes {
    fn get(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Text(text) => Ok(text.clone().into_bytes()),
            Self::Spec(BytesSpec::Pattern(start, end)) => {
                Ok((*start..*end).map(|i| (i % 251) as u8).collect())
            }
            Self::Spec(BytesSpec::Hex(hex)) => (0..hex.len())
                .step_by(2)
                .map(|at| {
                    hex.get(at..at + 2)
                        .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                        .ok_or_else(|| format!("{hex:?} is not hex"))
                })
                .collect(),
        }
    }

    fn hash(&self) -> Result<BlobHash, String> {
        Ok(BlobHash::of(&self.get()?))
    }
}

fn hashes(blobs: &[Bytes]) -> Result<Vec<BlobHash>, String> {
    blobs.iter().map(Bytes::hash).collect()
}

/// Long values are shown by their length and hash.
fn shown(bytes: &[u8]) -> String {
    if bytes.len() > 64 {
        return format!("{} bytes hashing to {}", bytes.len(), BlobHash::of(bytes));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => format!("{text:?}"),
        Err(_) => format!("{bytes:02x?}"),
    }
}

fn same<T: PartialEq + std::fmt::Debug>(what: &str, got: &T, want: &T) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what} is {got:?}, not {want:?}"))
    }
}

impl Step {
    fn run(&self, store: &impl ProjectStore) -> Result<(), String> {
        let refused = |e: StoreError| format!("refused: {e}");
        match self {
            Self::Reopen => Ok(()),
            Self::Read {
                queries,
                revision,
                records,
            } => {
                let queries: Vec<Query> = queries.iter().map(QuerySpec::query).collect();
                let got = store.read(&queries).map_err(refused)?;
                same("the revision", &got.revision.0, revision)?;
                let got: Vec<String> = got.records.iter().map(shown_record).collect();
                let want = records
                    .iter()
                    .map(|(collection, key, value)| {
                        Ok(shown_record(&Record {
                            collection: collection.clone(),
                            key: key.clone(),
                            value: value.get()?,
                        }))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                same("what was read", &got, &want)
            }
            Self::Collections { collections } => {
                let got = store.collections().map_err(refused)?;
                same("the collections", &got, collections)
            }
            Self::Commit {
                expected,
                changes,
                revision,
                conflict,
            } => {
                let changes = changes
                    .iter()
                    .map(ChangeSpec::change)
                    .collect::<Result<Vec<_>, _>>()?;
                match (store.commit(Revision(*expected), &changes), conflict) {
                    (Ok(got), None) => same("the new revision", &Some(got.0), revision),
                    (Ok(got), Some(_)) => Err(format!("committed as {got}, not refused")),
                    (
                        Err(StoreError::Conflict {
                            expected: e,
                            actual,
                        }),
                        Some(at),
                    ) => {
                        same("the revision asked for", &e.0, expected)?;
                        same("the revision in the way", &actual.0, at)
                    }
                    (Err(e), _) => Err(refused(e)),
                }
            }
            Self::PutBlob { bytes, claim } => {
                let bytes = bytes.get()?;
                let Some(claim) = claim else {
                    return store
                        .put_blob(BlobHash::of(&bytes), &bytes)
                        .map_err(refused);
                };
                let claim = claim.hash()?;
                match store.put_blob(claim, &bytes) {
                    Err(StoreError::HashMismatch(hash)) => same("the hash refused", &hash, &claim),
                    Err(e) => Err(refused(e)),
                    Ok(()) => Err("kept under a hash that is not its own".to_string()),
                }
            }
            Self::StatBlobs { blobs, lens } => {
                let got = store.stat_blobs(&hashes(blobs)?).map_err(refused)?;
                same("the lengths", &got, lens)
            }
            Self::GetBlob { blob, range, bytes } => {
                let hash = blob.hash()?;
                let range = range.map(|(start, end)| start..end);
                match (store.get_blob(hash, range), bytes) {
                    (Ok(got), Some(want)) => same("the bytes", &shown(&got), &shown(&want.get()?)),
                    (Ok(got), None) => Err(format!("returned {}, not missing", shown(&got))),
                    (Err(StoreError::MissingBlob(missing)), None) => {
                        same("the blob missing", &missing, &hash)
                    }
                    (Err(e), _) => Err(refused(e)),
                }
            }
            Self::ListBlobs { blobs } => {
                let mut want = blobs
                    .iter()
                    .map(|blob| {
                        let bytes = blob.get()?;
                        Ok(BlobStat {
                            hash: BlobHash::of(&bytes),
                            len: bytes.len() as u64,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                want.sort_by_key(|stat| stat.hash);
                same("the blobs", &store.list_blobs().map_err(refused)?, &want)
            }
            Self::DeleteBlobs { blobs } => store.delete_blobs(&hashes(blobs)?).map_err(refused),
        }
    }
}

fn shown_record(record: &Record) -> String {
    format!(
        "{}/{:?} = {}",
        record.collection,
        record.key,
        shown(&record.value)
    )
}

impl QuerySpec {
    fn query(&self) -> Query {
        let select = match (&self.keys, &self.prefix) {
            (Some(keys), _) => Select::Keys(keys.clone()),
            (None, Some(prefix)) => Select::Prefix(prefix.clone()),
            (None, None) => Select::All,
        };
        Query {
            collection: self.collection.clone(),
            select,
        }
    }
}

impl ChangeSpec {
    fn change(&self) -> Result<Change, String> {
        Ok(match self {
            Self::Put(collection, key, value) => Change::Put(Record {
                collection: collection.clone(),
                key: key.clone(),
                value: value.get()?,
            }),
            Self::Delete(collection, key) => Change::Delete {
                collection: collection.clone(),
                key: key.clone(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStore;

    struct Memory;

    impl Harness for Memory {
        type Store = MemoryStore;

        fn create(&self) -> Result<MemoryStore, StoreError> {
            Ok(MemoryStore::new())
        }

        fn reopen(&self, store: MemoryStore) -> Result<MemoryStore, StoreError> {
            Ok(store)
        }
    }

    #[test]
    fn the_memory_store_conforms() {
        let failures = run(&Memory);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// A store that forgets a delete, to show the cases can fail.
    #[derive(Debug)]
    struct KeepsDeleted(MemoryStore);

    impl ProjectStore for KeepsDeleted {
        fn read(&self, queries: &[Query]) -> Result<crate::Snapshot, StoreError> {
            self.0.read(queries)
        }
        fn collections(&self) -> Result<Vec<String>, StoreError> {
            self.0.collections()
        }
        fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
            let kept: Vec<Change> = changes
                .iter()
                .filter(|change| matches!(change, Change::Put(_)))
                .cloned()
                .collect();
            self.0.commit(expected, &kept)
        }
        fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError> {
            self.0.stat_blobs(hashes)
        }
        fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
            self.0.put_blob(hash, bytes)
        }
        fn get_blob(
            &self,
            hash: BlobHash,
            range: Option<std::ops::Range<u64>>,
        ) -> Result<Vec<u8>, StoreError> {
            self.0.get_blob(hash, range)
        }
        fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError> {
            self.0.list_blobs()
        }
        fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError> {
            self.0.delete_blobs(hashes)
        }
    }

    struct Broken;

    impl Harness for Broken {
        type Store = KeepsDeleted;

        fn create(&self) -> Result<KeepsDeleted, StoreError> {
            Ok(KeepsDeleted(MemoryStore::new()))
        }

        fn reopen(&self, store: KeepsDeleted) -> Result<KeepsDeleted, StoreError> {
            Ok(store)
        }
    }

    #[test]
    fn a_store_that_keeps_deleted_records_fails() {
        let failures = run(&Broken);
        assert!(
            failures.iter().any(|f| f.contains("what was read")),
            "{failures:?}"
        );
    }
}
