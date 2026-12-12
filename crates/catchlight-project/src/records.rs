//! A model as the records and blobs a Project keeps it in.
//!
//! One record per node, parameter, binding, texture and extension, so a
//! save writes only what an edit touched; what gives them their order is a
//! record of its own. Texture, extension and unrecognised-section bytes are
//! blobs. Values are CBOR of the `.clm` structure's own types.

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

use crate::project::ProjectError;
use crate::store::{BlobHash, Query};

/// Raised when a record changes in a way an older catchlight would misread.
pub const FORMAT: u32 = 1;

const META: &str = "meta";
const FORMAT_KEY: &str = "format";
const MODEL: &str = "model";
const ORDER: &str = "order";
const WELDS: &str = "welds";
const SECTIONS: &str = "sections";
const NODES: &str = "model.node";
const PARAMS: &str = "model.param";
const BINDINGS: &str = "model.binding";
const TEXTURES: &str = "model.texture";
const EXTENSIONS: &str = "model.extension";

/// Collection, then key.
pub type RecordKey = (String, String);
pub type Records = BTreeMap<RecordKey, Vec<u8>>;
pub type Blobs = BTreeMap<BlobHash, Arc<[u8]>>;

/// Everything read when a Project is opened.
pub fn queries() -> Vec<Query> {
    [META, MODEL, NODES, PARAMS, BINDINGS, TEXTURES, EXTENSIONS]
        .into_iter()
        .map(Query::all)
        .collect()
}

#[derive(Serialize, Deserialize)]
struct Meta {
    format: u32,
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

/// The hash of each texture last saved, so its bytes are hashed once: a
/// texture's bytes never change under its Id, and holding them here keeps
/// their address from being reused by other bytes.
#[derive(Debug, Default)]
pub struct TextureHashes(HashMap<TexId, (Arc<[u8]>, BlobHash)>);

impl TextureHashes {
    fn of(&mut self, id: &TexId, data: &Arc<[u8]>) -> BlobHash {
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

/// The records `model` is kept as, and every blob they name.
pub fn of_model(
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
    records.insert(at(META, FORMAT_KEY), encode(&Meta { format: FORMAT })?);

    let mut order = Order {
        nodes: Vec::with_capacity(doc.nodes.len()),
        params: Vec::with_capacity(doc.params.len()),
        bindings: Vec::with_capacity(doc.bindings.len()),
        textures: model.texture_ids().to_vec(),
    };
    for node in &doc.nodes {
        records.insert(at(NODES, node.id.as_str()), encode(node)?);
        order.nodes.push(node.id.clone());
    }
    for param in &doc.params {
        records.insert(at(PARAMS, param.id.as_str()), encode(param)?);
        order.params.push(param.id.clone());
    }
    for binding in &doc.bindings {
        let key = binding_key(binding);
        records.insert(at(BINDINGS, key.clone()), encode(binding)?);
        order.bindings.push(key);
    }
    records.insert(at(MODEL, WELDS), encode(&doc.welds)?);

    hashes.0.retain(|id, _| model.texture(id).is_some());
    for id in model.texture_ids() {
        let Some(texture) = model.texture(id) else {
            continue;
        };
        let record = TextureRecord {
            encoding: texture.encoding,
            alpha: texture.alpha,
            blob: keep(Arc::clone(&texture.data), hashes.of(id, &texture.data)),
        };
        records.insert(at(TEXTURES, id.as_str()), encode(&record)?);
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
        records.insert(at(EXTENSIONS, key.as_str()), encode(&record)?);
    }

    let sections: Vec<SectionRecord> = model
        .unknown_sections()
        .iter()
        .map(|section| SectionRecord {
            kind: section.kind,
            blob: keep(Arc::clone(&section.data), BlobHash::of(&section.data)),
        })
        .collect();
    records.insert(at(MODEL, SECTIONS), encode(&sections)?);
    records.insert(at(MODEL, ORDER), encode(&order)?);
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

/// Every blob `records` name, which [`to_model`] needs the bytes of.
pub fn blobs_named(records: &Records) -> Result<Vec<BlobHash>, ProjectError> {
    let mut named = Vec::new();
    for (key, bytes) in records {
        match key.0.as_str() {
            TEXTURES => named.push(decode::<TextureRecord>(key, bytes)?.blob),
            EXTENSIONS => named.extend(decode::<ExtensionRecord>(key, bytes)?.blob),
            MODEL if key.1 == SECTIONS => named.extend(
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

pub fn to_model(
    records: &Records,
    blobs: &HashMap<BlobHash, Vec<u8>>,
) -> Result<Model, ProjectError> {
    let one = |collection: &str, key: &str| {
        let key = at(collection, key);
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
    for id in &order.nodes {
        doc.nodes.push(get::<ClmNode>(one(NODES, id.as_str())?)?);
    }
    for id in &order.params {
        doc.params.push(get::<ClmParam>(one(PARAMS, id.as_str())?)?);
    }
    for key in &order.bindings {
        doc.bindings.push(get::<ClmBinding>(one(BINDINGS, key)?)?);
    }
    let mut textures = Vec::with_capacity(order.textures.len());
    for id in &order.textures {
        let record: TextureRecord = get(one(TEXTURES, id.as_str())?)?;
        textures.push(ClmTexture {
            id: id.clone(),
            encoding: record.encoding,
            alpha: record.alpha,
            data: blob(record.blob)?.clone(),
        });
    }
    let mut extensions = Vec::new();
    for (key, bytes) in records.range(at(EXTENSIONS, "")..) {
        if key.0 != EXTENSIONS {
            break;
        }
        let record: ExtensionRecord = decode(key, bytes)?;
        let id = ExtensionKey::new(key.1.clone()).map_err(|e| ProjectError::BadRecord {
            collection: key.0.clone(),
            key: key.1.clone(),
            why: e.to_string(),
        })?;
        if let Some(hash) = record.blob {
            extensions.push(ClmExtensionBlob {
                key: id.clone(),
                data: blob(hash)?.clone(),
            });
        }
        doc.extensions.insert(id, record.value);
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
