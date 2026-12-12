//! What a Project holds, as the records and blobs it is kept in.
//!
//! A Project holds any number of models, each under an Id of its own that
//! starts the key of every record of it: `<model>/<item>`. A model is one
//! record per node, parameter, binding, texture and extension, so a save
//! writes only what an edit touched; what gives them their order is a
//! record of its own. Texture, extension and unrecognised-section bytes are
//! blobs. Values are CBOR of the `.clm` structure's own types.
//!
//! A model's files are one record each: their bytes when small, else the
//! blob holding them, which opening the Project does not need to read.
//!
//! Nothing here assumes models are all a Project holds: another kind of
//! thing takes collections of its own and names models by their Id.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use catchlight_core::Model;
use catchlight_core::formats::clm::{
    ClmBinding, ClmBindingValues, ClmExtension, ClmExtensionBlob, ClmFile, ClmNode, ClmParam,
    ClmStructure, ClmTexture, ClmUnknownSection, ClmWeld, TextureAlpha, TextureEncoding,
};
use catchlight_core::id::{ExtensionKey, NodeId, ParamId, TexId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::files::{File, Files};
use crate::project::ProjectError;
use crate::store::{BlobHash, Query};

/// Raised when a record changes in a way an older catchlight would misread.
pub const FORMAT: u32 = 1;

const META: &str = "meta";
const FORMAT_KEY: &str = "format";
/// One record per model, under its Id: what the Project knows of the model
/// that the model does not say itself.
const MODELS: &str = "models";
const MODEL: &str = "model";
const ORDER: &str = "order";
const WELDS: &str = "welds";
const SECTIONS: &str = "sections";
const NODES: &str = "model.node";
const PARAMS: &str = "model.param";
const BINDINGS: &str = "model.binding";
const TEXTURES: &str = "model.texture";
const EXTENSIONS: &str = "model.extension";
const FILES: &str = "model.file";
/// A file larger than this is kept as a blob.
const INLINE_FILE_BYTES: usize = 16 * 1024;

/// Collection, then key.
pub type RecordKey = (String, String);
pub type Records = BTreeMap<RecordKey, Vec<u8>>;
pub type Blobs = BTreeMap<BlobHash, Arc<[u8]>>;

/// Everything read when a Project is opened.
pub fn queries() -> Vec<Query> {
    [
        META, MODELS, MODEL, NODES, PARAMS, BINDINGS, TEXTURES, EXTENSIONS, FILES,
    ]
    .into_iter()
    .map(Query::all)
    .collect()
}

#[derive(Serialize, Deserialize)]
struct Meta {
    format: u32,
}

/// Names a model within its Project, and never changes while the model is
/// in it. Letters, digits, `-` and `_`: an Id starts record keys, where `/`
/// ends it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModelId(String);

impl ModelId {
    pub fn new(id: impl Into<String>) -> Result<Self, ProjectError> {
        let id = id.into();
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if id.is_empty() || !id.chars().all(fits) {
            return Err(ProjectError::BadModelId(id));
        }
        Ok(Self(id))
    }

    /// For an Id made here, of characters known to fit.
    pub(crate) const fn unchecked(id: String) -> Self {
        Self(id)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The key of this model's record `item`.
    fn key(&self, item: &str) -> String {
        format!("{}/{item}", self.0)
    }
}

impl std::fmt::Display for ModelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Serialize, Deserialize)]
struct ModelEntry {
    name: String,
}

/// What the per-item collections cannot say: the order of their items.
#[derive(Serialize, Deserialize)]
struct Order {
    /// Topological; sibling order is draw order at equal z.
    nodes: Vec<NodeId>,
    params: Vec<ParamId>,
    /// Keys of the binding collection.
    bindings: Vec<String>,
    textures: Vec<TexId>,
}

#[derive(Serialize, Deserialize)]
struct TextureRecord {
    encoding: TextureEncoding,
    alpha: TextureAlpha,
    blob: BlobHash,
}

#[derive(Serialize, Deserialize)]
struct ExtensionRecord {
    value: ClmExtension,
    /// The bytes behind the value's marker, when it has one.
    blob: Option<BlobHash>,
}

#[derive(Serialize, Deserialize)]
struct SectionRecord {
    kind: u32,
    blob: BlobHash,
}

/// A CBOR byte string, or a map naming a blob.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum FileRecord {
    Inline(serde_bytes::ByteBuf),
    Blob { hash: BlobHash, len: u64 },
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, ProjectError> {
    let mut bytes = Vec::new();
    ciborium::into_writer(value, &mut bytes).map_err(|e| ProjectError::Encode(e.to_string()))?;
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(key: &RecordKey, bytes: &[u8]) -> Result<T, ProjectError> {
    ciborium::from_reader(bytes).map_err(|e| ProjectError::BadRecord {
        collection: key.0.clone(),
        key: key.1.clone(),
        why: e.to_string(),
    })
}

fn at(collection: &str, key: impl Into<String>) -> RecordKey {
    (collection.to_string(), key.into())
}

/// A binding is one per node, target and driving params.
fn binding_key(binding: &ClmBinding) -> String {
    let target = match &binding.values {
        ClmBindingValues::Deform(_) => "deform",
        ClmBindingValues::ZOrder(_) => "z_order",
        ClmBindingValues::TransformTX(_) => "transform_tx",
        ClmBindingValues::TransformTY(_) => "transform_ty",
        ClmBindingValues::TransformTZ(_) => "transform_tz",
        ClmBindingValues::TransformSX(_) => "transform_sx",
        ClmBindingValues::TransformSY(_) => "transform_sy",
        ClmBindingValues::TransformRX(_) => "transform_rx",
        ClmBindingValues::TransformRY(_) => "transform_ry",
        ClmBindingValues::TransformRZ(_) => "transform_rz",
        ClmBindingValues::Opacity(_) => "opacity",
        ClmBindingValues::TintR(_) => "tint_r",
        ClmBindingValues::TintG(_) => "tint_g",
        ClmBindingValues::TintB(_) => "tint_b",
        ClmBindingValues::ScreenTintR(_) => "screen_tint_r",
        ClmBindingValues::ScreenTintG(_) => "screen_tint_g",
        ClmBindingValues::ScreenTintB(_) => "screen_tint_b",
    };
    let mut parts = vec![binding.node.as_str(), target];
    parts.extend(binding.params.iter().map(ParamId::as_str));
    // A JSON array, so no Id can run into its neighbour.
    serde_json::Value::from(parts).to_string()
}

/// The hash of each texture or large file last saved, so its bytes are
/// hashed once: holding the bytes here keeps their address from being
/// reused by other bytes while the hash is remembered for it.
#[derive(Debug)]
pub struct Hashes<K>(HashMap<K, (Arc<[u8]>, BlobHash)>);

impl<K> Default for Hashes<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: std::hash::Hash + Eq + Clone> Hashes<K> {
    fn of(&mut self, id: &K, data: &Arc<[u8]>) -> BlobHash {
        match self.0.get(id) {
            Some((held, hash)) if Arc::ptr_eq(held, data) => *hash,
            _ => {
                let hash = BlobHash::of(data);
                self.0.insert(id.clone(), (Arc::clone(data), hash));
                hash
            }
        }
    }
}

pub type TextureHashes = Hashes<TexId>;
pub type FileHashes = Hashes<String>;

/// The record every Project has, whatever it holds.
pub fn meta() -> Result<(RecordKey, Vec<u8>), ProjectError> {
    Ok((at(META, FORMAT_KEY), encode(&Meta { format: FORMAT })?))
}

/// The models `records` hold.
pub fn model_ids(records: &Records) -> Result<Vec<ModelId>, ProjectError> {
    records
        .range(at(MODELS, "")..)
        .take_while(|(key, _)| key.0 == MODELS)
        .map(|(key, _)| ModelId::new(key.1.clone()))
        .collect()
}

/// Whether `key` is a record of the model `id`.
pub fn is_of_model(key: &RecordKey, id: &ModelId) -> bool {
    match key.0.as_str() {
        MODELS => key.1 == id.as_str(),
        MODEL | NODES | PARAMS | BINDINGS | TEXTURES | EXTENSIONS | FILES => key
            .1
            .strip_prefix(id.as_str())
            .is_some_and(|rest| rest.starts_with('/')),
        _ => false,
    }
}

/// Whether `key` is a record of one of the files of the model `id`.
pub fn is_file_of_model(key: &RecordKey, id: &ModelId) -> bool {
    key.0 == FILES && is_of_model(key, id)
}

/// The records the files of the model `id` are kept as, and the blobs
/// they name that are held here.
pub fn of_files(
    id: &ModelId,
    files: &Files,
    hashes: &mut FileHashes,
) -> Result<(Records, Blobs), ProjectError> {
    let mut records = Records::new();
    let mut blobs = Blobs::new();
    hashes.0.retain(|name, _| files.get(name).is_some());
    for (name, file) in files.iter() {
        let record = match file {
            File::Held(bytes) if bytes.len() <= INLINE_FILE_BYTES => {
                FileRecord::Inline(serde_bytes::ByteBuf::from(bytes.to_vec()))
            }
            File::Held(bytes) => {
                let hash = hashes.of(&name.to_string(), bytes);
                blobs.insert(hash, Arc::clone(bytes));
                FileRecord::Blob {
                    hash,
                    len: bytes.len() as u64,
                }
            }
            File::Stored { hash, len } => FileRecord::Blob {
                hash: *hash,
                len: *len,
            },
        };
        records.insert(at(FILES, id.key(name)), encode(&record)?);
    }
    Ok((records, blobs))
}

/// The records the model `id` is kept as, and every blob they name. Its
/// files are not among them.
pub fn of_model(
    id: &ModelId,
    name: &str,
    model: &Model,
    hashes: &mut TextureHashes,
) -> Result<(Records, Blobs), ProjectError> {
    let doc = model.to_clm_structure()?;
    let mut records = Records::new();
    let mut blobs = Blobs::new();
    let mut keep = |bytes: Arc<[u8]>, hash: BlobHash| {
        blobs.insert(hash, bytes);
        hash
    };
    let entry = ModelEntry {
        name: name.to_string(),
    };
    records.insert(at(MODELS, id.as_str()), encode(&entry)?);

    let mut order = Order {
        nodes: Vec::with_capacity(doc.nodes.len()),
        params: Vec::with_capacity(doc.params.len()),
        bindings: Vec::with_capacity(doc.bindings.len()),
        textures: model.texture_ids().to_vec(),
    };
    for node in &doc.nodes {
        records.insert(at(NODES, id.key(node.id.as_str())), encode(node)?);
        order.nodes.push(node.id.clone());
    }
    for param in &doc.params {
        records.insert(at(PARAMS, id.key(param.id.as_str())), encode(param)?);
        order.params.push(param.id.clone());
    }
    for binding in &doc.bindings {
        let key = binding_key(binding);
        records.insert(at(BINDINGS, id.key(&key)), encode(binding)?);
        order.bindings.push(key);
    }
    records.insert(at(MODEL, id.key(WELDS)), encode(&doc.welds)?);

    hashes.0.retain(|id, _| model.texture(id).is_some());
    for texture_id in model.texture_ids() {
        let Some(texture) = model.texture(texture_id) else {
            continue;
        };
        let record = TextureRecord {
            encoding: texture.encoding,
            alpha: texture.alpha,
            blob: keep(
                Arc::clone(&texture.data),
                hashes.of(texture_id, &texture.data),
            ),
        };
        records.insert(at(TEXTURES, id.key(texture_id.as_str())), encode(&record)?);
    }

    let mut payloads: HashMap<ExtensionKey, Vec<u8>> = model
        .extension_blobs()
        .into_iter()
        .map(|blob| (blob.key, blob.data))
        .collect();
    for (key, value) in &doc.extensions {
        let blob = payloads.remove(key).map(|data| {
            let hash = BlobHash::of(&data);
            keep(data.into(), hash)
        });
        let record = ExtensionRecord {
            value: value.clone(),
            blob,
        };
        records.insert(at(EXTENSIONS, id.key(key.as_str())), encode(&record)?);
    }

    let sections: Vec<SectionRecord> = model
        .unknown_sections()
        .iter()
        .map(|section| SectionRecord {
            kind: section.kind,
            blob: keep(Arc::clone(&section.data), BlobHash::of(&section.data)),
        })
        .collect();
    records.insert(at(MODEL, id.key(SECTIONS)), encode(&sections)?);
    records.insert(at(MODEL, id.key(ORDER)), encode(&order)?);
    Ok((records, blobs))
}

/// The format `records` were written in, or `None` for no Project at all.
pub fn format(records: &Records) -> Result<Option<u32>, ProjectError> {
    let key = at(META, FORMAT_KEY);
    records
        .get(&key)
        .map(|bytes| decode::<Meta>(&key, bytes).map(|meta| meta.format))
        .transpose()
}

/// Every blob `records` name.
pub fn blobs_named(records: &Records) -> Result<Vec<BlobHash>, ProjectError> {
    let mut named = model_blobs(records)?;
    named.extend(file_blobs(records)?);
    named.sort();
    named.dedup();
    Ok(named)
}

/// The blobs [`to_models`] needs the bytes of.
pub fn model_blobs(records: &Records) -> Result<Vec<BlobHash>, ProjectError> {
    let mut named = Vec::new();
    for (key, bytes) in records {
        match key.0.as_str() {
            TEXTURES => named.push(decode::<TextureRecord>(key, bytes)?.blob),
            EXTENSIONS => named.extend(decode::<ExtensionRecord>(key, bytes)?.blob),
            MODEL if key.1.ends_with(&format!("/{SECTIONS}")) => named.extend(
                decode::<Vec<SectionRecord>>(key, bytes)?
                    .iter()
                    .map(|section| section.blob),
            ),
            _ => {}
        }
    }
    named.sort();
    named.dedup();
    Ok(named)
}

/// The blobs files are kept in.
pub fn file_blobs(records: &Records) -> Result<Vec<BlobHash>, ProjectError> {
    let mut named = Vec::new();
    for (key, bytes) in records.range(at(FILES, "")..) {
        if key.0 != FILES {
            break;
        }
        if let FileRecord::Blob { hash, .. } = decode(key, bytes)? {
            named.push(hash);
        }
    }
    named.sort();
    named.dedup();
    Ok(named)
}

/// The files of the model `id`: held when inline or among `blobs`.
pub fn to_files(
    id: &ModelId,
    records: &Records,
    blobs: &HashMap<BlobHash, Vec<u8>>,
) -> Result<Files, ProjectError> {
    let prefix = id.key("");
    let mut files = BTreeMap::new();
    for (key, bytes) in records.range(at(FILES, prefix.clone())..) {
        let Some(name) = key.1.strip_prefix(&prefix).filter(|_| key.0 == FILES) else {
            break;
        };
        let file = match decode(key, bytes)? {
            FileRecord::Inline(bytes) => File::Held(bytes.into_vec().into()),
            FileRecord::Blob { hash, len } => match blobs.get(&hash) {
                Some(bytes) => File::Held(bytes.as_slice().into()),
                None => File::Stored { hash, len },
            },
        };
        files.insert(name.to_string(), file);
    }
    Ok(Files::from_map(files))
}

/// Every model `records` hold, with its name and files.
pub fn to_models(
    records: &Records,
    blobs: &HashMap<BlobHash, Vec<u8>>,
) -> Result<Vec<(ModelId, String, Model, Files)>, ProjectError> {
    let mut models = Vec::new();
    for (key, bytes) in records.range(at(MODELS, "")..) {
        if key.0 != MODELS {
            break;
        }
        let id = ModelId::new(key.1.clone())?;
        let entry: ModelEntry = decode(key, bytes)?;
        let model = to_model(&id, records, blobs)?;
        let files = to_files(&id, records, blobs)?;
        models.push((id, entry.name, model, files));
    }
    Ok(models)
}

fn to_model(
    id: &ModelId,
    records: &Records,
    blobs: &HashMap<BlobHash, Vec<u8>>,
) -> Result<Model, ProjectError> {
    let one = |collection: &str, item: &str| {
        let key = at(collection, id.key(item));
        match records.get(&key) {
            Some(bytes) => Ok((key, bytes)),
            None => Err(ProjectError::MissingRecord {
                collection: key.0,
                key: key.1,
            }),
        }
    };
    fn get<T: DeserializeOwned>(found: (RecordKey, &Vec<u8>)) -> Result<T, ProjectError> {
        decode(&found.0, found.1)
    }
    let blob = |hash: BlobHash| {
        blobs
            .get(&hash)
            .ok_or(ProjectError::Store(crate::StoreError::MissingBlob(hash)))
    };

    let order: Order = get(one(MODEL, ORDER)?)?;
    let mut doc = ClmStructure {
        welds: get::<Vec<ClmWeld>>(one(MODEL, WELDS)?)?,
        ..ClmStructure::default()
    };
    for node in &order.nodes {
        doc.nodes.push(get::<ClmNode>(one(NODES, node.as_str())?)?);
    }
    for param in &order.params {
        doc.params
            .push(get::<ClmParam>(one(PARAMS, param.as_str())?)?);
    }
    for key in &order.bindings {
        doc.bindings.push(get::<ClmBinding>(one(BINDINGS, key)?)?);
    }
    let mut textures = Vec::with_capacity(order.textures.len());
    for texture in &order.textures {
        let record: TextureRecord = get(one(TEXTURES, texture.as_str())?)?;
        textures.push(ClmTexture {
            id: texture.clone(),
            encoding: record.encoding,
            alpha: record.alpha,
            data: blob(record.blob)?.clone(),
        });
    }
    let mut extensions = Vec::new();
    let prefix = id.key("");
    for (key, bytes) in records.range(at(EXTENSIONS, prefix.clone())..) {
        let Some(extension) = key.1.strip_prefix(&prefix).filter(|_| key.0 == EXTENSIONS) else {
            break;
        };
        let record: ExtensionRecord = decode(key, bytes)?;
        let extension = ExtensionKey::new(extension).map_err(|e| ProjectError::BadRecord {
            collection: key.0.clone(),
            key: key.1.clone(),
            why: e.to_string(),
        })?;
        if let Some(hash) = record.blob {
            extensions.push(ClmExtensionBlob {
                key: extension.clone(),
                data: blob(hash)?.clone(),
            });
        }
        doc.extensions.insert(extension, record.value);
    }
    let mut unknown_sections = Vec::new();
    for section in get::<Vec<SectionRecord>>(one(MODEL, SECTIONS)?)? {
        unknown_sections.push(ClmUnknownSection {
            kind: section.kind,
            data: blob(section.blob)?.as_slice().into(),
        });
    }
    Ok(Model::from_clm_file(&ClmFile {
        doc,
        textures,
        extensions,
        unknown_sections,
        migration_warnings: Vec::new(),
    })?)
}
