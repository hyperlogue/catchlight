//! Source artwork kept by the editor before conversion to a rigging stack.

use std::collections::{BTreeMap, BTreeSet};

use crate::split::{self, Export, SeeThrough};
use catchlight_auto_rig::expressions::{decode, small_enough};
use catchlight_auto_rig::grid::{Grid, Rgba8, Window};
use catchlight_auto_rig::layers::{Blend, MAX_SIDE};
use catchlight_auto_rig::ops::pil;
use catchlight_auto_rig::{Character, Options};
use serde::Deserialize;

use super::record::{Record, Set, StackFiles};
use super::{
    CLOSED_EYES, DRAWING, GivenLayers, HEAD, HEAD_GRAPH, MOUTH_SHEET, Unit, bad, content, layer_key,
};
use crate::EditorError;
use crate::kept::KeptFiles;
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
    depth: f64,
    /// A layer folder's layer that is invisible or blended, which a plain
    /// composite of the layers would misdraw.
    #[serde(default)]
    hidden: bool,
}

/// What the job reads of a layer folder's `layers.json`, which
/// `Character::from_layer_stack` reads whole.
#[derive(Deserialize)]
struct Manifest {
    /// Width and height, in drawing pixels.
    world: [usize; 2],
    layers: Vec<StackLayer>,
    drawing: Option<String>,
    hair_strands: Option<String>,
    #[serde(default)]
    mouths: BTreeMap<String, String>,
    #[serde(default)]
    blinks: [Option<String>; 2],
}

#[derive(Deserialize)]
struct StackLayer {
    name: String,
    file: String,
    drawn: Option<String>,
    hair_depth: Option<String>,
    hair_sway: Option<String>,
    body_parts: Option<String>,
    cloth_sway: Option<String>,
    /// Left, top, width and height in drawing pixels, whatever the size of
    /// the picture drawn there.
    place: [f64; 4],
    opacity: Option<f64>,
    blend: Option<Blend>,
}

impl Manifest {
    fn read(bytes: &[u8]) -> Result<Self, EditorError> {
        serde_json::from_slice(bytes)
            .map_err(|e| bad(format!("not a layer folder's layers.json: {e}")))
    }

    /// The files it names besides the layers' own pictures.
    fn extras(&self) -> BTreeSet<&str> {
        let maps = self
            .layers
            .iter()
            .flat_map(|layer| {
                [
                    &layer.drawn,
                    &layer.hair_depth,
                    &layer.hair_sway,
                    &layer.body_parts,
                    &layer.cloth_sway,
                ]
            })
            .filter_map(|key| key.as_deref());
        let mouths = self.mouths.values().map(String::as_str);
        let blinks = self.blinks.iter().flatten().map(String::as_str);
        let strands = self.hair_strands.as_deref();
        maps.chain(mouths).chain(blinks).chain(strands).collect()
    }
}

/// `bytes` as a PNG of the canvas's height and width.
fn at_canvas(bytes: Vec<u8>, [h, w]: [usize; 2]) -> Result<Vec<u8>, EditorError> {
    let drawing =
        decode(&bytes, "drawing", small_enough, pil::decode_rgba).map_err(|e| refused(&e))?;
    if drawing.shape() == (h, w) {
        return Ok(bytes);
    }
    pil::encode_png(&pil::resize(&drawing, (h, w), pil::Filter::Lanczos)).map_err(|e| refused(&e))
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
/// canvas-sized one is cut to what it draws, and one the size of the
/// current picture, `current`'s height and width, stays in its box.
pub fn placed_layer(
    bytes: &[u8],
    key: &str,
    [h, w]: [usize; 2],
    current: Option<([i64; 4], (usize, usize))>,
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
    if let Some((at, shape)) = current
        && shape == (given_h, given_w)
    {
        return Ok((bytes.to_vec(), at));
    }
    let own = current.map_or_else(String::new, |(_, (ph, pw))| {
        format!(" or {pw}×{ph}, the size of the layer's own picture")
    });
    Err(bad(format!(
        "{key} must be {w}×{h}, the size of the whole canvas,{own}; this picture is \
         {given_w}×{given_h}"
    )))
}

/// The layer `png` filling the box `xyxy`, on a transparent canvas of
/// `frame`'s height and width, as a PNG.
pub fn on_canvas(png: &[u8], xyxy: [i64; 4], [h, w]: [usize; 2]) -> Result<Vec<u8>, EditorError> {
    let layer = pil::decode_rgba(png).map_err(|e| refused(&e))?;
    let (box_w, box_h) = size(xyxy);
    let fits = layer.shape() == (box_h as usize, box_w as usize);
    let layer = if fits || box_w < 1 || box_h < 1 {
        layer
    } else {
        pil::resize(
            &layer,
            (box_h as usize, box_w as usize),
            pil::Filter::Lanczos,
        )
    };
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
    /// What a layer folder holds besides its layers, when the set is one.
    pub stack: Option<GivenStack>,
}

/// A layer folder's `layers.json`, the files it names besides the layers'
/// own pictures, by their key in it, and the pictures it carries itself.
pub struct GivenStack {
    pub manifest: Vec<u8>,
    pub files: Vec<(String, Vec<u8>)>,
    pub supplies: BTreeSet<Unit>,
}

impl GivenSet {
    pub fn read(given: &GivenLayers) -> Result<Self, EditorError> {
        let (mut psd, mut info, mut stack) = (None, None, None);
        let mut images = BTreeMap::new();
        let mut pictures = Vec::new();
        for (name, bytes) in &given.files {
            let bytes = bytes.clone();
            match name.as_str() {
                "psd" => psd = Some(bytes),
                "info" => info = Some(bytes),
                "layers" => stack = Some(bytes),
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
        let export = match (info, psd, stack) {
            (None, None, Some(manifest)) => return Self::read_stack(manifest, images, pictures),
            (Some(info), None, None) => Export::Optimized { info, images },
            (None, Some(psd), None) if images.is_empty() => Export::Psd(psd),
            _ => {
                return Err(bad(
                    "expected one colour PSD, a folder with info.json or one with layers.json",
                ));
            }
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
            .map(|bytes| at_canvas(bytes, [h, w]))
            .transpose()?;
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
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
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
            stack: None,
        })
    }

    /// A layer folder: `manifest` and the files it names, by their key in
    /// it, its drawing among them or given as `drawing`. Checked by
    /// building the character as the rig builds it, and laid out with an
    /// info of its own: each layer by its name, in its place's box, deeper
    /// the earlier it is painted.
    fn read_stack(
        manifest: Vec<u8>,
        mut files: BTreeMap<String, Vec<u8>>,
        mut pictures: Vec<(&'static str, Vec<u8>)>,
    ) -> Result<Self, EditorError> {
        let read = Manifest::read(&manifest)?;
        let [w, h] = read.world;
        if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
            return Err(bad("layers.json needs a usable world width and height"));
        }
        let key = read.drawing.as_deref().unwrap_or("drawing.png");
        let given = pictures.iter().position(|(k, _)| *k == DRAWING);
        let drawing = match (files.remove(key), given) {
            (Some(bytes), None) => {
                pictures.push((DRAWING, bytes.clone()));
                bytes
            }
            (None, Some(at)) => pictures[at].1.clone(),
            (Some(_), Some(_)) => {
                return Err(bad(format!(
                    "the folder holds its drawing already, {key}: leave out --drawing"
                )));
            }
            (None, None) => return Err(bad(format!("a layer folder needs its drawing, {key}"))),
        };
        let picture = at_canvas(drawing, [h, w])?;
        let file = |key: &str| {
            if key.contains(['/', '\\']) {
                return Err(bad(format!("layers.json names {key:?}, not a file's name")));
            }
            let bytes = files.get(key);
            let bytes =
                bytes.ok_or_else(|| bad(format!("layers.json names {key}, which is missing")))?;
            Ok((key.to_owned(), bytes.clone()))
        };
        let layer_files = read.layers.iter().map(|layer| file(&layer.file));
        let textures = layer_files.collect::<Result<BTreeMap<_, _>, EditorError>>()?;
        let extras: Vec<(String, Vec<u8>)> = read
            .extras()
            .into_iter()
            .map(file)
            .collect::<Result<_, _>>()?;
        let mut all = textures.clone();
        all.extend(extras.iter().cloned());
        Character::from_layer_stack(&manifest, &all, &picture).map_err(|e| refused(&e))?;
        let count = read.layers.len().max(1) as f64;
        let mut parts = serde_json::Map::new();
        let mut images = Vec::new();
        for (index, layer) in read.layers.iter().enumerate() {
            let [left, top, width, height] = layer.place;
            let [x0, y0] = [left, top].map(|v| v.round() as i64);
            let xyxy = [
                x0,
                y0,
                ((left + width).round() as i64).max(x0 + 1),
                ((top + height).round() as i64).max(y0 + 1),
            ];
            let depth = 1.0 - index as f64 / count;
            let mut part = serde_json::json!({ "xyxy": xyxy, "depth_median": depth });
            if layer.opacity == Some(0.0) || layer.blend.is_some_and(|b| b != Blend::Normal) {
                part["hidden"] = true.into();
            }
            parts.insert(layer.name.clone(), part);
            images.push((layer.name.clone(), textures[&layer.file].clone()));
        }
        let info = serde_json::json!({ "frame_size": [h, w], "parts": parts });
        let info = serde_json::to_vec_pretty(&info).map_err(|e| bad(e.to_string()))?;
        read_info(&info)?;
        let supplies = [
            (Unit::MouthSheet, !read.mouths.is_empty()),
            (Unit::ClosedEyes, read.blinks.iter().any(Option::is_some)),
        ];
        Ok(Self {
            info,
            images,
            frame: [h, w],
            picture: Some(picture),
            pictures,
            stack: Some(GivenStack {
                manifest,
                files: extras,
                supplies: supplies
                    .into_iter()
                    .filter_map(|(unit, carried)| carried.then_some(unit))
                    .collect(),
            }),
        })
    }
}

/// A set's layers as the rig reads them: each part's box and depth, back
/// to front, and its picture.
pub struct Effective {
    pub frame: [usize; 2],
    pub parts: Vec<(String, [i64; 4], f64, Vec<u8>)>,
}

impl Effective {
    fn info(&self) -> Vec<u8> {
        let parts: serde_json::Map<String, serde_json::Value> = self
            .parts
            .iter()
            .map(|(name, xyxy, depth, _)| {
                let part = serde_json::json!({ "xyxy": xyxy, "depth_median": depth });
                (name.clone(), part)
            })
            .collect();
        let [h, w] = self.frame;
        serde_json::json!({ "frame_size": [h, w], "parts": parts })
            .to_string()
            .into_bytes()
    }

    /// The layers over each other on a transparent canvas fitting
    /// `max_side`. Each layer is scaled down before it is laid on, so only
    /// one layer is ever held at full size.
    pub fn composed(&self, max_side: usize) -> Result<Rgba8, EditorError> {
        let [h, w] = self.frame;
        let side = max_side.max(1);
        let (out_h, out_w) = pil::thumbnail_size((h, w), (side, side));
        let (sx, sy) = (out_w as f64 / w as f64, out_h as f64 / h as f64);
        let mut canvas = Rgba8::new(out_h, out_w, [0; 4]);
        for &(_, [x0, y0, x1, y1], _, ref png) in &self.parts {
            let at = |v: i64, scale: f64| (v as f64 * scale).round() as i64;
            let (left, top) = (at(x0, sx), at(y0, sy));
            let (lw, lh) = ((at(x1, sx) - left).max(1), (at(y1, sy) - top).max(1));
            let layer = pil::decode_rgba(png).map_err(|e| refused(&e))?;
            let layer = if layer.shape() == (lh as usize, lw as usize) {
                layer
            } else {
                pil::resize(&layer, (lh as usize, lw as usize), pil::Filter::Lanczos)
            };
            let (cx0, cy0) = ((-left).max(0) as usize, (-top).max(0) as usize);
            let (cx1, cy1) = (
                (out_w as i64 - left).clamp(0, lw) as usize,
                (out_h as i64 - top).clamp(0, lh) as usize,
            );
            if cx0 >= cx1 || cy0 >= cy1 {
                continue;
            }
            let seen = layer.crop(Window {
                y0: cy0,
                y1: cy1,
                x0: cx0,
                x1: cx1,
            });
            pil::alpha_composite(
                &mut canvas,
                &seen,
                (top.max(0) as usize, left.max(0) as usize),
            );
        }
        Ok(canvas)
    }
}

/// `set`'s layers composed as [`Effective::composed`] composes them, but
/// for those a plain composite would misdraw.
pub(super) fn composed(
    files: &KeptFiles,
    set: &Set,
    max_side: usize,
) -> Result<Rgba8, EditorError> {
    shown(files, set)?.composed(max_side)
}

/// A layer as it paints over those behind it.
pub(super) struct Painting {
    pub name: String,
    pub xyxy: [i64; 4],
    pub png: Vec<u8>,
    pub blend: Blend,
}

/// `set`'s layers as [`effective`] reads them, less a layer folder's
/// layers that are wholly clear: every layer that paints, blended or not,
/// back to front.
pub(super) fn painting(files: &KeptFiles, set: &Set) -> Result<Vec<Painting>, EditorError> {
    let mut blends = BTreeMap::new();
    if let Some(stack) = &set.stack {
        let read = Manifest::read(&content(files, &stack.manifest)?)?;
        for layer in read.layers {
            let blend = (layer.opacity != Some(0.0)).then(|| layer.blend.unwrap_or(Blend::Normal));
            blends.insert(layer.name, blend);
        }
    }
    Ok(effective(files, set)?
        .parts
        .into_iter()
        .filter_map(|(name, xyxy, _, png)| {
            let blend = blends.get(&name).copied().unwrap_or(Some(Blend::Normal))?;
            Some(Painting {
                name,
                xyxy,
                png,
                blend,
            })
        })
        .collect())
}

/// `set`'s layers as [`effective`] reads them, less those a plain composite
/// would misdraw: the layers that show in [`composed`], back to front.
fn shown(files: &KeptFiles, set: &Set) -> Result<Effective, EditorError> {
    let mut effective = effective(files, set)?;
    let info = set
        .info
        .current()
        .ok_or_else(|| bad("the layers have no info"))?;
    let info = read_info(&content(files, &info.content)?)?;
    effective
        .parts
        .retain(|(name, ..)| !info.parts.get(name).is_some_and(|part| part.hidden));
    Ok(effective)
}

const fn size([x0, y0, x1, y1]: [i64; 4]) -> (i64, i64) {
    (x1 - x0, y1 - y0)
}

/// `set`'s current info and layers as the rig reads them: each layer in
/// its own box where it has one, else the info's, at the info's depth
/// or the split's. Refused, naming the part, unless every layer with a
/// file has a box its picture fills exactly, or for a layer folder is
/// drawn scaled into, and every part of the info has a file, but for a
/// known-empty optional one.
pub(super) fn effective(files: &KeptFiles, set: &Set) -> Result<Effective, EditorError> {
    let info = set
        .info
        .current()
        .ok_or_else(|| bad("the layers have no info"))?;
    let info = read_info(&content(files, &info.content)?)?;
    if info.frame_size != set.frame {
        return Err(bad("the info's canvas is not the layers' canvas"));
    }
    let depths: BTreeMap<String, f64> = split::parts().into_iter().collect();
    if let Some(stray) = info.parts.keys().find(|name| set.layer(name).is_none()) {
        return Err(bad(format!("the info's part {stray:?} has no layer")));
    }
    let mut parts = Vec::new();
    for layer in &set.layers {
        let listed = info.parts.get(&layer.tag);
        let Some(version) = layer.track.current() else {
            if listed.is_some() && !layer.optional {
                return Err(bad(format!("the layer {:?} has no picture", layer.tag)));
            }
            continue;
        };
        let xyxy = version.xyxy.or_else(|| listed.map(|part| part.xyxy));
        let xyxy =
            xyxy.ok_or_else(|| bad(format!("the layer {:?} has no part in the info", layer.tag)))?;
        let png = content(files, &version.content)?;
        let (h, w) = pil::shape(&png).map_err(|e| refused(&e))?;
        let (box_w, box_h) = size(xyxy);
        if set.stack.is_none() && (box_w, box_h) != (w as i64, h as i64) {
            return Err(bad(format!(
                "the part {:?} is {box_w}×{box_h} in the info, but its picture is {w}×{h}",
                layer.tag
            )));
        }
        let depth = listed.map_or_else(
            || depths.get(&layer.tag).copied().unwrap_or(0.5),
            |part| part.depth,
        );
        parts.push((layer.tag.clone(), xyxy, depth, png));
    }
    parts.sort_by(|a, b| b.2.total_cmp(&a.2));
    Ok(Effective {
        frame: set.frame,
        parts,
    })
}

/// The current layer set as the rig reads it.
pub enum Source {
    SeeThrough(SeeThrough),
    /// A layer folder's manifest, the files it names by their key in it,
    /// and its drawing.
    Stack {
        manifest: Vec<u8>,
        textures: BTreeMap<String, Vec<u8>>,
        drawing: Vec<u8>,
    },
}

impl Source {
    /// The character to rig, a layer folder's as `catchlight-editor rig`
    /// builds it, which takes none of `options`.
    pub fn character(&self, options: Options) -> Result<Character, EditorError> {
        match self {
            Self::SeeThrough(source) => source.character(options),
            Self::Stack {
                manifest,
                textures,
                drawing,
            } => Character::from_layer_stack(manifest, textures, drawing),
        }
        .map_err(|e| refused(&e))
    }
}

/// The current layer set as the rig reads it: an export with the set's
/// drawing and the job's head, or a layer folder with its layers' current
/// pictures.
pub(super) fn source(files: &KeptFiles, record: &Record) -> Result<Source, EditorError> {
    let set = record
        .current_set()
        .ok_or_else(|| bad("there are no layers yet"))?;
    let effective = effective(files, set)?;
    if let Some(stack) = &set.stack {
        return stack_source(files, set, stack);
    }
    let info = effective.info();
    let images = effective
        .parts
        .into_iter()
        .map(|(name, _, _, png)| (name, png))
        .collect();
    let read = |content: Option<&String>| {
        content
            .map(|content| super::content(files, content))
            .transpose()
    };
    Ok(Source::SeeThrough(SeeThrough {
        export: Export::Optimized { info, images },
        drawing: read(set.picture.as_ref())?,
        head: read(record.head.current().map(|version| &version.content))?,
    }))
}

/// The layer folder's manifest with each layer's current picture, placed
/// where the person put it when that is not where the folder did.
fn stack_source(files: &KeptFiles, set: &Set, stack: &StackFiles) -> Result<Source, EditorError> {
    let info = set
        .info
        .current()
        .ok_or_else(|| bad("the layers have no info"))?;
    let info = read_info(&content(files, &info.content)?)?;
    let mut manifest: serde_json::Value = serde_json::from_slice(&content(files, &stack.manifest)?)
        .map_err(|e| bad(format!("the layer folder's layers.json: {e}")))?;
    let mut textures = BTreeMap::new();
    for (key, hash) in &stack.files {
        textures.insert(key.clone(), content(files, hash)?);
    }
    let unlisted = || bad("the layer folder's layers.json lists no layers");
    let layers = manifest
        .get_mut("layers")
        .and_then(serde_json::Value::as_array_mut);
    for entry in layers.ok_or_else(unlisted)? {
        let entry = entry.as_object_mut().ok_or_else(unlisted)?;
        let name = entry.get("name").and_then(serde_json::Value::as_str);
        let name = name.ok_or_else(unlisted)?.to_owned();
        let version = set.layer(&name).and_then(|layer| layer.track.current());
        let version = version.ok_or_else(|| bad(format!("the layer {name:?} has no picture")))?;
        if let Some([x0, y0, x1, y1]) = version.xyxy
            && info.parts.get(&name).map(|part| part.xyxy) != version.xyxy
        {
            entry.insert(
                "place".to_owned(),
                serde_json::json!([x0, y0, x1 - x0, y1 - y0]),
            );
        }
        // Layer names are unique and file keys are names without a slash,
        // so no other file is keyed so.
        let key = layer_key(&name);
        entry.insert("file".to_owned(), key.clone().into());
        textures.insert(key, content(files, &version.content)?);
    }
    let drawing = set
        .picture
        .as_ref()
        .ok_or_else(|| bad("the layer folder has no drawing"))?;
    Ok(Source::Stack {
        manifest: serde_json::to_vec(&manifest).map_err(|e| bad(e.to_string()))?,
        textures,
        drawing: content(files, drawing)?,
    })
}
