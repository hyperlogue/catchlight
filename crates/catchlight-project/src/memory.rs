use std::collections::BTreeMap;
use std::ops::{Bound, Range};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::store::{
    BlobHash, BlobStat, Change, ProjectStore, Query, Record, Revision, Select, Snapshot,
    StoreError, clamp_range,
};

/// A Project that lasts as long as this value: for tests, and for a
/// Project not yet given a place to be kept.
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    revision: Revision,
    records: BTreeMap<(String, String), Vec<u8>>,
    blobs: BTreeMap<BlobHash, Arc<[u8]>>,
}

impl MemoryStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere leaves the maps whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// The records of `collection` whose keys start with `prefix`.
    fn run<'a>(
        &'a self,
        collection: &'a str,
        prefix: &'a str,
    ) -> impl Iterator<Item = Record> + 'a {
        let start = (collection.to_string(), prefix.to_string());
        self.records
            .range((Bound::Included(start), Bound::Unbounded))
            .take_while(move |((of, key), _)| of == collection && key.starts_with(prefix))
            .map(|((of, key), value)| Record {
                collection: of.clone(),
                key: key.clone(),
                value: value.clone(),
            })
    }

    fn select(&self, query: &Query, into: &mut Vec<Record>) {
        match &query.select {
            Select::All => into.extend(self.run(&query.collection, "")),
            Select::Prefix(prefix) => into.extend(self.run(&query.collection, prefix)),
            Select::Keys(keys) => {
                let mut keys: Vec<&String> = keys.iter().collect();
                keys.sort();
                keys.dedup();
                for key in keys {
                    let at = (query.collection.clone(), key.clone());
                    if let Some(value) = self.records.get(&at) {
                        into.push(Record {
                            collection: query.collection.clone(),
                            key: key.clone(),
                            value: value.clone(),
                        });
                    }
                }
            }
        }
    }
}

impl ProjectStore for MemoryStore {
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError> {
        let state = self.state();
        let mut records = Vec::new();
        for query in queries {
            state.select(query, &mut records);
        }
        Ok(Snapshot {
            revision: state.revision,
            records,
        })
    }

    fn collections(&self) -> Result<Vec<String>, StoreError> {
        let state = self.state();
        let mut collections: Vec<String> = state.records.keys().map(|(c, _)| c.clone()).collect();
        collections.dedup();
        Ok(collections)
    }

    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
        let mut state = self.state();
        if state.revision != expected {
            return Err(StoreError::Conflict {
                expected,
                actual: state.revision,
            });
        }
        for change in changes {
            match change {
                Change::Put(record) => {
                    let at = (record.collection.clone(), record.key.clone());
                    state.records.insert(at, record.value.clone());
                }
                Change::Delete { collection, key } => {
                    state.records.remove(&(collection.clone(), key.clone()));
                }
            }
        }
        state.revision = expected.next();
        Ok(state.revision)
    }

    fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError> {
        let state = self.state();
        Ok(hashes
            .iter()
            .map(|hash| state.blobs.get(hash).map(|bytes| bytes.len() as u64))
            .collect())
    }

    fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
        if BlobHash::of(bytes) != hash {
            return Err(StoreError::HashMismatch(hash));
        }
        self.state()
            .blobs
            .entry(hash)
            .or_insert_with(|| bytes.into());
        Ok(())
    }

    fn get_blob(&self, hash: BlobHash, range: Option<Range<u64>>) -> Result<Vec<u8>, StoreError> {
        let bytes = self
            .state()
            .blobs
            .get(&hash)
            .cloned()
            .ok_or(StoreError::MissingBlob(hash))?;
        let range = clamp_range(range, bytes.len() as u64);
        // Within `bytes`, so within `usize`.
        Ok(bytes[range.start as usize..range.end as usize].to_vec())
    }

    fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError> {
        Ok(self
            .state()
            .blobs
            .iter()
            .map(|(hash, bytes)| BlobStat {
                hash: *hash,
                len: bytes.len() as u64,
            })
            .collect())
    }

    fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError> {
        let mut state = self.state();
        for hash in hashes {
            state.blobs.remove(hash);
        }
        Ok(())
    }
}
