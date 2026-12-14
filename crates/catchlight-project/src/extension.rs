//! Project-only extensions on one model. Each has a small, discoverable
//! header and named rows. Large rows stay in the store until read.
//! The model file and its own extension registry never see these records.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use catchlight_core::ExtensionKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Files, ProjectError, ProjectStore};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionInfo {
    pub key: ExtensionKey,
    pub schema_version: NonZeroU32,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectExtension {
    pub info: ExtensionInfo,
    pub rows: Files,
}

impl ProjectExtension {
    #[must_use]
    pub fn new(key: ExtensionKey, schema_version: NonZeroU32) -> Self {
        Self {
            info: ExtensionInfo {
                key,
                schema_version,
                metadata: BTreeMap::new(),
            },
            rows: Files::default(),
        }
    }
}

const ROOT: &str = "extensions/";
const INFO: &str = "metadata.json";

#[must_use]
pub fn prefix(key: &ExtensionKey) -> String {
    // A model extension key can contain slashes, but never a percent sign.
    format!("{ROOT}{}/", key.as_str().replace('/', "%2F"))
}

impl Files {
    /// Discover schemas without loading any extension rows.
    pub fn extensions(&self, store: &dyn ProjectStore) -> Result<Vec<ExtensionInfo>, ProjectError> {
        self.names()
            .filter_map(|name| {
                let (segment, tail) = name.strip_prefix(ROOT)?.split_once('/')?;
                (tail == INFO).then(|| {
                    let key = ExtensionKey::new(segment.replace("%2F", "/"))
                        .map_err(|e| ProjectError::Extension(e.to_string()))?;
                    self.extension_info(&key, store)?.ok_or_else(|| {
                        ProjectError::Extension(format!("noncanonical extension path {name}"))
                    })
                })
            })
            .collect()
    }

    pub fn extension_info(
        &self,
        key: &ExtensionKey,
        store: &dyn ProjectStore,
    ) -> Result<Option<ExtensionInfo>, ProjectError> {
        let Some(file) = self.get(&format!("{}{INFO}", prefix(key))) else {
            return Ok(None);
        };
        let info: ExtensionInfo = serde_json::from_slice(&file.bytes(store)?)
            .map_err(|e| ProjectError::Extension(format!("{key}: {e}")))?;
        if info.key != *key {
            return Err(ProjectError::Extension(format!(
                "expected {key}, found {}",
                info.key
            )));
        }
        Ok(Some(info))
    }

    pub fn extension(
        &self,
        key: &ExtensionKey,
        store: &dyn ProjectStore,
    ) -> Result<Option<ProjectExtension>, ProjectError> {
        let Some(info) = self.extension_info(key, store)? else {
            return Ok(None);
        };
        let rows = format!("{}rows/", prefix(key));
        let entries = self
            .iter()
            .filter_map(|(path, file)| Some((path.strip_prefix(&rows)?.to_owned(), file.clone())))
            .collect();
        Ok(Some(ProjectExtension {
            info,
            rows: Self::from_map(entries),
        }))
    }

    /// Replace one complete namespace. Rows still stored by hash must
    /// belong to the same store, as for other project files.
    pub fn put_extension(&mut self, extension: &ProjectExtension) -> Result<(), ProjectError> {
        let bytes =
            serde_json::to_vec(&extension.info).map_err(|e| ProjectError::Encode(e.to_string()))?;
        let root = prefix(&extension.info.key);
        let mut next = self.clone();
        next.remove_extension(&extension.info.key);
        next.put(format!("{root}{INFO}"), bytes)?;
        for (name, row) in extension.rows.iter() {
            next.insert_file(format!("{root}rows/{name}"), row.clone())?;
        }
        *self = next;
        Ok(())
    }

    pub fn remove_extension(&mut self, key: &ExtensionKey) {
        self.remove_prefix(&prefix(key));
    }

    /// Each successful step changes the metadata and rows from the given
    /// version to its successor. Commit only after every step succeeds.
    /// An absent extension or an already current one returns false.
    pub fn migrate_extension(
        &mut self,
        key: &ExtensionKey,
        store: &dyn ProjectStore,
        target: NonZeroU32,
        mut step: impl FnMut(
            NonZeroU32,
            &mut BTreeMap<String, Value>,
            &mut Self,
        ) -> Result<(), ProjectError>,
    ) -> Result<bool, ProjectError> {
        let Some(mut extension) = self.extension(key, store)? else {
            return Ok(false);
        };
        let info = &mut extension.info;
        if info.schema_version > target {
            return Err(ProjectError::Extension(format!(
                "{key} has schema {}, newer than {target}",
                info.schema_version
            )));
        }
        if info.schema_version == target {
            return Ok(false);
        }
        while info.schema_version < target {
            step(info.schema_version, &mut info.metadata, &mut extension.rows)?;
            info.schema_version = info.schema_version.saturating_add(1);
        }
        self.put_extension(&extension)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Contents, File, MemoryStore, Project};
    use catchlight_core::Model;

    #[test]
    fn schema_changes_are_atomic_and_other_extensions_stay_lazy() {
        let store = MemoryStore::new();
        let mut data = Contents::of("one", Model::new());
        let model = data.models.values_mut().next().unwrap();
        let key = ExtensionKey::new("studio.paint").unwrap();
        let other = ExtensionKey::new("studio.paint/nested").unwrap();
        for id in [&key, &other] {
            let mut ext = ProjectExtension::new(id.clone(), NonZeroU32::MIN);
            ext.info
                .metadata
                .insert("label".into(), Value::from("test"));
            ext.rows.put("paint/front", vec![7; 1 << 18]).unwrap();
            model.files.put_extension(&ext).unwrap();
        }
        let original = model.model.to_clm_bytes().unwrap();
        Project::create(&store, &data).unwrap();
        let (mut project, mut data) = Project::open(&store).unwrap();
        let files = &mut data.models.values_mut().next().unwrap().files;
        let v3 = NonZeroU32::new(3).unwrap();
        let before = files.clone();
        assert!(
            files
                .migrate_extension(&key, &store, v3, |from, _, rows| {
                    rows.remove("paint/front");
                    if from.get() == 2 {
                        return Err(ProjectError::Extension("stop".into()));
                    }
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(*files, before);
        assert!(
            files
                .migrate_extension(&key, &store, v3, |from, meta, rows| {
                    rows.put(format!("changes/{from}"), vec![1])?;
                    meta.insert("from".into(), Value::from(from.get()));
                    Ok(())
                })
                .unwrap()
        );
        assert!(
            files
                .migrate_extension(&key, &store, NonZeroU32::MIN, |_, _, _| Ok(()))
                .is_err()
        );
        project.save(&store, &data).unwrap();
        let (_, data) = Project::open(&store).unwrap();
        let model = data.models.values().next().unwrap();
        let files = &model.files;
        assert_eq!(files.extensions(&store).unwrap().len(), 2);
        let changed = files.extension(&key, &store).unwrap().unwrap();
        assert_eq!(changed.info.schema_version, v3);
        assert_eq!(changed.info.metadata["from"], 2);
        assert_eq!(
            changed.rows.names().collect::<Vec<_>>(),
            ["changes/1", "changes/2", "paint/front"]
        );
        let other = files.extension(&other, &store).unwrap().unwrap();
        assert_eq!(other.info.schema_version, NonZeroU32::MIN);
        assert_eq!(other.rows.len(), 1);
        assert!(matches!(
            other.rows.get("paint/front"),
            Some(File::Stored { .. })
        ));
        assert_eq!(original, model.model.to_clm_bytes().unwrap());
    }
}
