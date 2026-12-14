//! Already separated artwork. Texture keys are opaque, never filesystem paths.

use std::collections::{BTreeMap, BTreeSet};

use glam::dvec2;
use serde::Deserialize;

use crate::expressions::{decode, on_white, small_enough};
use crate::layers::{Blend, Place};
use crate::ops::pil;
use crate::psd::{MAX_PIXELS, MAX_SIDE};
use crate::rig::layers::{Layer, Stack};
use crate::{Character, Result, RigError};

#[derive(Deserialize)]
struct Layout {
    world: [usize; 2],
    layers: Vec<Piece>,
}

#[derive(Deserialize)]
struct Piece {
    name: String,
    file: String,
    drawn: Option<String>,
    tag: Option<String>,
    place: Place,
    opacity: Option<f64>,
    blend: Option<Blend>,
    #[serde(default)]
    masks: Vec<String>,
}

impl Character {
    /// Import a back-to-front layer manifest and its textures. Each piece has
    /// a unique name and may share a rig tag with other pieces. Placement is
    /// in drawing pixels, independent of each texture's native resolution.
    pub fn from_layer_stack(
        manifest: &[u8],
        textures: &BTreeMap<String, Vec<u8>>,
        drawing: &[u8],
        tune_hair: bool,
    ) -> Result<Self> {
        let layout: Layout = serde_json::from_slice(manifest)?;
        let [w, h] = layout.world;
        let picture = decode(drawing, "drawing", small_enough, on_white)?;
        if picture.shape() != (h, w) {
            return Err(RigError::Source("drawing and layer canvases differ".into()));
        }
        let mut names = BTreeSet::new();
        let mut pixels = 0;
        let mut layers = Vec::new();
        let mut originals = BTreeMap::new();
        let mut texture = |key: &str| {
            let data = textures
                .get(key)
                .ok_or_else(|| RigError::Source(format!("missing texture {key}")))?;
            let (rows, cols) = pil::shape(data)?;
            if rows > MAX_SIDE || cols > MAX_SIDE || pixels + rows * cols > MAX_PIXELS {
                return Err(RigError::Source("the layers are too large".into()));
            }
            pixels += rows * cols;
            pil::decode_rgba(data)
        };
        for piece in layout.layers {
            let name = piece.name;
            if name.trim().is_empty() || !names.insert(name.clone()) {
                return Err(RigError::Source(format!(
                    "empty or duplicate layer name {name:?}"
                )));
            }
            let [x, y, width, height] = piece.place;
            let opacity = piece.opacity.unwrap_or(1.0);
            let limit = MAX_SIDE as f64;
            if ![x, y].iter().all(|v| v.abs() <= limit)
                || ![width, height].iter().all(|v| *v > 0.0 && *v <= limit)
                || !(0.0..=1.0).contains(&opacity)
            {
                return Err(RigError::Source(format!(
                    "invalid placement or opacity for {name}"
                )));
            }
            let image = texture(&piece.file)?;
            let mut layer = Layer::new(name, piece.place, image);
            if let Some(tag) = piece.tag {
                layer.tag = tag;
            }
            layer.opacity = opacity;
            layer.blend = piece.blend.unwrap_or(Blend::Normal);
            layer.masks = piece.masks;
            if let Some(key) = piece.drawn {
                let drawn = texture(&key)?;
                if drawn.alpha() != layer.image.alpha() {
                    return Err(RigError::Source(format!(
                        "drawn texture {key} must keep the silhouette of {}",
                        layer.name
                    )));
                }
                let original = Layer {
                    image: drawn,
                    ..layer.clone()
                };
                originals.insert(layer.name.clone(), original);
            }
            layers.push(layer);
        }
        join_segments(&mut layers, &mut originals);
        let clothing = layers
            .iter()
            .filter_map(|layer| {
                let original = originals.remove(&layer.name)?;
                Some((layer.name.clone(), (original.image, layer.image.clone())))
            })
            .collect();
        let mut character = Self::from_stack(
            Stack::new(dvec2(w as f64, h as f64), layers),
            picture,
            tune_hair,
        )?;
        character.clothing = clothing;
        Ok(character)
    }
}

fn plain(layer: &Layer) -> bool {
    layer.opacity == 1.0 && layer.masks.is_empty() && layer.blend == Blend::Normal
}

// A nearly opaque cutout over a second cutout darkens just the overlap.
// Keep soft outlines, but make the interiors of the joint pieces solid.
fn solidify(layer: &mut Layer) {
    if !plain(layer) {
        return;
    }
    for pixel in layer.image.data_mut() {
        if pixel[3] >= 245 {
            pixel[3] = 255;
        }
    }
    layer.alpha = layer.image.alpha_unit();
}

// Two edges meeting exactly expose the background when filtered down.
// Carry only the sleeve's touching edge a short way behind the shirt.
fn under_shirt(sleeve: &mut Layer, shirt: &Layer) {
    let scale = sleeve.texels_per_unit().x;
    let extra = (shirt.place[2] * 0.015 * scale)
        .ceil()
        .min(sleeve.image.w() as f64 * 0.25) as usize;
    if extra == 0 || !plain(shirt) || !plain(sleeve) {
        return;
    }
    let right = sleeve.place[0] + sleeve.place[2] * 0.5 < shirt.place[0] + shirt.place[2] * 0.5;
    let left = if right { 0 } else { extra };
    let mut padded = sleeve.image.pad(0, 0, left, extra - left, [0; 4]);
    let mut changed = false;
    let step = if right { 1.0 } else { -1.0 };
    for y in 0..sleeve.image.h() {
        let row = sleeve.image.row(y);
        let solid = |p: &[u8; 4]| p[3] == 255;
        let edge = if right {
            row.iter().rposition(solid)
        } else {
            row.iter().position(solid)
        };
        let Some(x) = edge else { continue };
        for i in 1..=extra {
            let at = x as f64 + step * i as f64;
            let point = sleeve.to_canvas(dvec2(at + 0.5, y as f64 + 0.5));
            if shirt.sample(point) < 0.5 {
                break;
            }
            padded[(y, (at + left as f64) as usize)] = row[x];
            changed = true;
        }
    }
    if !changed {
        return;
    }
    sleeve.place[0] -= left as f64 / scale;
    sleeve.place[2] += extra as f64 / scale;
    sleeve.alpha = padded.alpha_unit();
    sleeve.image = padded;
}

fn join_segments(layers: &mut [Layer], originals: &mut BTreeMap<String, Layer>) {
    let Some(at) = layers
        .iter()
        .position(|l| l.name == "torso" && l.tag == "topwear")
    else {
        return;
    };
    for layer in layers.iter_mut().chain(originals.values_mut()) {
        if matches!(layer.name.as_str(), "torso" | "pelvis" | "collar-back")
            || layer.name.rsplit_once('-').is_some_and(|(piece, side)| {
                matches!(side, "l" | "r")
                    && matches!(
                        piece,
                        "forearm" | "upper-arm" | "hand" | "thigh" | "shin" | "foot"
                    )
            })
        {
            solidify(layer);
        }
    }
    let (behind, front) = layers.split_at_mut(at);
    for sleeve in behind
        .iter_mut()
        .filter(|l| l.tag == "topwear" && l.arm_side().is_some())
    {
        under_shirt(sleeve, &front[0]);
        if let Some(original) = originals.get_mut(&sleeve.name) {
            under_shirt(original, &front[0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExpressionArt;
    use crate::grid::{Rgb8, Rgba8};
    use crate::rig::fixture::{node, param};
    use crate::rigmeasure::{geometry, textured};
    use serde_json::json;

    #[test]
    fn joint_pieces_keep_their_paint_and_swing_together_regardless_of_order() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let cloth = pil::encode_png(&Rgba8::new(50, 20, [35, 30, 50, 250])).unwrap();
        let drawn = pil::encode_png(&Rgba8::new(50, 20, [15, 10, 30, 250])).unwrap();
        let mut textures =
            BTreeMap::from([("cloth".to_owned(), cloth), ("drawn".to_owned(), drawn)]);
        let mut layers = Vec::new();
        for layer in crate::rig::frame::tests::portrait().layers {
            if layer.tag == "topwear" {
                continue;
            }
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        for (name, tag, place) in [
            ("upper-arm-r", "topwear", [70, 180, 20, 50]),
            ("torso", "topwear", [90, 180, 120, 100]),
            ("fringe", "front hair", [110, 40, 80, 30]),
            ("ponytail", "back hair", [65, 40, 20, 110]),
            ("thigh-l", "trouser-l", [155, 285, 32, 60]),
            ("shin-l", "trouser-l", [155, 330, 32, 55]),
        ] {
            let original = (name == "upper-arm-r").then_some("drawn");
            layers
                .push(json!({"name":name,"file":"cloth","drawn":original,"place":place,"tag":tag}));
        }
        for _ in 0..2 {
            let layout = json!({"world":[300,400],"layers":layers}).to_string();
            let mut project =
                Character::from_layer_stack(layout.as_bytes(), &textures, &drawing, false)
                    .unwrap()
                    .build_project("test", &ExpressionArt::default())
                    .unwrap();
            let held = project.models.values_mut().next().unwrap();
            let store = catchlight_project::MemoryStore::new();
            catchlight_project::tuning::select(
                held,
                &store,
                "clothing-shading",
                catchlight_project::tuning::TuningValue::Choice("drawn".into()),
            )
            .unwrap();
            let model = &held.model;
            let ids = ["thigh-l", "shin-l", "fringe", "ponytail"].map(|key| node(key).unwrap());
            let rest = geometry(model, &[], &ids).unwrap();
            let swung = geometry(model, &[(&param("leg_left_swing").unwrap(), 1.0)], &ids).unwrap();
            for id in &ids[..2] {
                assert!(
                    rest[id]
                        .iter()
                        .zip(&swung[id])
                        .any(|(p, q)| q.x - p.x > 2.0),
                    "{id}"
                );
            }
            for id in &ids[2..] {
                assert_eq!(rest[id], swung[id]);
            }
            let (_, alpha) = textured(model, &node("upper-arm-r").unwrap()).unwrap();
            assert!(alpha.w() > 20 && alpha.row(25).iter().all(|&a| a == 255));
            let end = layers.len();
            layers.swap(end - 1, end - 2);
        }
    }
}
