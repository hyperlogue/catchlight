//! `extension`: the vendor annotations a `.clm` carries, at the file level.
//!
//! Byte values live in the `Extensions` section behind a `{size, hash}` marker
//! so an editor does not resend them with every unrelated structure push.

use std::path::Path;

use catchlight_core::Model;
use catchlight_core::extension::{Extension, Payload, RawExtension, Unread, Warning, decode_as};
use catchlight_core::formats::clm::{ClmExtension, ClmFile, ClmPayload};
use catchlight_core::id::ExtensionKey;
use catchlight_extension_animations::Animations;

use crate::{Error, file};

#[derive(Debug)]
pub struct Listed {
    pub key: ExtensionKey,
    pub kind: &'static str,
    /// Present for a byte value or byte payload only.
    pub size: Option<u64>,
}

impl std::fmt::Display for Listed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.size {
            Some(size) => write!(f, "{}\t{}\t{size}", self.key, self.kind),
            None => write!(f, "{}\t{}", self.key, self.kind),
        }
    }
}

pub enum Got {
    Json(String),
    Bytes(Vec<u8>),
}

impl std::fmt::Debug for Got {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(text) => f.debug_tuple("Json").field(text).finish(),
            Self::Bytes(bytes) => f.debug_struct("Bytes").field("len", &bytes.len()).finish(),
        }
    }
}

pub fn list(path: &Path) -> Result<Vec<Listed>, Error> {
    let file = file::read(path)?;
    Ok(file
        .doc
        .extensions
        .iter()
        .map(|(key, value)| match value {
            ClmExtension::Json(_) => Listed {
                key: key.clone(),
                kind: "json",
                size: None,
            },
            ClmExtension::Bytes(marker) => Listed {
                key: key.clone(),
                kind: "bytes",
                size: Some(marker.size),
            },
            ClmExtension::Maintained { .. } => Listed {
                key: key.clone(),
                kind: "maintained",
                size: value.marker().map(|marker| marker.size),
            },
        })
        .collect())
}

/// A maintained extension this program has a type for prints as that type
/// decodes it, so its byte payload stays inspectable.
pub fn get(path: &Path, key: &str, out: Option<&Path>) -> Result<Got, Error> {
    if let Some(out) = out {
        file::check_output_path(path, out)?;
    }
    let key = ExtensionKey::new(key).map_err(|source| Error::BadId {
        value: key.to_string(),
        source,
    })?;
    let file = file::read(path)?;
    if key.as_str() == Animations::KEY
        && let Some(decoded) = typed::<Animations>(&file)
    {
        let clips = decoded.map_err(|why| Error::Unread {
            key: key.to_string(),
            why,
        })?;
        let text = serde_json::to_string(&clips.clips().collect::<Vec<_>>())
            .unwrap_or_else(|_| "<unrenderable>".to_string());
        if let Some(out) = out {
            file::write(out, text.as_bytes())?;
            return Ok(Got::Json(String::new()));
        }
        return Ok(Got::Json(text));
    }
    match lookup(&file, &key, path)? {
        ClmExtension::Json(value) => {
            if let Some(out) = out {
                let text = render_json(value);
                file::write(out, text.as_bytes())?;
                return Ok(Got::Json(String::new()));
            }
            Ok(Got::Json(render_json(value)))
        }
        ClmExtension::Maintained {
            version,
            refs,
            payload: ClmPayload::Json(value),
        } => {
            let text = render_json(&serde_json::json!({
                "version": version,
                "refs": refs,
                "payload": value,
            }));
            if let Some(out) = out {
                file::write(out, text.as_bytes())?;
                return Ok(Got::Json(String::new()));
            }
            Ok(Got::Json(text))
        }
        ClmExtension::Bytes(_) => {
            let data = write_blob(&file, &key, path, out)?;
            Ok(Got::Bytes(data))
        }
        ClmExtension::Maintained {
            version,
            refs,
            payload: ClmPayload::Bytes(marker),
        } => {
            write_blob(&file, &key, path, out)?;
            Ok(Got::Json(render_json(&serde_json::json!({
                "version": version,
                "refs": refs,
                "size": marker.size,
                "hash": marker.hash,
            }))))
        }
    }
}

/// Writes the bytes `file` keeps for `key` to `out`, which a byte value needs.
fn write_blob(
    file: &ClmFile,
    key: &ExtensionKey,
    path: &Path,
    out: Option<&Path>,
) -> Result<Vec<u8>, Error> {
    let out = out.ok_or_else(|| Error::BytesNeedAFile {
        key: key.to_string(),
    })?;
    let blob = file
        .extensions
        .iter()
        .find(|blob| blob.key == *key)
        .ok_or_else(|| Error::NoSuchId {
            path: path.to_path_buf(),
            kind: "extension payload",
            id: key.to_string(),
        })?;
    file::write(out, &blob.data)?;
    Ok(blob.data.clone())
}

/// The maintained extension `T` as `file` stores it, decoded the way a
/// model's typed read decodes it. `None` when the file has none, or a plain
/// value under the key.
pub fn typed<T: Extension>(file: &ClmFile) -> Option<Result<T, Unread>> {
    raw(file, T::KEY).map(decode_as::<T>)
}

/// The maintained extension `T` in `file`: the default when the file has
/// none. Data this build cannot read is refused.
pub fn for_read<T: Extension>(file: &ClmFile, path: &Path) -> Result<T, Error> {
    match typed::<T>(file) {
        Some(Ok(data)) => Ok(data),
        Some(Err(why)) => Err(Error::Unread {
            key: T::KEY.to_string(),
            why,
        }),
        None if file.doc.extensions.contains_key(T::KEY) => Err(Error::NotMaintained {
            path: path.to_path_buf(),
            key: T::KEY.to_string(),
        }),
        None => Ok(T::default()),
    }
}

/// The warnings `model` raises under `key`: unresolved references and the
/// extension's own check.
pub fn model_warnings(model: &Model, key: &str) -> Vec<Warning> {
    model
        .extension_warnings()
        .into_iter()
        .filter(|w| w.key.as_str() == key)
        .map(|w| w.warning)
        .collect()
}

/// The warnings the model in `file` raises under `key`: unresolved
/// references and the extension's own check. Loading decodes no texture.
pub fn warnings(file: &ClmFile, path: &Path, key: &str) -> Result<Vec<Warning>, Error> {
    let (model, _) = file::load(file, path)?;
    Ok(model_warnings(&model, key))
}

fn raw(file: &ClmFile, key: &str) -> Option<RawExtension> {
    let ClmExtension::Maintained {
        version,
        refs,
        payload,
    } = file.doc.extensions.get(key)?
    else {
        return None;
    };
    let payload = match payload {
        ClmPayload::Json(json) => Payload::Json(json.clone()),
        ClmPayload::Bytes(_) => Payload::Bytes(
            file.extensions
                .iter()
                .find(|blob| blob.key.as_str() == key)?
                .data
                .as_slice()
                .into(),
        ),
    };
    Some(RawExtension {
        version: *version,
        refs: refs.clone(),
        payload,
    })
}

fn render_json(value: &serde_json::Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "<unrenderable>".to_string())
}

fn lookup<'a>(
    file: &'a ClmFile,
    key: &ExtensionKey,
    path: &Path,
) -> Result<&'a ClmExtension, Error> {
    file.doc.extensions.get(key).ok_or_else(|| Error::NoSuchId {
        path: path.to_path_buf(),
        kind: "extension",
        id: key.to_string(),
    })
}
