use std::ops::Range;

use catchlight_project::{
    BlobHash, BlobStat, Change, MemoryStore, ProjectStore, Query, Record, Revision, Snapshot,
    StoreError, copy,
};

fn put(collection: &str, value: u8) -> Change {
    Change::Put(Record {
        collection: collection.into(),
        key: "k".into(),
        value: vec![value],
    })
}

#[derive(Debug)]
enum Edit {
    AfterListing,
    EveryBlobList,
    RemoveBlob,
}

#[derive(Debug)]
struct Changing(MemoryStore, Edit);

impl ProjectStore for Changing {
    fn read(&self, queries: &[Query]) -> Result<Snapshot, StoreError> {
        self.0.read(queries)
    }
    fn collections(&self) -> Result<Vec<String>, StoreError> {
        let names = self.0.collections()?;
        if matches!(self.1, Edit::AfterListing) && self.read(&[])?.revision == Revision(1) {
            self.commit(
                Revision(1),
                &[
                    put("a", 2),
                    put("b", 2),
                    Change::Delete {
                        collection: "gone".into(),
                        key: "k".into(),
                    },
                ],
            )?;
        }
        Ok(names)
    }
    fn commit(&self, expected: Revision, changes: &[Change]) -> Result<Revision, StoreError> {
        self.0.commit(expected, changes)
    }
    fn stat_blobs(&self, hashes: &[BlobHash]) -> Result<Vec<Option<u64>>, StoreError> {
        self.0.stat_blobs(hashes)
    }
    fn put_blob(&self, hash: BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
        self.0.put_blob(hash, bytes)
    }
    fn get_blob(&self, hash: BlobHash, range: Option<Range<u64>>) -> Result<Vec<u8>, StoreError> {
        let bytes = self.0.get_blob(hash, range)?;
        if matches!(self.1, Edit::RemoveBlob) {
            self.commit(Revision(0), &[])?;
            self.delete_blobs(&[hash])?;
        }
        Ok(bytes)
    }
    fn list_blobs(&self) -> Result<Vec<BlobStat>, StoreError> {
        if matches!(self.1, Edit::EveryBlobList) {
            let revision = self.read(&[])?.revision;
            assert!(revision.0 < 2, "the copy retried more than once");
            self.commit(revision, &[])?;
        }
        self.0.list_blobs()
    }
    fn delete_blobs(&self, hashes: &[BlobHash]) -> Result<(), StoreError> {
        self.0.delete_blobs(hashes)
    }
}

#[test]
fn a_copy_repeats_collection_discovery_after_a_commit() {
    let from = Changing(MemoryStore::new(), Edit::AfterListing);
    from.commit(Revision(0), &[put("a", 1), put("gone", 1)])
        .unwrap();
    let to = MemoryStore::new();
    copy(&from, &to).unwrap();
    assert_eq!(to.collections().unwrap(), ["a", "b"]);
    let queries = [Query::all("a"), Query::all("b")];
    assert_eq!(
        to.read(&queries).unwrap().records,
        from.read(&queries).unwrap().records
    );
}

#[test]
fn a_copy_of_a_busy_store_stops_after_one_retry_without_committing() {
    let from = Changing(MemoryStore::new(), Edit::EveryBlobList);
    let to = MemoryStore::new();
    assert!(matches!(
        copy(&from, &to),
        Err(StoreError::Conflict {
            expected: Revision(1),
            actual: Revision(2)
        })
    ));
    assert_eq!(to.read(&[]).unwrap().revision, Revision(0));
}

#[test]
fn a_blob_removed_during_transfer_cannot_enter_the_retried_copy() {
    let from = Changing(MemoryStore::new(), Edit::RemoveBlob);
    let hash = BlobHash::of(b"removed");
    from.put_blob(hash, b"removed").unwrap();
    let to = MemoryStore::new();
    assert!(matches!(copy(&from, &to), Err(StoreError::MissingBlob(missing)) if missing == hash));
    assert_eq!(to.read(&[]).unwrap().revision, Revision(0));
}
