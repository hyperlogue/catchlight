//! A job's layers as the See-through export the rig reads, and the checks
//! on layers the person gives.

use std::collections::BTreeMap;

use catchlight_auto_rig::expressions::{decode, small_enough};
use catchlight_auto_rig::grid::{Grid, Rgba8};
use catchlight_auto_rig::ops::pil;
use catchlight_auto_rig::{Export, SeeThrough, split};
use serde::Deserialize;

use super::record::Record;
use super::{
    CLOSED_EYES, CharacterJobs, DRAWING, GivenLayers, HEAD, HEAD_GRAPH, JobId, MOUTH_SHEET, bad,
};
use crate::EditorError;
use crate::see_through::refused;

#[derive(Deserialize)]
struct Info {
    frame_size: [usize; 2],
    parts: BTreeMap<String, InfoPart>,
}

#[derive(Deserialize)]
struct InfoPart {
    xyxy: [i64; 4],
    #[serde(rename = "depth_median")]
    _depth: f64,
}

fn read_info(bytes: &[u8]) -> Result<Info, EditorError> {
    let refused = |e: &dyn std::fmt::Display| bad(format!("not See-through's info: {e}"));
    SeeThrough::image_names(bytes).map_err(|e| refused(&e))?;
    serde_json::from_slice(bytes).map_err(|e| refused(&e))
}

/// Refuses an info that is not See-through's or is not on the canvas
/// `frame`, its height and width.
pub fn check_info(bytes: &[u8], frame: [usize; 2]) -> Result<(), EditorError> {
    let info = read_info(bytes)?;
    if info.frame_size != frame {
        let [h, w] = frame;
        let [given_h, given_w] = info.frame_size;
        return Err(bad(format!(
            "the info's canvas is {given_w}×{given_h}, but the layers' is {w}×{h}"
        )));
    }
    Ok(())
}

/// `tag`'s box in `info`.
pub fn info_box(info: &[u8], tag: &str) -> Result<Option<[i64; 4]>, EditorError> {
    Ok(read_info(info)?.parts.get(tag).map(|part| part.xyxy))
}

/// A layer the person gave as `key`, as the PNG to keep and its box: a
/// canvas-sized one is cut to what it draws, and one the size of `current`
/// stays there.
pub fn placed_layer(
    bytes: &[u8],
    key: &str,
    [h, w]: [usize; 2],
    current: Option<[i64; 4]>,
) -> Result<(Vec<u8>, [i64; 4]), EditorError> {
    let pixels = decode(bytes, key, small_enough, pil::decode_rgba).map_err(|e| refused(&e))?;
    let (given_h, given_w) = pixels.shape();
    if (given_h, given_w) == (h, w) {
        let window = pixels.bounds_where(|pixel| pixel[3] > 0);
        let window = window.ok_or_else(|| bad(format!("{key} draws nothing")))?;
        let png = pil::encode_png(&pixels.crop(window)).map_err(|e| refused(&e))?;
        let xyxy = [window.x0, window.y0, window.x1, window.y1].map(|v| v as i64);
        return Ok((png, xyxy));
    }
    let size = |[x0, y0, x1, y1]: [i64; 4]| (y1 - y0, x1 - x0);
    if let Some(at) = current
        && size(at) == (given_h as i64, given_w as i64)
    {
        return Ok((bytes.to_vec(), at));
    }
    let own = current.map_or_else(String::new, |at| {
        let (bh, bw) = size(at);
        format!(" or {bw}×{bh}, the size of the layer's own box")
    });
    Err(bad(format!(
        "{key} must be {w}×{h}, the size of the whole canvas,{own}; this picture is \
         {given_w}×{given_h}"
    )))
}

/// The layer `png` with its corner at `xyxy`'s, on a transparent canvas of
/// `frame`'s height and width, as a PNG.
pub fn on_canvas(png: &[u8], xyxy: [i64; 4], [h, w]: [usize; 2]) -> Result<Vec<u8>, EditorError> {
    let layer = pil::decode_rgba(png).map_err(|e| refused(&e))?;
    let (left, top) = (xyxy[0], xyxy[1]);
    let canvas: Rgba8 = Grid::from_fn(h, w, |y, x| {
        let (ly, lx) = (y as i64 - top, x as i64 - left);
        let inside = (0..layer.h() as i64).contains(&ly) && (0..layer.w() as i64).contains(&lx);
        if inside {
            layer[(ly as usize, lx as usize)]
        } else {
            [0; 4]
        }
    });
    pil::encode_png(&canvas).map_err(|e| refused(&e))
}

/// Layers the person gave, checked and laid out as a layer set keeps them.
pub struct GivenSet {
    pub info: Vec<u8>,
    /// Each layer's PNG, back to front.
    pub images: Vec<(String, Vec<u8>)>,
    pub frame: [usize; 2],
    /// The drawing at the canvas's size.
    pub picture: Option<Vec<u8>>,
    /// The files given with the layers, by key.
    pub pictures: Vec<(&'static str, Vec<u8>)>,
}

impl GivenSet {
    pub fn read(given: &GivenLayers) -> Result<Self, EditorError> {
        let (mut psd, mut info) = (None, None);
        let mut images = BTreeMap::new();
        let mut pictures = Vec::new();
        for (name, bytes) in &given.files {
            let bytes = bytes.clone();
            match name.as_str() {
                "psd" => psd = Some(bytes),
                "info" => info = Some(bytes),
                DRAWING => pictures.push((DRAWING, bytes)),
                HEAD => pictures.push((HEAD, bytes)),
                MOUTH_SHEET => pictures.push((MOUTH_SHEET, bytes)),
                CLOSED_EYES => pictures.push((CLOSED_EYES, bytes)),
                HEAD_GRAPH => pictures.push((HEAD_GRAPH, bytes)),
                name => match name.strip_prefix("texture:") {
                    Some(layer) => drop(images.insert(layer.to_owned(), bytes)),
                    None => return Err(bad(format!("unexpected layer file {name:?}"))),
                },
            }
        }
        let export = match (info, psd) {
            (Some(info), None) => Export::Optimized { info, images },
            (None, Some(psd)) if images.is_empty() => Export::Psd(psd),
            _ => return Err(bad("expected one colour PSD or a folder with info.json")),
        };
        let exported = SeeThrough {
            export,
            drawing: None,
            head: None,
        };
        let (info, images) = exported.optimized().map_err(|e| refused(&e))?;
        let parsed = read_info(&info)?;
        let [h, w] = parsed.frame_size;
        let found = |key: &str| {
            pictures
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, bytes)| bytes.clone())
        };
        let picture = found(DRAWING)
            .map(|bytes| {
                let drawing = decode(&bytes, "drawing", small_enough, pil::decode_rgba)?;
                if drawing.shape() == (h, w) {
                    return Ok(bytes);
                }
                pil::encode_png(&pil::resize(&drawing, (h, w), pil::Filter::Lanczos))
            })
            .transpose()
            .map_err(|e| refused(&e))?;
        let checked = SeeThrough {
            export: Export::Optimized {
                info: info.clone(),
                images: images.clone(),
            },
            drawing: picture.clone(),
            head: found(HEAD),
        };
        checked.layers().map_err(|e| refused(&e))?;
        let listed: serde_json::Value =
            serde_json::from_slice(&info).map_err(|e| bad(e.to_string()))?;
        let mut order: Vec<(f64, String)> = listed["parts"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, part)| (part["depth_median"].as_f64().unwrap_or(0.0), name.clone()))
            .collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut images = images;
        let images = order
            .into_iter()
            .filter_map(|(_, name)| Some((name.clone(), images.remove(&name)?)))
            .collect();
        Ok(Self {
            info,
            images,
            frame: [h, w],
            picture,
            pictures,
        })
    }
}

impl CharacterJobs {
    /// The current layer set as the export the rig reads: its current info,
    /// each layer's current version in its own box where it has one, the
    /// set's drawing and the job's head.
    pub(super) fn source(&self, id: &JobId, record: &Record) -> Result<SeeThrough, EditorError> {
        let set = record
            .current_set()
            .ok_or_else(|| bad("there are no layers yet"))?;
        let info = set
            .info
            .current()
            .ok_or_else(|| bad("the layers have no info"))?;
        let mut info: serde_json::Value = serde_json::from_slice(&self.content(id, &info.content)?)
            .map_err(|e| bad(format!("the layers' info: {e}")))?;
        let parts = info
            .get_mut("parts")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| bad("the layers' info lists no parts"))?;
        let depths: BTreeMap<String, f64> = split::parts().into_iter().collect();
        let mut images = BTreeMap::new();
        for layer in &set.layers {
            let Some(version) = layer.track.current() else {
                continue;
            };
            if let Some(xyxy) = version.xyxy {
                let depth = depths.get(&layer.tag).copied().unwrap_or(0.5);
                let part = parts
                    .entry(layer.tag.clone())
                    .or_insert_with(|| serde_json::json!({ "depth_median": depth }));
                part["xyxy"] = serde_json::json!(xyxy);
            }
            images.insert(layer.tag.clone(), self.content(id, &version.content)?);
        }
        if let Some(missing) = parts.keys().find(|name| !images.contains_key(*name)) {
            return Err(bad(format!("the layer {missing:?} has no file")));
        }
        let info = serde_json::to_vec(&info).map_err(|e| bad(e.to_string()))?;
        let read =
            |content: Option<&String>| content.map(|content| self.content(id, content)).transpose();
        Ok(SeeThrough {
            export: Export::Optimized { info, images },
            drawing: read(set.picture.as_ref())?,
            head: read(record.head.current().map(|version| &version.content))?,
        })
    }
}
