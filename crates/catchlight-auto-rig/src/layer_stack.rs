//! Already separated artwork. Texture keys are opaque, never filesystem paths.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use glam::{DVec2, dvec2};
use serde::Deserialize;

use crate::grid::{Rgb8, Rgba8};
use crate::layers::{Blend, Layers, MAX_PIXELS, MAX_SIDE, Part, Place, check_place};
use crate::ops::color::{linear_u8, srgb_u8};
use crate::ops::label::label;
use crate::ops::{par, pil};
use crate::repair::neck_shadow_split;
use crate::rig::layers::{HairPiece, Layer, Stack};
use crate::rig::whole_limb;
use crate::{
    Character, Clothing, ExpressionPictures, MouthName, Result, RigError, eye_pieces, images, parts,
};

#[derive(Deserialize)]
struct Layout {
    world: [usize; 2],
    layers: Vec<Piece>,
    drawing: Option<String>,
    hair_strands: Option<String>,
    #[serde(default)]
    joints: BTreeMap<String, [f64; 2]>,
    #[serde(default)]
    mouths: BTreeMap<MouthName, String>,
}

#[derive(Deserialize)]
struct Piece {
    name: String,
    file: String,
    drawn: Option<String>,
    hair_depth: Option<String>,
    hair_sway: Option<String>,
    body_parts: Option<String>,
    cloth_sway: Option<String>,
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
    ) -> Result<Self> {
        Self::import(serde_json::from_slice(manifest)?, drawing, |key| {
            textures
                .get(key)
                .map(|v| Cow::Borrowed(v.as_slice()))
                .ok_or_else(|| RigError::Source(format!("missing texture {key}")))
        })
    }

    /// Read layers.json and its named PNGs from one directory.
    pub fn read_layer_stack(dir: &Path) -> Result<Self> {
        let dir = dir.canonicalize()?;
        let read = |name: &str| -> Result<Cow<'static, [u8]>> {
            let path = dir.join(name).canonicalize()?;
            if Path::new(name).file_name() != Some(name.as_ref())
                || path.parent() != Some(dir.as_path())
                || !path.is_file()
            {
                return Err(RigError::Source(format!("invalid layer file {name:?}")));
            }
            Ok(Cow::Owned(std::fs::read(path)?))
        };
        let layout: Layout = serde_json::from_slice(&read("layers.json")?)?;
        let drawing = read(layout.drawing.as_deref().unwrap_or("drawing.png"))?;
        Self::import(layout, &drawing, read)
    }

    fn import<'a>(
        layout: Layout,
        drawing: &[u8],
        read: impl Fn(&str) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Self> {
        let mut timing = crate::Timings::start();
        let [w, h] = layout.world;
        layout.check()?;
        let files = layout.read_files(&read)?;
        let (picture, textures) = par::join(
            || images::read_on_white(drawing, "drawing"),
            || par::map(&files, |data| pil::decode_rgba(data)),
        );
        let picture = picture?;
        if picture.shape() != (h, w) {
            return Err(RigError::Source("drawing and layer canvases differ".into()));
        }
        let (mut layers, mut originals) = layout.layers(textures)?;
        parts::check(&layers)?;
        let joints = layout.joints()?;
        whole_limb::separate(&mut layers, &mut originals, &joints)?;
        pin(&mut layers, joints)?;
        // The head's cast never shows past the neck that receives it.
        if layers.iter().any(|layer| layer.name == "neck")
            && let Some(cast) = layers.iter_mut().find(|layer| layer.name == CAST)
            && cast.masks.is_empty()
        {
            cast.masks.push("neck".to_owned());
        }
        join_segments(&mut layers, &mut originals);
        eye_pieces::separate(&mut layers);
        // The neck's copy of an ear is still of one colour with it.
        crate::rig::ear_pieces::gather(&mut layers);
        // The page would shine through where the hair behind draws back.
        for layer in &mut layers {
            if HairPiece::of(layer).is_some() {
                solidify(layer);
            }
        }
        let drawn_neck = split_cast(&mut layers, &mut originals, &picture);
        crate::spill::trim(&mut layers, &picture);
        let clothing = layers
            .iter()
            .filter_map(|layer| {
                let original = originals.remove(&layer.name)?;
                Some((layer.name.clone(), (original.image, layer.image.clone())))
            })
            .collect();
        let mut character =
            Self::from_whole_ears(Stack::new(dvec2(w as f64, h as f64), layers), picture)?;
        character.drawn_neck = drawn_neck;
        character.pictures = layout.pictures(&read)?;
        timing.stage("layer import");
        Ok(character.with_maps(&layout, &read)?.with_clothing(clothing))
    }

    /// Lays the maps of `layout` over its layers.
    fn with_maps<'a>(
        mut self,
        layout: &Layout,
        read: &impl Fn(&str) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Self> {
        let mut timing = crate::Timings::start();
        let maps = |of: fn(&Piece) -> Option<&String>| {
            let pieces = layout.layers.iter();
            pieces.filter_map(move |piece| Some((piece.name.as_str(), of(piece)?)))
        };
        for (name, key) in maps(|piece| piece.hair_depth.as_ref()) {
            self = self.with_hair_depth(name, &read(key)?)?;
        }
        timing.stage("hair depth maps");
        for (name, key) in maps(|piece| piece.hair_sway.as_ref()) {
            self = self.with_hair_sway(name, &read(key)?)?;
        }
        timing.stage("hair sway maps");
        if let Some(key) = &layout.hair_strands {
            self = self.with_hair_strands(&read(key)?)?;
        }
        for (_, key) in maps(|piece| piece.body_parts.as_ref()) {
            self = self.with_body_parts(&read(key)?)?;
        }
        for (name, key) in maps(|piece| piece.cloth_sway.as_ref()) {
            self = self.with_cloth_sway(name, &read(key)?)?;
        }
        timing.stage("body maps");
        Ok(self)
    }
}

impl Layout {
    fn check(&self) -> Result<()> {
        let refused = |message: String| Err(RigError::Source(message));
        let mut names = BTreeSet::new();
        for piece in &self.layers {
            let name = &piece.name;
            if name.trim().is_empty() || !names.insert(name) {
                return refused(format!("empty or duplicate layer name {name:?}"));
            }
            check_place(name, piece.place, piece.opacity.unwrap_or(1.0))?;
            if piece.body_parts.is_some() && name != "torso" {
                return refused(format!("body parts go with the torso, not with {name}"));
            }
        }
        Ok(())
    }

    /// The files of its layers, each with its original after it. Refuses those
    /// too large to rig.
    fn read_files<'a>(
        &self,
        read: &impl Fn(&str) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Vec<Cow<'a, [u8]>>> {
        let mut pixels = 0;
        let mut files = Vec::new();
        for key in self
            .layers
            .iter()
            .flat_map(|piece| std::iter::once(&piece.file).chain(&piece.drawn))
        {
            let data = read(key)?;
            let (rows, cols) = pil::shape(&data)?;
            if rows > MAX_SIDE || cols > MAX_SIDE || pixels + rows * cols > MAX_PIXELS {
                return Err(RigError::Source("the layers are too large".into()));
            }
            pixels += rows * cols;
            files.push(data);
        }
        Ok(files)
    }

    /// The layers, and by their names what the artwork gave as the originals
    /// of some, from the pictures in its files.
    fn layers(
        &self,
        textures: Vec<Result<Rgba8>>,
    ) -> Result<(Vec<Layer>, BTreeMap<String, Layer>)> {
        let textures = textures.into_iter().collect::<Result<Vec<_>>>()?;
        let mut textures = textures.into_iter();
        let mut layers = Vec::new();
        let mut originals = BTreeMap::new();
        for piece in &self.layers {
            let image = textures.next().unwrap_or_default();
            let mut layer = Layer::new(piece.name.clone(), piece.place, image);
            if let Some(tag) = &piece.tag {
                layer.tag.clone_from(tag);
            }
            layer.opacity = piece.opacity.unwrap_or(1.0);
            layer.blend = piece.blend.unwrap_or(Blend::Normal);
            layer.masks.clone_from(&piece.masks);
            if let Some(key) = &piece.drawn {
                let drawn = textures.next().unwrap_or_default();
                if drawn.alpha() != layer.image.alpha() {
                    return Err(RigError::Source(format!(
                        "drawn texture {key} must keep the silhouette of {}",
                        layer.name
                    )));
                }
                originals.insert(layer.name.clone(), layer.showing(layer.place, drawn));
            }
            layers.push(layer);
        }
        Ok((layers, originals))
    }

    fn joints(&self) -> Result<BTreeMap<String, DVec2>> {
        let [w, h] = self.world.map(|side| side as f64);
        let joints = self.joints.iter().map(|(joint, &[x, y])| {
            if (0.0..=w).contains(&x) && (0.0..=h).contains(&y) {
                Ok((joint.clone(), dvec2(x, y)))
            } else {
                Err(RigError::Source(format!("joint {joint} outside drawing")))
            }
        });
        joints.collect()
    }

    fn pictures<'a>(
        &self,
        read: &impl Fn(&str) -> Result<Cow<'a, [u8]>>,
    ) -> Result<ExpressionPictures> {
        let mouths = self.mouths.iter();
        Ok(ExpressionPictures {
            mouths: mouths
                .map(|(&shape, key)| Ok((shape, read(key)?.into_owned())))
                .collect::<Result<_>>()?,
        })
    }
}

/// Lets the pieces of the limbs turn about the joints they were given.
fn pin(layers: &mut [Layer], joints: BTreeMap<String, DVec2>) -> Result<()> {
    for (joint, at) in joints {
        let layer = crate::rig::limbs::piece(&joint)
            .and_then(|name| layers.iter_mut().find(|l| l.name == name))
            .ok_or_else(|| RigError::Source(format!("no matching layer for joint {joint}")))?;
        layer.pivot = Some(at);
    }
    Ok(())
}

/// The neck before [`split_cast`] took the shadow off it, and after.
#[derive(Debug, Clone)]
pub struct DrawnNeck {
    image: Rgba8,
    lit: Rgba8,
    /// What the artwork gave as its original.
    original: Option<Rgba8>,
}

impl DrawnNeck {
    /// What was painted on the neck since then stays.
    pub fn put_back(self, stack: &mut Stack, clothing: &mut Clothing) {
        let mut layers = std::mem::take(&mut stack.layers);
        layers.retain(|layer| layer.name != CAST);
        let neck = layers.iter_mut().find(|layer| layer.name == "neck");
        if let Some(neck) = neck.filter(|neck| neck.image.shape() == self.lit.shape()) {
            let image = neck.image.like(|at| {
                let now = neck.image[at];
                if now == self.lit[at] {
                    self.image[at]
                } else {
                    now
                }
            });
            if let Some(original) = self.original {
                clothing.insert("neck".to_owned(), (original, image.clone()));
            }
            neck.repaint(image);
        }
        *stack = Stack::new(stack.world, layers);
    }
}

const CAST: &str = "neck-shadow";

// A cast painted into the neck stays behind when the head turns. Lift it
// onto its own layer, which the rig carries with the jaw.
fn split_cast(
    layers: &mut Vec<Layer>,
    originals: &mut BTreeMap<String, Layer>,
    drawing: &Rgb8,
) -> Option<DrawnNeck> {
    if layers
        .iter()
        .any(|l| l.name == CAST || l.tag == "face-shadow")
    {
        return None;
    }
    let at = layers.iter().position(|l| l.name == "neck" && l.plain())?;
    let face = layers.iter().position(|l| l.tag == "face")?;
    let [x, y, w, h] = layers[at].place;
    let meets = |[left, top, width, height]: Place| {
        left < x + w && x < left + width && top < y + h && y < top + height
    };
    let mut near = Layers {
        width: drawing.w(),
        height: drawing.h(),
        parts: Vec::new(),
        source: Some(drawing.clone()),
        mattes: BTreeMap::new(),
        head: None,
    };
    for (i, layer) in layers.iter().enumerate() {
        if i != at && i != face && (i < at || !layer.plain() || !meets(layer.place)) {
            continue;
        }
        let name = if i == face { "face" } else { &layer.name };
        near.parts
            .push(Part::new(name, layer.place, layer.image.clone()));
    }
    neck_shadow_split(&mut near);
    let (neck, shadow) = (near.get("neck")?, near.get("face-shadow")?);
    let drawn = DrawnNeck {
        image: layers[at].image.clone(),
        lit: neck.image.clone(),
        original: originals.get("neck").map(|layer| layer.image.clone()),
    };
    if let Some(original) = originals.get_mut("neck") {
        let lifted = layers[at].image.zip(&neck.image, |&from, &to| (from, to));
        original.image.zip_apply(&lifted, |pixel, &(from, to)| {
            for c in 0..3 {
                let gain = linear_u8(to[c]) / linear_u8(from[c]).max(1e-3);
                pixel[c] = srgb_u8((linear_u8(pixel[c]) * gain).min(1.0));
            }
        });
    }
    layers[at].image = neck.image.clone();
    let mut layer = Layer::new(CAST, shadow.place, shadow.image.clone());
    layer.blend = shadow.blend;
    layer.masks.clone_from(&shadow.masks);
    layers.insert(at + 1, layer);
    Some(drawn)
}

// A nearly opaque cutout over a second cutout darkens just the overlap.
// Keep soft outlines, but make the interiors solid.
fn solidify(layer: &mut Layer) {
    if !layer.plain() {
        return;
    }
    for pixel in layer.image.data_mut() {
        if pixel[3] >= 245 {
            pixel[3] = 255;
        }
    }
    layer.alpha = layer.image.alpha_unit();
}

// Detached paint from an adjacent cut moves with the wrong part. Judge
// overlap by opacity because a resampled edge can extend a few texels.
fn drop_scraps(layer: &mut Layer, neighbours: &[&Layer], fraction: f64) {
    if !layer.plain() || neighbours.is_empty() {
        return;
    }
    let labels = label(&layer.image.map(|pixel| pixel[3] > 0), true);
    if labels.count < 2 {
        return;
    }
    let areas = labels.areas();
    let largest = areas.iter().copied().max().unwrap_or(0);
    let mut mass = vec![(0_u64, 0_u64); labels.count + 1];
    for (y, x, &id) in labels.map.cells() {
        if id == 0 || areas[id as usize - 1] == largest {
            continue;
        }
        let at = layer.centre(y, x);
        let (paint, covered) = &mut mass[id as usize];
        let alpha = u64::from(layer.image[(y, x)][3]);
        *paint += alpha;
        if neighbours.iter().any(|l| l.sample(at) >= 0.5) {
            *covered += alpha;
        }
    }
    let scraps = labels.mask_where(|id| {
        let (paint, covered) = mass[id];
        paint > 0 && covered as f64 >= fraction * paint as f64
    });
    for at in scraps.points() {
        layer.image[at] = [0; 4];
        layer.alpha[at] = 0.0;
    }
}

/// Texels of a sleeve's drawn outline inside its last solid texel.
const OUTLINE: usize = 3;
/// Cover this opaque hides a sleeve's edge outright.
const HIDDEN: f64 = 0.99;

// Two edges meeting exactly expose the background when filtered down.
// Carry the sleeve's touching edge a short way behind the shirt: its soft
// outline moves out and the cloth inside fills the gap, so the edge still
// reads as drawn once a swing shows it.
fn under_shirt(sleeve: &mut Layer, shirt: &Layer) {
    let scale = sleeve.texels_per_unit().x;
    let extra = (shirt.place[2] * 0.015 * scale)
        .ceil()
        .min(sleeve.image.w() as f64 * 0.25) as usize;
    if extra == 0 || !shirt.plain() || !sleeve.plain() {
        return;
    }
    let right = sleeve.place[0] + sleeve.place[2] * 0.5 < shirt.place[0] + shirt.place[2] * 0.5;
    let left = if right { 0 } else { extra };
    let mut padded = sleeve.image.pad(0, 0, left, extra - left, [0; 4]);
    let mut changed = false;
    let step: isize = if right { 1 } else { -1 };
    let width = sleeve.image.w() as isize;
    for y in 0..sleeve.image.h() {
        let row = sleeve.image.row(y);
        let solid = |p: &[u8; 4]| p[3] == 255;
        let edge = if right {
            row.iter().rposition(solid)
        } else {
            row.iter().position(solid)
        };
        let Some(x) = edge else { continue };
        // Offsets `k` count outward from the edge; texels beyond the row
        // are clear.
        let at = |k: isize| x as isize + step * k;
        let texel = |k: isize| {
            let i = at(k);
            if (0..width).contains(&i) {
                row[i as usize]
            } else {
                [0; 4]
            }
        };
        let cover = |k: isize| {
            let point = sleeve.to_canvas(dvec2(at(k) as f64 + 0.5, y as f64 + 0.5));
            shirt.sample(point)
        };
        let reach = (1..=extra as isize)
            .take_while(|&k| cover(k) >= 0.5)
            .count() as isize;
        let mut put = |k: isize, pixel: [u8; 4]| {
            padded[(y, (at(k) + left as isize) as usize)] = pixel;
            changed = true;
        };
        let outline = OUTLINE as isize;
        let inner = texel(-outline);
        if reach == 0 || !solid(&inner) {
            for k in 1..=reach {
                put(k, row[x]);
            }
            continue;
        }
        // Only paint the shirt hides outright is changed. Where the shirt's
        // soft edge shows the sleeve, the last solid texel is repeated.
        let soft = (1..=extra as isize)
            .take_while(|&k| texel(k)[3] > 0)
            .count() as isize;
        let hidden = (1 - outline..=0).all(|k| cover(k) >= HIDDEN);
        let from = if hidden { 1 - outline } else { 1 };
        for k in from..=reach + soft {
            let shown = cover(k) < HIDDEN;
            if k > reach && shown {
                break;
            }
            put(
                k,
                if shown {
                    row[x]
                } else if k <= reach - outline {
                    inner
                } else {
                    texel(k - reach)
                },
            );
        }
    }
    if !changed {
        return;
    }
    sleeve.place[0] -= left as f64 / scale;
    sleeve.place[2] += extra as f64 / scale;
    sleeve.repaint(padded);
}

// Filtering two abutting textures mixes the background into the seam.
// Extend the hidden piece only where the upper one is opaque.
fn under_joint(lower: &mut Layer, upper: &Layer) {
    if !lower.plain() || !upper.plain() {
        return;
    }
    let rows = (lower.place[2] * 0.025 * lower.texels_per_unit().y)
        .ceil()
        .min(0.1 * lower.image.h() as f64) as usize;
    for x in 0..lower.image.w() {
        let Some(start) = (0..lower.image.h()).find(|&y| lower.image[(y, x)][3] == 255) else {
            continue;
        };
        for y in (start.saturating_sub(rows)..start).rev() {
            let at = lower.centre(y, x);
            if upper.sample(at) < 0.99 {
                break;
            }
            lower.image[(y, x)] = lower.image[(start, x)];
            lower.alpha[(y, x)] = 1.0;
        }
    }
}

fn join_segments(layers: &mut [Layer], originals: &mut BTreeMap<String, Layer>) {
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
    for side in crate::rig::frame::SIDES {
        for (lower, upper) in [
            ("shin", "thigh"),
            ("forearm", "upper-arm"),
            ("thigh", "pelvis"),
        ] {
            let upper = if upper == "pelvis" {
                upper.to_owned()
            } else {
                format!("{upper}-{side}")
            };
            let Some(at) = layers.iter().position(|layer| layer.name == upper) else {
                continue;
            };
            let (behind, front) = layers.split_at_mut(at);
            let name = format!("{lower}-{side}");
            if let Some(piece) = behind.iter_mut().find(|layer| layer.name == name) {
                under_joint(piece, &front[0]);
                if let Some(original) = originals.get_mut(&name) {
                    under_joint(original, &front[0]);
                }
            }
        }
    }
    if let Some(at) = layers.iter().position(|l| l.name == "neck") {
        let (behind, front) = layers.split_at_mut(at + 1);
        let head: Vec<_> = front
            .iter()
            .filter(|l| l.plain() && matches!(l.tag.as_str(), "face" | "ears-l" | "ears-r"))
            .collect();
        drop_scraps(&mut behind[at], &head, 0.8);
        if let Some(original) = originals.get_mut("neck") {
            drop_scraps(original, &head, 0.8);
        }
    }
    let Some(at) = layers
        .iter()
        .position(|l| l.name == "torso" && l.tag == "topwear")
    else {
        return;
    };
    let (behind, front) = layers.split_at_mut(at);
    if let Some(neck) = behind.iter().find(|l| l.name == "neck") {
        drop_scraps(&mut front[0], &[neck], 1.0);
        if let Some(original) = originals.get_mut("torso") {
            drop_scraps(original, &[neck], 1.0);
        }
    }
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
    use crate::grid::{Rgb8, Rgba8};
    use crate::parts::tests::complete;
    use crate::rig::fixture::{Points, node, param};
    use crate::rigmeasure::{geometry, textured};
    use crate::{ExpressionArt, Step};
    use serde_json::json;

    #[test]
    fn rejects_combined_garments_and_misplaced_joints() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        for (name, joints, problem) in [
            ("legwear", json!({}), "legwear"),
            ("topwear", json!({}), "topwear"),
            ("thigh-r", json!({"elbow-r":[2,7]}), "elbow-r"),
            ("thigh-r", json!({"hip-r":[301,7]}), "hip-r"),
        ] {
            let mut textures = BTreeMap::new();
            let mut layers = Vec::new();
            let mut parts = complete(crate::rig::frame::tests::portrait().layers);
            let image = Rgba8::new(20, 10, [255; 4]);
            parts.push(Layer::new(name, [0., 0., 10., 20.], image));
            for layer in parts {
                textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
                layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
            }
            let doc = json!({"world":[300,400],"layers":layers,"joints":joints}).to_string();
            let err = Character::from_layer_stack(doc.as_bytes(), &textures, &drawing)
                .unwrap_err()
                .to_string();
            assert!(err.contains(problem) && !err.contains("missing"), "{err}");
        }
    }

    #[test]
    fn hair_and_headwear_turn_at_the_depth_their_map_gives() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in complete(crate::rig::frame::tests::portrait().layers) {
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        let place = [90, 10, 120, 60];
        textures.insert(
            "lock".into(),
            pil::encode_png(&Rgba8::new(60, 120, [35, 30, 50, 255])).unwrap(),
        );
        // A quarter of the texture's resolution.
        for (key, grey) in [("far", 0), ("near", 255)] {
            let map = Rgba8::new(15, 30, [grey, grey, grey, 255]);
            textures.insert(key.into(), pil::encode_png(&map).unwrap());
        }
        let wrong = Rgba8::new(30, 30, [0, 0, 0, 255]);
        textures.insert("wrong".into(), pil::encode_png(&wrong).unwrap());
        let turned = |name: &str, depth: Option<&str>| -> Result<f64> {
            let hair = node(&name.replace(' ', "-")).unwrap();
            let mut layers = layers.clone();
            layers.push(json!({"name":name,"file":"lock","place":place,"hair_depth":depth}));
            let layout = json!({"world":[300,400],"layers":layers}).to_string();
            let model = Character::from_layer_stack(layout.as_bytes(), &textures, &drawing)?
                .build(&ExpressionArt::default())?;
            let pose = [(&param("head_yaw").unwrap(), 30.)];
            let rest = geometry(&model, &[], [&hair]).unwrap();
            let pose = geometry(&model, &pose, [&hair]).unwrap();
            let moved = rest[&hair].iter().zip(&pose[&hair]);
            Ok(moved.map(|(p, q)| q.x - p.x).sum::<f64>() / rest[&hair].len() as f64)
        };
        for name in ["front hair", "headwear"] {
            let [plain, far, near] =
                [None, Some("far"), Some("near")].map(|key| turned(name, key).unwrap());
            assert!(
                far < -5. && near > 5. && plain > far,
                "{name} {far} {plain} {near}"
            );
        }
        let missing = turned("front hair", Some("absent")).unwrap_err();
        let missing = missing.to_string();
        assert!(missing.contains("absent"), "{missing}");
        let stretched = turned("front hair", Some("wrong")).unwrap_err().to_string();
        assert!(stretched.contains("proportions"), "{stretched}");
    }

    #[test]
    fn a_manifest_that_still_names_pictures_of_shut_eyes_is_read_without_them() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in complete(crate::rig::frame::tests::portrait().layers) {
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        let doc = json!({"world":[300,400],"layers":layers,"blinks":["absent",null]});
        let read = Character::from_layer_stack(doc.to_string().as_bytes(), &textures, &drawing);
        assert!(read.is_ok(), "{:?}", read.err());
    }

    #[test]
    fn maps_named_in_the_manifest_reach_the_character() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in complete(crate::rig::frame::tests::portrait().layers) {
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            let mut piece = json!({"name":layer.name,"file":layer.name,"place":layer.place});
            if layer.name == "torso" {
                piece["cloth_sway"] = "cloth".into();
                let [_, _, w, h] = layer.place;
                let cloth = Rgba8::new(h as usize, w as usize, [90, 90, 90, 255]);
                textures.insert("cloth".into(), pil::encode_png(&cloth).unwrap());
            }
            layers.push(piece);
        }
        let lock = Rgba8::new(60, 120, [35, 30, 50, 250]);
        textures.insert("lock".into(), pil::encode_png(&lock).unwrap());
        let ramp = Rgba8::from_fn(15, 30, |y, _| {
            let grey = (y * 255 / 14) as u8;
            [grey, grey, grey, 255]
        });
        textures.insert("ramp".into(), pil::encode_png(&ramp).unwrap());
        let wrong = Rgba8::new(30, 30, [0, 0, 0, 255]);
        textures.insert("wrong".into(), pil::encode_png(&wrong).unwrap());
        let strands = Rgba8::new(80, 60, [255, 0, 0, 255]);
        textures.insert("strands".into(), pil::encode_png(&strands).unwrap());
        let read = |sway: &str| {
            let mut layers = layers.clone();
            let place = [90, 10, 120, 60];
            layers.push(json!({"name":"front hair","file":"lock","place":place,"hair_sway":sway}));
            let layout = json!({"world":[300,400],"layers":layers,"hair_strands":"strands"});
            Character::from_layer_stack(layout.to_string().as_bytes(), &textures, &drawing)
        };
        let character = read("ramp").unwrap();
        assert!(character.hair_strands.is_some());
        assert_eq!(
            character.hair_sway.keys().collect::<Vec<_>>(),
            ["front hair"]
        );
        assert_eq!(character.cloth_sway.keys().collect::<Vec<_>>(), ["torso"]);
        let hair = character.stack.get("front hair").unwrap();
        assert_eq!(hair.image[(30, 60)], [35, 30, 50, 255]);
        let missing = read("absent").unwrap_err().to_string();
        assert!(missing.contains("absent"), "{missing}");
        let stretched = read("wrong").unwrap_err().to_string();
        assert!(
            stretched.contains("hair sway must have the proportions"),
            "{stretched}"
        );
    }

    #[test]
    fn the_cast_is_kept_to_the_neck_and_a_torso_scrap_on_it_is_dropped() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        let skin = |h, w, alpha| Rgba8::new(h, w, [230, 190, 170, alpha]);
        // The first rows of the torso float on the neck, apart from the rest.
        let torso = Rgba8::from_fn(110, 120, |y, x| match y {
            0..4 if (50..70).contains(&x) => [230, 190, 170, 255],
            0..10 => [0; 4],
            _ => [90, 80, 70, 255],
        });
        let mut portrait = crate::rig::frame::tests::portrait().layers;
        portrait.retain(|layer| layer.name != "torso");
        portrait.insert(
            1,
            Layer::new("neck", [135., 150., 30., 40.], skin(40, 30, 255)),
        );
        portrait.insert(
            2,
            Layer::new("neck-shadow", [137., 158., 26., 14.], skin(14, 26, 120)),
        );
        portrait.push(Layer::new("torso", [90., 170., 120., 110.], torso));
        for layer in complete(portrait) {
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        let layout = json!({"world":[300,400],"layers":layers}).to_string();
        let project = Character::from_layer_stack(layout.as_bytes(), &textures, &drawing)
            .unwrap()
            .build_project("test", &ExpressionArt::default())
            .unwrap();
        let model = &project.models.values().next().unwrap().model;
        let cast = node("neck-shadow").unwrap();
        let catchlight_core::ModelNodeKind::Part(part) = &model.node(&cast).unwrap().kind else {
            panic!("the cast is a part");
        };
        let sources: Vec<_> = part
            .masks()
            .iter()
            .map(|mask| mask.source().as_str())
            .collect();
        assert_eq!(sources, ["neck"]);
        // Wide enough to cover the neck after sliding half its width either way.
        let (_, alpha) = textured(model, &cast).unwrap();
        assert!(alpha.w() >= 56, "{}", alpha.w());
        let (_, alpha) = textured(model, &node("torso").unwrap()).unwrap();
        assert_eq!((alpha[(2, 60)], alpha[(12, 60)]), (0, 255));
    }

    #[test]
    fn a_cast_painted_on_the_neck_is_lifted_and_follows_the_head() {
        use crate::rig::material::bind;
        use crate::rigmeasure::mesh;

        let mut portrait = crate::rig::frame::tests::portrait().layers;
        // The face's oval ends at y = 160.
        let jaw = |x: f64| 100.0 + 60.0 * (1.0 - ((x - 150.0) / 50.0).powi(2)).sqrt();
        let neck = Rgba8::from_fn(90, 50, |y, x| {
            let depth = y as f64 + 120.5 - jaw(x as f64 + 125.5);
            let light = if depth < 12.0 { 0.7 } else { 1.0 };
            let [r, g, b] = [230.0, 190.0, 170.0].map(|c| (c * light) as u8);
            [r, g, b, 255]
        });
        let drawn = neck.clone();
        portrait.insert(1, Layer::new("neck", [125., 120., 50., 90.], neck));
        let mut page = Rgb8::new(400, 300, [255; 3]);
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in &complete(portrait) {
            let [x, y, _, _] = layer.place.map(|v| v as usize);
            for (row, column, &[r, g, b, a]) in layer.image.cells() {
                if a > 127 {
                    page[(y + row, x + column)] = [r, g, b];
                }
            }
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        let drawing = pil::encode_rgb_png(&page).unwrap();
        let layout = json!({"world":[300,400],"layers":layers}).to_string();
        let character =
            Character::from_layer_stack(layout.as_bytes(), &textures, &drawing).unwrap();
        let kept = character.clone().without(Step::NeckShadow).stack;
        assert!(kept.piece(CAST).is_none());
        assert_eq!(kept.piece("neck").unwrap().image, drawn);
        let neck = |edit: fn(&mut Layer)| {
            let mut own = character.clone();
            let edit = |layers: &mut Vec<Layer>| {
                edit(layers.iter_mut().find(|l| l.name == "neck").unwrap());
            };
            own.edit_layers(edit).unwrap();
            let edited = own.layers().iter().find(|l| l.name == "neck");
            let edited = edited.unwrap().image.clone();
            let kept = own.without(Step::NeckShadow).stack;
            (edited, kept.piece("neck").unwrap().image.clone())
        };
        let (_, kept) = neck(|neck| {
            neck.repaint(Rgba8::from_fn(90, 50, |y, x| {
                if y > 80 {
                    [9, 9, 9, 255]
                } else {
                    neck.image[(y, x)]
                }
            }));
        });
        assert!(kept.cells().all(|(y, x, pixel)| {
            *pixel
                == if y > 80 {
                    [9, 9, 9, 255]
                } else {
                    drawn[(y, x)]
                }
        }));
        let (edited, kept) = neck(|neck| neck.repaint(Rgba8::new(30, 20, [9, 9, 9, 255])));
        assert_eq!(edited, kept);
        let project = character.build_project("test", &ExpressionArt::default());
        let project = project.unwrap();
        let model = &project.models.values().next().unwrap().model;
        let cast = node("neck-shadow").unwrap();
        let catchlight_core::ModelNodeKind::Part(part) = &model.node(&cast).unwrap().kind else {
            panic!("the cast is a part");
        };
        assert_eq!(part.masks()[0].source().as_str(), "neck");
        let rest = geometry(model, &[], [&cast]).unwrap();
        let under_chin = [dvec2(0., 34.)];
        let track = bind(&rest[&cast], &mesh(model, &cast).unwrap().tris, &under_chin);
        let chest = node("neck-shadow-chest").unwrap();
        let catchlight_core::ModelNodeKind::Part(part) = &model.node(&chest).unwrap().kind else {
            panic!("the cast on the chest is a part");
        };
        let receivers: Vec<_> = part.masks().iter().map(|m| m.source().as_str()).collect();
        assert_eq!(receivers, ["torso", "neck"]);
        let mut puppet = catchlight_core::Puppet::new(model);
        let pitch = param("head_pitch").unwrap();
        let mut shown = |nod| {
            puppet.set_param_value(&pitch, nod);
            puppet.tick(model, 1.0 / 60.0);
            [&cast, &chest].map(|id| puppet.opacity(puppet.node_idx(id).unwrap()).unwrap())
        };
        assert_eq!(shown(0.0), [1.0, 0.0]);
        assert_eq!(shown(-30.0), [0.0, 1.0]);

        let yaw = param("head_yaw").unwrap();
        for turn in [-30., 30.] {
            let posed = geometry(model, &[(&yaw, turn)], [&cast]).unwrap();
            let moved = track.evaluate(&posed[&cast])[0].unwrap() - under_chin[0];
            assert!(
                moved.x * turn > 0.0 && moved.x.abs() > 2.0,
                "{turn} {moved}"
            );
        }
    }

    #[test]
    fn the_neck_of_a_bust_stays_under_the_cheeks_on_a_turn_and_tilt() {
        use crate::rig::material::bind;
        use crate::rigmeasure::mesh;

        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        let mut portrait = crate::rig::frame::tests::portrait().layers;
        portrait.retain(|l| !matches!(l.name.as_str(), "torso" | "pelvis" | "mouth"));
        // The shoulders flare well beyond the cheeks. Only one of the
        // detached pieces of skin lies under an ear.
        let neck = Rgba8::from_fn(105, 124, |y, x| match (y, x) {
            (20.., 25..99) | (85.., 13..) | (10..17, 110..118) | (92..99, 3..9) => {
                [180, 125, 95, 255]
            }
            _ => [0; 4],
        });
        portrait.insert(1, Layer::new("neck", [88., 85., 124., 105.], neck));
        for layer in complete(portrait) {
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        let layout = json!({"world":[300,400],"layers":layers}).to_string();
        let project = Character::from_layer_stack(layout.as_bytes(), &textures, &drawing)
            .unwrap()
            .build_project("test", &ExpressionArt::default())
            .unwrap();
        let model = &project.models.values().next().unwrap().model;
        let parts = ["neck", "face", "ears-l"].map(|name| node(name).unwrap());
        let (_, alpha) = textured(model, &parts[0]).unwrap();
        let start = alpha.h() - 105;
        assert_eq!((alpha[(start + 13, 114)], alpha[(start + 95, 5)]), (0, 255));

        // The first two points sit under the cheeks. The third lies at
        // the centre of the ear and in the hair immediately behind it.
        // The last two sit on the flared shoulders just beyond the neck.
        let points = [
            dvec2(-34., 79.),
            dvec2(34., 79.),
            dvec2(51., 100.),
            dvec2(-40., 22.),
            dvec2(40., 22.),
        ];
        let rest = geometry(model, &[], &parts).unwrap();
        let tracks = parts
            .each_ref()
            .map(|id| bind(&rest[id], &mesh(model, id).unwrap().tris, &points));
        let hair = Points::on(model, "back-hair", &points[..3]).unwrap();
        let [yaw, pitch, roll] = ["head_yaw", "head_pitch", "head_roll"].map(|s| param(s).unwrap());
        for turn in [-30., 30.] {
            for nod in [-30., 0., 30.] {
                let pose = [(&yaw, turn), (&pitch, nod), (&roll, -turn)];
                let posed = geometry(model, &pose, &parts).unwrap();
                let [neck, skin, ear] =
                    std::array::from_fn(|i| tracks[i].evaluate(&posed[&parts[i]]));
                let hair = hair.posed(model, &pose).unwrap();
                for i in 3..5 {
                    assert!(neck[i].unwrap().distance(points[i]) < 0.5);
                }
                if turn > 0.0 {
                    // This ear slips in behind the cheek, and the hair does not.
                    let slipped = hair[2] - ear[2].unwrap();
                    let kept = (0.0..12.0).contains(&slipped.x) && slipped.length() < 12.0;
                    assert!(kept, "{turn} {nod}: {slipped}");
                }
                for i in 0..2 {
                    let root = skin[i].unwrap().distance(hair[i]);
                    assert!(root < 12.0, "{turn} {nod} {i}: {root}");
                }
                // The neck follows less far than the cheek in front of it, and
                // never comes out beyond the one that turns away.
                let face = &parts[1];
                let far = neck[usize::from(turn > 0.0)].unwrap();
                let tris = &mesh(model, face).unwrap().tris;
                let under = bind(&posed[face], tris, &[far]).evaluate(&posed[face]);
                assert!(under[0].is_some(), "{turn} {nod}: {far}");
            }
        }
    }

    #[test]
    fn a_sleeve_edge_carried_under_the_shirt_keeps_its_drawn_outline() {
        const SOFT: [u8; 4] = [20, 20, 20, 128];
        const INK: [u8; 4] = [20, 20, 20, 255];
        const CLOTH: [u8; 4] = [100, 100, 150, 255];
        let shirt = Layer::new("torso", [0.0, 0.0, 150.0, 40.0], Rgba8::new(40, 150, CLOTH));
        let image = Rgba8::from_fn(40, 60, |_, x| match x {
            0 => SOFT,
            1..=3 => INK,
            _ => CLOTH,
        });
        let mut sleeve = Layer::new("upper-arm-l", [140.0, 0.0, 60.0, 40.0], image);
        under_shirt(&mut sleeve, &shirt);
        assert_eq!(sleeve.place, [137.0, 0.0, 63.0, 40.0]);
        for y in [0, 39] {
            let row = sleeve.image.row(y);
            // The soft outline moved three texels out, with cloth behind it
            // in place of a solid run of ink.
            assert_eq!(&row[..7], &[SOFT, INK, INK, INK, CLOTH, CLOTH, CLOTH]);
            assert_eq!(sleeve.alpha[(y, 0)], 128.0 / 255.0);
        }
    }

    #[test]
    fn an_arm_in_one_or_two_pieces_bends_like_three_but_less_at_its_cuts() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let joints = json!({"shoulder-l":[222,190],"elbow-l":[222,235],"wrist-l":[222,275]});
        let controls = ["shoulder_left_swing", "elbow_left_bend", "wrist_left_bend"];
        let turned = |arm: &[(&str, [f64; 4])]| {
            let mut textures = BTreeMap::new();
            let mut layers = Vec::new();
            let mut parts = complete(crate::rig::frame::tests::portrait().layers);
            for &(name, place) in arm {
                let image = Rgba8::new(place[3] as usize, place[2] as usize, [90, 80, 70, 255]);
                parts.insert(0, Layer::new(name, place, image));
            }
            for layer in parts {
                textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
                layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
            }
            let layout = json!({"world":[300,400],"layers":layers,"joints":joints}).to_string();
            let model = Character::from_layer_stack(layout.as_bytes(), &textures, &drawing)
                .unwrap()
                .build(&ExpressionArt::default())
                .unwrap();
            let hand = node("hand-l").unwrap();
            let rest = geometry(&model, &[], [&hand]).unwrap();
            let tip = (0..rest[&hand].len())
                .min_by(|&a, &b| rest[&hand][a].y.total_cmp(&rest[&hand][b].y))
                .unwrap();
            controls.map(|control| {
                let pose = [(&param(control).unwrap(), 1.0)];
                let posed = geometry(&model, &pose, [&hand]).unwrap();
                posed[&hand][tip].distance(rest[&hand][tip])
            })
        };
        let hand = ("hand-l", [212., 275., 20., 25.]);
        let three = turned(&[
            ("upper-arm-l", [212., 180., 20., 55.]),
            ("forearm-l", [212., 235., 20., 40.]),
            hand,
        ]);
        let two = turned(&[("arm-l", [212., 180., 20., 95.]), hand]);
        let one = turned(&[("arm-l", [212., 180., 20., 120.])]);
        let alike = |a: f64, b: f64| (a - b).abs() < 0.15 * a;
        let slight = |a: f64, b: f64| b > 0.2 * a && b < 0.5 * a;
        assert!(
            alike(three[0], two[0]) && alike(three[0], one[0]),
            "{three:?} {two:?} {one:?}"
        );
        assert!(
            slight(three[1], two[1]) && slight(three[1], one[1]),
            "{three:?} {two:?} {one:?}"
        );
        assert!(
            alike(three[2], two[2]) && slight(three[2], one[2]),
            "{three:?} {two:?} {one:?}"
        );
    }

    #[test]
    fn joints_carry_their_children_and_each_layer_of_hair_has_strands_of_its_own() {
        let drawing = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let cloth = pil::encode_png(&Rgba8::new(50, 20, [35, 30, 50, 250])).unwrap();
        let drawn = pil::encode_png(&Rgba8::new(50, 20, [15, 10, 30, 250])).unwrap();
        let mut textures =
            BTreeMap::from([("cloth".to_owned(), cloth), ("drawn".to_owned(), drawn)]);
        let shin = Rgba8::from_fn(55, 32, |y, x| {
            if y >= 6 || x < 3 {
                [35, 30, 50, 255]
            } else {
                [0; 4]
            }
        });
        textures.insert("shin".into(), pil::encode_png(&shin).unwrap());
        let mut layers = Vec::new();
        for layer in complete(crate::rig::frame::tests::portrait().layers) {
            if layer.tag == "topwear" {
                continue;
            }
            textures.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
            layers.push(json!({"name":layer.name,"file":layer.name,"place":layer.place}));
        }
        for (name, tag, place) in [
            ("upper-arm-r", "topwear", [70, 180, 20, 50]),
            ("torso", "topwear", [90, 180, 120, 100]),
            ("forearm-r", "topwear", [69, 222, 19, 52]),
            ("hand-r", "handwear-r", [67, 269, 20, 24]),
            ("front hair", "front hair", [90, 10, 120, 55]),
            ("side-hair-l", "side hair", [198, 65, 20, 100]),
            ("side-hair-r", "side hair", [84, 65, 20, 100]),
            ("foot-l", "footwear-l", [155, 375, 38, 22]),
            ("fringe", "front hair", [110, 40, 80, 30]),
            ("ponytail", "back hair", [50, 40, 20, 110]),
            ("thigh-l", "trouser-l", [155, 285, 32, 60]),
            ("shin-l", "trouser-l", [155, 330, 32, 55]),
        ] {
            let original = (name == "upper-arm-r").then_some("drawn");
            let file = if name == "shin-l" { "shin" } else { "cloth" };
            layers.push(json!({"name":name,"file":file,"drawn":original,"place":place,"tag":tag}));
        }
        let joints = json!({"shoulder-r":[83,190],"elbow-r":[72,231],"wrist-r":[80,271],
            "hip-l":[167,292],"knee-l":[173,339],"ankle-l":[170,379]});
        for shin_behind in [false, true] {
            let layout = json!({"world":[300,400],"layers":layers,"joints":joints}).to_string();
            let mut project = Character::from_layer_stack(layout.as_bytes(), &textures, &drawing)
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
            let names = [
                "upper-arm-r",
                "forearm-r",
                "hand-r",
                "thigh-l",
                "shin-l",
                "foot-l",
                "torso",
                "back-hair-strand-1",
                "ponytail-strand-1",
                "side-hair-l-strand-1",
                "side-hair-r-strand-1",
            ];
            let ids = names.map(|name| node(name).unwrap());
            let rest = geometry(model, &[], &ids).unwrap();
            for (control, moving) in [
                ("shoulder_right_swing", 0..3),
                ("elbow_right_bend", 1..3),
                ("wrist_right_bend", 2..3),
                ("leg_left_swing", 3..6),
                ("knee_left_bend", 4..6),
                ("ankle_left_bend", 5..6),
                ("back_hair_strand_1_lift", 7..8),
                ("ponytail_strand_1_lift", 8..9),
                ("side_hair_left_strand_1_lift", 9..10),
                ("side_hair_right_strand_1_lift", 10..11),
            ] {
                let pose = geometry(model, &[(&param(control).unwrap(), 1.0)], &ids).unwrap();
                for (i, id) in ids.iter().enumerate() {
                    let moved = rest[id]
                        .iter()
                        .zip(&pose[id])
                        .any(|(p, q)| p.distance(*q) > 0.01);
                    // Strands that touch take each other along.
                    let along = i > 6 && moving.start > 6 && !moving.contains(&i);
                    assert!(along || moved == moving.contains(&i), "{control} on {id}");
                }
            }
            let shin = &ids[4];
            let (_, alpha) = textured(model, shin).unwrap();
            assert_eq!(alpha[(5, 15)], if shin_behind { 255 } else { 0 });
            let bent = geometry(model, &[(&param("knee_left_bend").unwrap(), 1.)], [shin]).unwrap();
            let cap = rest[shin]
                .iter()
                .zip(&bent[shin])
                .filter(|(p, _)| p.y > -138.)
                .collect::<Vec<_>>();
            assert!(!cap.is_empty() && cap.iter().all(|(p, q)| p.distance(**q) < 0.2));
            let arm = geometry(
                model,
                &[
                    (&param("elbow_right_bend").unwrap(), 1.),
                    (&param("wrist_right_bend").unwrap(), 1.),
                ],
                &ids[..3],
            )
            .unwrap();
            // The model is centred and Y-up. Both off-centre pivots must travel with the arm.
            let turn = |p: DVec2, anchor: DVec2, degrees: f64| {
                anchor + DVec2::from_angle(degrees.to_radians()).rotate(p - anchor)
            };
            let hand = &ids[2];
            for (&p, &q) in rest[hand].iter().zip(&arm[hand]) {
                let expected = turn(turn(p, dvec2(-70., -71.), 18.), dvec2(-78., -31.), 35.);
                assert!(
                    q.distance(expected) < 0.1,
                    "{p} moved to {q} instead of {expected}"
                );
            }
            let (sleeve, torso) = (&ids[0], &ids[6]);
            let weld = &model.welds()[0];
            assert_eq!((weld.a(), weld.b()), (torso, sleeve));
            let stitches = weld.resolve(model);
            assert!(stitches.len() >= 3, "{stitches:?}");
            let mut unwelded = model.clone();
            unwelded.set_welds(Vec::new()).unwrap();
            for (control, value) in [("shoulder_right_swing", 1.), ("body_roll", 10.)] {
                let pose = [(&param(control).unwrap(), value)];
                let gap = |model| {
                    let posed = geometry(model, &pose, [sleeve, torso]).unwrap();
                    let apart = stitches.iter().map(|s| {
                        posed[torso][s.a_vert as usize].distance(posed[sleeve][s.b_vert as usize])
                    });
                    apart.fold(0., f64::max)
                };
                // The seam holds the sleeve; the weld closes what is left.
                assert!(gap(&unwelded) < 1.5, "{control}: {}", gap(&unwelded));
                assert!(gap(model) < 1e-3, "{control}: {}", gap(model));
            }
            // The sleeve is split around the torso, and its parts together
            // paint all of it.
            let alpha = |name| textured(model, &node(name).unwrap()).unwrap().1;
            let (behind, front) = (alpha("upper-arm-r"), alpha("upper-arm-r-front"));
            let row = behind.row(25).iter().zip(front.row(25));
            assert!(behind.w() > 20 && row.into_iter().all(|(&a, &b)| a.max(b) == 255));
            let end = layers.len();
            layers.swap(end - 1, end - 2);
            layers.swap(end - 10, end - 9);
        }
    }
}
