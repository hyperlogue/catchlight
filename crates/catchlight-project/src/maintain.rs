//! Looking after a Project where it is kept: whether it is whole, and what
//! in it nothing names any more.

use std::collections::{BTreeSet, HashMap};

use crate::project::{Opening, ProjectError};
use crate::records::FORMAT;
use crate::store::{BlobHash, BlobStat, ProjectStore, Revision, StoreError};

/// What [`check`] found. A Project with no `problems` opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub revision: Revision,
    /// The models it holds, by Id and name. Empty when it does not open.
    pub models: Vec<(String, String)>,
    pub records: usize,
    pub record_bytes: u64,
    pub blobs: usize,
    pub blob_bytes: u64,
    /// Blobs no record names, which [`collect_garbage`] deletes.
    pub unnamed: Vec<BlobStat>,
    pub problems: Vec<String>,
}

/// Reads all of the Project: every blob is hashed and the model is loaded.
pub fn check(store: &dyn ProjectStore) -> Result<Checked, ProjectError> {
    let snapshot = store.read(&Opening::queries())?;
    let mut checked = Checked {
        revision: snapshot.revision,
        models: Vec::new(),
        records: snapshot.records.len(),
        record_bytes: snapshot.records.iter().map(|r| r.value.len() as u64).sum(),
        blobs: 0,
        blob_bytes: 0,
        unnamed: Vec::new(),
        problems: Vec::new(),
    };
    let held = store.list_blobs()?;
    checked.blobs = held.len();
    checked.blob_bytes = held.iter().map(|blob| blob.len).sum();
    let mut bytes = HashMap::new();
    for blob in &held {
        let read = store.get_blob(blob.hash, None)?;
        if BlobHash::of(&read) != blob.hash {
            checked
                .problems
                .push(format!("blob {} holds other bytes", blob.hash));
        }
        bytes.insert(blob.hash, read);
    }

    let opening = match Opening::new(snapshot) {
        Ok(opening) => opening,
        Err(e) => {
            checked.problems.push(e.to_string());
            return Ok(checked);
        }
    };
    let named: BTreeSet<BlobHash> = opening.blobs().iter().copied().collect();
    checked.unnamed = held
        .iter()
        .filter(|blob| !named.contains(&blob.hash))
        .copied()
        .collect();
    match opening.finish(&bytes) {
        // Said once here, not once per record that names it.
        Err(ProjectError::Store(StoreError::MissingBlob(_))) => {}
        Err(e) => checked.problems.push(e.to_string()),
        Ok((_, contents)) => {
            checked.models = contents
                .models
                .iter()
                .map(|(id, held)| (id.to_string(), held.name.clone()))
                .collect();
        }
    }
    for hash in named {
        if !bytes.contains_key(&hash) {
            checked.problems.push(format!("blob {hash} is missing"));
        }
    }
    Ok(checked)
}

/// Deletes the blobs no record names, and returns them.
///
/// Refused for a Project in another format: its records may name blobs in
/// ways this catchlight does not know to look for.
pub fn collect_garbage(store: &dyn ProjectStore) -> Result<Vec<BlobStat>, ProjectError> {
    let opening = Opening::new(store.read(&Opening::queries())?)?;
    if opening.format() != FORMAT {
        return Err(ProjectError::OlderFormat {
            found: opening.format(),
        });
    }
    let named: BTreeSet<&BlobHash> = opening.blobs().iter().collect();
    let unnamed: Vec<BlobStat> = store
        .list_blobs()?
        .into_iter()
        .filter(|blob| !named.contains(&blob.hash))
        .collect();
    let hashes: Vec<BlobHash> = unnamed.iter().map(|blob| blob.hash).collect();
    store.delete_blobs(&hashes)?;
    Ok(unnamed)
}
