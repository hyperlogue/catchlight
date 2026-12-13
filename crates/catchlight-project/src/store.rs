use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use sha2::{Digest, Sha256};

/// Where a Project's bytes are kept.
///
/// Records are small values under a string key in a named collection; blobs
/// are large values named by their hash. A store gives neither any meaning.
/// Every call is one round trip for a store that is far away: none needs an
/// answer from an earlier one to be made, and each can be repeated safely
/// except [`commit`](Self::commit), which says so itself with a conflict.
pub trait ProjectStore: Send + Sync + fmt::Debug {
    /// What `queries` select, in their order, all as of one revision. A
    /// record two queries select is returned twice.
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError>;

    /// The collections that hold a record, sorted as keys are.
    fn collections(&self) -> Result<Vec<String>, StoreError>;

    /// Applies `changes` in order, all of them or none, and moves the
    /// revision on by one. Refused with [`StoreError::Conflict`] unless the
    /// store is at `expected`. Deleting a missing record is not an error.
    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError>;

    /// Each blob's length in bytes, or `None` for one the store lacks.
    fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError>;

    /// Keeps `bytes`, which must hash to `hash`. A blob the store already
    /// has is left as it is. Blobs stand outside the revision: put one
    /// before committing the record that names it.
    fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError>;

    /// The blob's bytes, or those of `range` cut to the blob's length as
    /// [`clamp_range`] cuts it.
    fn get_blob(&self, hash: BlobHash, range: Option<Range<u64>>) -> Result<Vec<u8>, StoreError>;

    /// Every blob, sorted by hash.
    fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError>;

    /// Deleting a missing blob is not an error. A store never deletes a
    /// blob on its own: which ones no record names is the caller's to know.
    fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError>;
}

/// Copies all that `from` holds into `to`, which must be at revision zero:
/// every blob, then every record in one commit. Blobs `to` holds already
/// are not sent again. Retry once if the source revision changes.
pub fn copy(from: &dyn ProjectStore, to: &dyn ProjectStore) -> Result<Revision, StoreError> {
    let mut expected = from.read(&[])?.revision;
    let mut retried = false;
    let mut staged = Vec::new();
    loop {
        let queries: Vec<Query> = from.collections()?.into_iter().map(Query::all).collect();
        let snapshot = from.read(&queries)?;
        let mut actual = snapshot.revision;
        if actual == expected {
            let blobs: Vec<_> = from
                .list_blobs()?
                .into_iter()
                .map(|blob| blob.hash)
                .collect();
            // A retry cannot publish blobs collected from the source in the meantime.
            for hash in &staged {
                if blobs.binary_search(hash).is_err() {
                    return Err(StoreError::MissingBlob(*hash));
                }
            }
            for (hash, held) in blobs.iter().zip(to.stat_blobs(&blobs)?) {
                if held.is_none() {
                    to.put_blob(*hash, &from.get_blob(*hash, None)?)?;
                    staged.push(*hash);
                }
            }
            actual = from.read(&[])?.revision;
            if actual == expected {
                let changes: Vec<_> = snapshot.records.into_iter().map(Change::Put).collect();
                return to.commit(Revision(0), &changes);
            }
        }
        if retried {
            return Err(StoreError::Conflict { expected, actual });
        }
        expected = actual;
        retried = true;
    }
}

/// Counts a store's commits from zero, the empty store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Revision(pub u64);

impl Revision {
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub collection: String,
    pub select: Select,
}

impl Query {
    pub fn all(collection: impl Into<String>) -> Self {
        Self {
            collection: collection.into(),
            select: Select::All,
        }
    }
}

/// Which of a collection's records a query returns. Whatever is selected
/// comes back sorted by key, compared as UTF-8 bytes, each record once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Select {
    All,
    /// A key with no record selects nothing.
    Keys(Vec<String>),
    Prefix(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub collection: String,
    pub key: String,
    pub value: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: Revision,
    pub records: Vec<Record>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Put(Record),
    Delete { collection: String, key: String },
}

/// The SHA-256 of a blob's bytes as they were given, before anything a
/// store does to keep them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobHash([u8; 32]);

impl BlobHash {
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Lowercase hex, as [`FromStr`] reads it.
impl fmt::Display for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlobHash({self})")
    }
}

impl serde::Serialize for BlobHash {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for BlobHash {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        hex.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a blob hash is 64 hex digits")]
pub struct BadBlobHash;

impl FromStr for BlobHash {
    type Err = BadBlobHash;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (pairs, []) = s.as_bytes().as_chunks::<2>() else {
            return Err(BadBlobHash);
        };
        let mut bytes = [0u8; 32];
        if pairs.len() != bytes.len() {
            return Err(BadBlobHash);
        }
        for (byte, pair) in bytes.iter_mut().zip(pairs) {
            let pair = std::str::from_utf8(pair).map_err(|_| BadBlobHash)?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| BadBlobHash)?;
        }
        Ok(Self(bytes))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobStat {
    pub hash: BlobHash,
    pub len: u64,
}

/// `range` cut to a blob of `len` bytes: an end past the blob stops at its
/// end, and a start past it leaves nothing. A reversed range is empty.
#[must_use]
pub fn clamp_range(range: Option<Range<u64>>, len: u64) -> Range<u64> {
    let Some(range) = range else { return 0..len };
    let start = range.start.min(len);
    start..range.end.clamp(start, len)
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the project is at revision {actual}, not {expected}")]
    Conflict {
        expected: Revision,
        actual: Revision,
    },
    #[error("the project has no blob {0}")]
    MissingBlob(BlobHash),
    #[error("these bytes do not hash to {0}")]
    HashMismatch(BlobHash),
    #[error("the project is open for reading only")]
    ReadOnly,
    /// `holder` describes who, in its own words; empty when unknown.
    #[error("the project is open for writing elsewhere{}", if .holder.is_empty() { String::new() } else { format!(": {}", .holder) })]
    Locked { holder: String },
    #[error(transparent)]
    Backend(Box<dyn std::error::Error + Send + Sync>),
}

impl StoreError {
    pub fn backend(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Backend(error.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_hash_reads_back_from_its_hex() {
        let hash = BlobHash::of(b"abc");
        let hex = hash.to_string();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex.parse(), Ok(hash));
        assert_eq!(hex[1..].parse::<BlobHash>(), Err(BadBlobHash));
        assert_eq!(format!("{hex}00").parse::<BlobHash>(), Err(BadBlobHash));
        assert_eq!(hex.replace('b', "g").parse::<BlobHash>(), Err(BadBlobHash));
        assert_eq!("+".repeat(64).parse::<BlobHash>(), Err(BadBlobHash));
    }
}
