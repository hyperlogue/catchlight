//! The Projects of the editor in this tab. The page owns their stores, so
//! it is the page that opens one, by reading what the editor asks for, and
//! that saves one, by writing what the editor plans.

use std::collections::HashMap;

use catchlight_editor_server::{EditorError, ProjectPlan};
use catchlight_project::{BlobHash, Select, Snapshot};

use crate::CatchlightEditor;

impl CatchlightEditor {
    /// What to read from a store to open the Project in it, as JSON in the
    /// shape of TypeScript's `Query[]`.
    #[must_use]
    pub fn project_queries_json() -> String {
        let queries: Vec<serde_json::Value> = catchlight_editor_server::Editor::project_queries()
            .into_iter()
            .map(|query| match query.select {
                Select::All => serde_json::json!({ "collection": query.collection }),
                Select::Keys(keys) => {
                    serde_json::json!({ "collection": query.collection, "keys": keys })
                }
                Select::Prefix(prefix) => {
                    serde_json::json!({ "collection": query.collection, "prefix": prefix })
                }
            })
            .collect();
        serde_json::Value::Array(queries).to_string()
    }

    /// Opens the Project read from the store under `key`, and returns its
    /// first session; see `Editor::open_project_pumped`.
    pub fn open_project_from(
        &self,
        key: &str,
        snapshot: Snapshot,
        blobs: &HashMap<BlobHash, Vec<u8>>,
        elsewhere: Option<String>,
    ) -> Result<u64, EditorError> {
        self.editor
            .open_project_pumped(key, snapshot, blobs, elsewhere)
            .map(|session| session.0)
    }

    pub fn project_plan_of(&self, key: &str) -> Result<Option<ProjectPlan>, EditorError> {
        self.editor.project_plan(key)
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
impl CatchlightEditor {
    /// The plan last taken for `key` was committed as `revision`.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(js_name = projectSaved))]
    pub fn project_saved(&self, key: &str, revision: f64) {
        self.editor.project_saved(key, revision as u64);
    }

    /// The plan last taken for `key` could not be written.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(js_name = projectFailed))]
    pub fn project_failed(&self, key: &str, why: String) {
        self.editor.project_failed(key, why);
    }

    /// The keys of the Projects some session is kept in.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(js_name = projectKeys))]
    pub fn project_keys(&self) -> Vec<String> {
        self.editor.open_projects()
    }
}

#[cfg(target_arch = "wasm32")]
mod js {
    use std::collections::HashMap;

    use catchlight_project::{BlobHash, Change, Record, Revision, Snapshot};
    use wasm_bindgen::prelude::*;

    use crate::CatchlightEditor;

    fn js(e: impl std::fmt::Display) -> JsValue {
        JsValue::from_str(&e.to_string())
    }

    fn text(value: &JsValue, what: &str) -> Result<String, JsValue> {
        value
            .as_string()
            .ok_or_else(|| JsValue::from_str(&format!("{what} is a string")))
    }

    fn bytes(value: JsValue, what: &str) -> Result<Vec<u8>, JsValue> {
        let bytes: js_sys::Uint8Array = value
            .dyn_into()
            .map_err(|_| JsValue::from_str(&format!("{what} is a Uint8Array")))?;
        Ok(bytes.to_vec())
    }

    fn snapshot(revision: f64, records: &js_sys::Array) -> Result<Snapshot, JsValue> {
        let records = records
            .iter()
            .map(|entry| {
                let entry: js_sys::Array = entry.dyn_into().map_err(|_| {
                    JsValue::from_str("a record is a [collection, key, Uint8Array] triple")
                })?;
                Ok(Record {
                    collection: text(&entry.get(0), "a record's collection")?,
                    key: text(&entry.get(1), "a record's key")?,
                    value: bytes(entry.get(2), "a record's value")?,
                })
            })
            .collect::<Result<_, JsValue>>()?;
        Ok(Snapshot {
            revision: Revision(revision as u64),
            records,
        })
    }

    #[wasm_bindgen]
    impl CatchlightEditor {
        /// JSON of the `Query[]` to read from a store to open its Project.
        #[wasm_bindgen(js_name = projectQueries)]
        pub fn project_queries(&self) -> String {
            Self::project_queries_json()
        }

        /// The blobs to read as well, by hash, given what the queries
        /// answered.
        #[wasm_bindgen(js_name = projectBlobs)]
        pub fn project_blobs(
            &self,
            revision: f64,
            #[wasm_bindgen(unchecked_param_type = "Array<[string, string, Uint8Array]>")]
            records: js_sys::Array,
        ) -> Result<Vec<String>, JsValue> {
            let snapshot = snapshot(revision, &records)?;
            let blobs = catchlight_editor_server::Editor::project_blobs(&snapshot).map_err(js)?;
            Ok(blobs.iter().map(ToString::to_string).collect())
        }

        /// Opens the Project read from the store under `key` and returns
        /// its first session. `elsewhere` says the store could only be
        /// opened to read, and who writes it if that is known.
        #[wasm_bindgen(js_name = openProject)]
        pub fn open_project(
            &self,
            key: &str,
            revision: f64,
            #[wasm_bindgen(unchecked_param_type = "Array<[string, string, Uint8Array]>")]
            records: js_sys::Array,
            #[wasm_bindgen(unchecked_param_type = "Array<[string, Uint8Array]>")]
            blobs: js_sys::Array,
            elsewhere: Option<String>,
        ) -> Result<f64, JsValue> {
            let snapshot = snapshot(revision, &records)?;
            let mut held = HashMap::new();
            for entry in blobs.iter() {
                let entry: js_sys::Array = entry
                    .dyn_into()
                    .map_err(|_| JsValue::from_str("a blob is a [hash, Uint8Array] pair"))?;
                let hash: BlobHash = text(&entry.get(0), "a blob's hash")?.parse().map_err(js)?;
                held.insert(hash, bytes(entry.get(1), "a blob's bytes")?);
            }
            self.open_project_from(key, snapshot, &held, elsewhere)
                .map(|session| session as f64)
                .map_err(js)
        }

        /// What the Project under `key` must have written to be saved:
        /// the blobs first, then the changes in one commit at `expected`,
        /// where a change with no bytes deletes its record. Nothing when
        /// its store has everything, or while a plan is out.
        #[wasm_bindgen(
            js_name = projectPlan,
            unchecked_return_type = "{ expected: number; blobs: Array<[string, Uint8Array]>; changes: Array<[string, string, Uint8Array | null]> } | undefined"
        )]
        pub fn project_plan(&self, key: &str) -> Result<JsValue, JsValue> {
            let Some(plan) = self.project_plan_of(key).map_err(js)? else {
                return Ok(JsValue::UNDEFINED);
            };
            let blobs = js_sys::Array::new();
            for (hash, held) in &plan.blobs {
                let pair = js_sys::Array::new();
                pair.push(&JsValue::from_str(&hash.to_string()));
                pair.push(&js_sys::Uint8Array::from(&held[..]));
                blobs.push(&pair);
            }
            let changes = js_sys::Array::new();
            for change in &plan.changes {
                let triple = js_sys::Array::new();
                match change {
                    Change::Put(record) => {
                        triple.push(&JsValue::from_str(&record.collection));
                        triple.push(&JsValue::from_str(&record.key));
                        triple.push(&js_sys::Uint8Array::from(record.value.as_slice()));
                    }
                    Change::Delete { collection, key } => {
                        triple.push(&JsValue::from_str(collection));
                        triple.push(&JsValue::from_str(key));
                        triple.push(&JsValue::NULL);
                    }
                }
                changes.push(&triple);
            }
            let out = js_sys::Object::new();
            js_sys::Reflect::set(&out, &"expected".into(), &(plan.expected as f64).into())?;
            js_sys::Reflect::set(&out, &"blobs".into(), &blobs)?;
            js_sys::Reflect::set(&out, &"changes".into(), &changes)?;
            Ok(out.into())
        }
    }
}
