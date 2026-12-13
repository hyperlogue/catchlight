#![cfg(target_arch = "wasm32")]

//! The browser boundary for `.clp` files. A tab keeps its Projects in its
//! own storage; this module is loaded only to read a `.clp` someone brought
//! or to write one to take away, and holds it in memory meanwhile.
//!
//! It is a store's parts rather than a store: TypeScript composes them into
//! a `ProjectStore`, and answers conflicts, wrong hashes and missing blobs
//! itself from what [`Clp::revision`] and [`Clp::blob_len`] say.

use catchlight_project::{BlobHash, Change, ProjectStore, Query, Record, Revision, Select};
use catchlight_project_sqlite::ClpFile;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

fn thrown(error: impl std::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

fn hash(hex: &str) -> Result<BlobHash, JsError> {
    hex.parse().map_err(thrown)
}

#[wasm_bindgen]
#[derive(Debug)]
pub struct Clp(ClpFile);

#[wasm_bindgen]
impl Clp {
    /// A new, empty Project.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<Self, JsError> {
        ClpFile::in_memory().map(Self).map_err(thrown)
    }

    /// The Project in a `.clp` file's bytes.
    #[wasm_bindgen(js_name = fromBytes)]
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, JsError> {
        ClpFile::from_bytes(bytes).map(Self).map_err(thrown)
    }

    /// The `.clp` file this Project is.
    #[wasm_bindgen(js_name = toBytes)]
    pub fn to_bytes(&self) -> Result<Vec<u8>, JsError> {
        self.0.to_bytes().map_err(thrown)
    }

    pub fn revision(&self) -> Result<f64, JsError> {
        // A revision counts commits: far below where an f64 loses integers.
        self.0
            .read(&[])
            .map(|read| read.revision.0 as f64)
            .map_err(thrown)
    }

    pub fn collections(&self) -> Result<Vec<String>, JsError> {
        self.0.collections().map_err(thrown)
    }

    /// The keys of `collection` that start with `prefix`, sorted.
    pub fn keys(&self, collection: String, prefix: String) -> Result<Vec<String>, JsError> {
        let query = Query {
            collection,
            select: Select::Prefix(prefix),
        };
        let read = self.0.read(&[query]).map_err(thrown)?;
        Ok(read.records.into_iter().map(|record| record.key).collect())
    }

    pub fn get(&self, collection: String, key: String) -> Result<Option<Vec<u8>>, JsError> {
        let query = Query {
            collection,
            select: Select::Keys(vec![key]),
        };
        let read = self.0.read(&[query]).map_err(thrown)?;
        Ok(read.records.into_iter().next().map(|record| record.value))
    }

    /// One change per index: a `Uint8Array` in `values` is put, anything
    /// else deletes.
    pub fn commit(
        &self,
        expected: f64,
        collections: Vec<String>,
        keys: Vec<String>,
        values: js_sys::Array,
    ) -> Result<f64, JsError> {
        let changes: Vec<Change> = collections
            .into_iter()
            .zip(keys)
            .zip(values.iter())
            .map(
                |((collection, key), value)| match value.dyn_into::<js_sys::Uint8Array>() {
                    Ok(value) => Change::Put(Record {
                        collection,
                        key,
                        value: value.to_vec(),
                    }),
                    Err(_) => Change::Delete { collection, key },
                },
            )
            .collect();
        self.0
            .commit(Revision(expected as u64), &changes)
            .map(|revision| revision.0 as f64)
            .map_err(thrown)
    }

    #[wasm_bindgen(js_name = blobLen)]
    pub fn blob_len(&self, hex: &str) -> Result<Option<f64>, JsError> {
        let lens = self.0.stat_blobs(&[hash(hex)?]).map_err(thrown)?;
        Ok(lens.first().copied().flatten().map(|len| len as f64))
    }

    #[wasm_bindgen(js_name = putBlob)]
    pub fn put_blob(&self, hex: &str, bytes: &[u8]) -> Result<(), JsError> {
        self.0.put_blob(hash(hex)?, bytes).map_err(thrown)
    }

    #[wasm_bindgen(js_name = getBlob)]
    pub fn get_blob(&self, hex: &str, start: f64, end: f64) -> Result<Vec<u8>, JsError> {
        self.0
            .get_blob(hash(hex)?, Some(start as u64..end as u64))
            .map_err(thrown)
    }

    /// Every blob's hash, sorted.
    #[wasm_bindgen(js_name = listBlobs)]
    pub fn list_blobs(&self) -> Result<Vec<String>, JsError> {
        let blobs = self.0.list_blobs().map_err(thrown)?;
        Ok(blobs.iter().map(|blob| blob.hash.to_string()).collect())
    }

    #[wasm_bindgen(js_name = deleteBlob)]
    pub fn delete_blob(&self, hex: &str) -> Result<(), JsError> {
        self.0.delete_blobs(&[hash(hex)?]).map_err(thrown)
    }
}
