use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Result, RigError};
use crate::grid::{Rgb, Rgba8, Window};
use crate::layers::{Cover, Layers, Part, Region};
use crate::ops::filter::gaussian;
use crate::ops::label::label;
use crate::ops::{pil, sample};
use crate::psd::{self, MAX_PIXELS, MAX_SIDE};
use crate::tags;

const TUCK_BLUR: f64 = 0.0015;
const PAIRED: [&str; 6] = [
    "eyewhite", "eyebrow", "eyelash", "irides", "ears", "handwear",
];

const EXTRAS: [(&str, &str); 5] = [
    ("src_img.png", "drawing"),
    ("head.png", "head"),
    ("mouth-sheet.png", "mouth_sheet"),
    ("closed-eyes.png", "closed_eyes"),
    ("head-graph.png", "head_graph"),
];

/// Each layer's PNG, by its name in the info.
pub type LayerImages = BTreeMap<String, Vec<u8>>;

#[derive(Debug, Clone)]
pub enum Export {
    Psd(Vec<u8>),
    Optimized {
        info: Vec<u8>,
        images: BTreeMap<String, Vec<u8>>,
    },
}

#[derive(Debug, Clone)]
pub struct SeeThrough {
    pub export: Export,
    pub drawing: Option<Vec<u8>>,
    pub head: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct Info {
    parts: serde_json::Map<String, serde_json::Value>,
    frame_size: [usize; 2],
}

#[derive(Deserialize)]
struct InfoPart {
    xyxy: [i32; 4],
    depth_median: f64,
}

struct Raw {
    name: String,
    left: i32,
    top: i32,
    pixels: Rgba8,
}

fn source(message: impl Into<String>) -> RigError {
    RigError::Source(message.into())
}

impl SeeThrough {
    pub fn read(path: &Path) -> Result<Self> {
        let path = locate(path)?;
        let mut layers = BTreeSet::new();
        let (export, beside) = if path.is_dir() {
            let info = fs::read(path.join("info.json"))?;
            let mut images = BTreeMap::new();
            for name in Self::image_names(&info)? {
                let bytes = fs::read(path.join(format!("{name}.png")))
                    .map_err(|error| source(format!("{name}.png: {error}")))?;
                images.insert(name, bytes);
            }
            let beside = match path.parent() {
                Some(parent) if path.ends_with("optimized") => parent.to_path_buf(),
                _ => {
                    layers.extend(images.keys().map(|name| format!("{name}.png")));
                    path
                }
            };
            (Export::Optimized { info, images }, beside)
        } else {
            (Export::Psd(fs::read(&path)?), path.with_extension(""))
        };
        let optional = |name: &str| {
            let file = beside.join(name);
            (!layers.contains(name) && file.is_file())
                .then(|| fs::read(file))
                .transpose()
        };
        Ok(Self {
            export,
            drawing: optional("src_img.png")?,
            head: optional("head.png")?,
        })
    }

    /// Writes a layer folder as [`Self::read`] takes it: the layers under
    /// `optimized`, the pictures that go with them beside it.
    pub fn write(&self, folder: &Path) -> Result<()> {
        let Export::Optimized { info, images } = &self.export else {
            return Err(source("only a layer folder can be written"));
        };
        let layers = folder.join("optimized");
        fs::create_dir_all(&layers)?;
        fs::write(layers.join("info.json"), info)?;
        for (name, bytes) in images {
            fs::write(layers.join(format!("{name}.png")), bytes)?;
        }
        for (name, bytes) in [("src_img.png", &self.drawing), ("head.png", &self.head)] {
            if let Some(bytes) = bytes {
                fs::write(folder.join(name), bytes)?;
            }
        }
        Ok(())
    }

    /// The export as a layer folder's `info.json` and its images. A PSD's
    /// layers are cropped to what they draw, and its empty ones left out.
    pub fn optimized(&self) -> Result<(Vec<u8>, LayerImages)> {
        let bytes = match &self.export {
            Export::Optimized { info, images } => return Ok((info.clone(), images.clone())),
            Export::Psd(bytes) => bytes,
        };
        let psd = psd::read(bytes)?;
        let count = psd.layers.len().max(1) as f64;
        let mut parts = serde_json::Map::new();
        let mut images = BTreeMap::new();
        for (index, layer) in psd.layers.iter().enumerate() {
            let Some(window) = layer.pixels.bounds_where(|pixel| pixel[3] > 0) else {
                continue;
            };
            if images.contains_key(&layer.name) {
                return Err(source(format!("duplicate PSD layer {:?}", layer.name)));
            }
            let (left, top) = (i64::from(layer.left), i64::from(layer.top));
            let xyxy = [
                left + window.x0 as i64,
                top + window.y0 as i64,
                left + window.x1 as i64,
                top + window.y1 as i64,
            ];
            // The PSD lists its layers back to front.
            let depth = 1.0 - index as f64 / count;
            parts.insert(
                layer.name.clone(),
                serde_json::json!({ "xyxy": xyxy, "depth_median": depth }),
            );
            images.insert(
                layer.name.clone(),
                pil::encode_png(&layer.pixels.crop(window))?,
            );
        }
        let info = serde_json::json!({ "frame_size": [psd.height, psd.width], "parts": parts });
        let info = serde_json::to_vec_pretty(&info)?;
        Self::image_names(&info)?;
        Ok((info, images))
    }

    pub fn image_names(info: &[u8]) -> Result<Vec<String>> {
        let info: Info = serde_json::from_slice(info)?;
        let names: Vec<String> = info.parts.into_iter().map(|(name, _)| name).collect();
        match names
            .iter()
            .find(|name| matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\']))
        {
            Some(name) => Err(source(format!("invalid part name {name:?}"))),
            None => Ok(names),
        }
    }

    pub fn layers(&self) -> Result<Layers> {
        let (width, height, raw) = match &self.export {
            Export::Psd(bytes) => {
                let psd = psd::read(bytes)?;
                let raw = psd
                    .layers
                    .into_iter()
                    .map(|layer| Raw {
                        name: layer.name,
                        left: layer.left,
                        top: layer.top,
                        pixels: layer.pixels,
                    })
                    .collect();
                (psd.width, psd.height, raw)
            }
            Export::Optimized { info, images } => optimized(info, images)?,
        };
        let mut parts = parts(width, raw)?;
        let garments = raise_front_hair(&mut parts);
        let mut layers = Layers {
            width,
            height,
            parts,
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        };
        if let Some(bytes) = &self.drawing {
            let drawing = pil::decode_rgba(bytes)?;
            if drawing.shape() != (height, width) {
                let (h, w) = drawing.shape();
                return Err(source(format!(
                    "the original drawing is {w}x{h}, but the layers are {width}x{height}"
                )));
            }
            layers.source = Some(pil::on_white(&drawing));
            tuck_hair(&mut layers, &garments);
            layers.mattes = layers
                .parts
                .iter()
                .map(|part| {
                    let matte = Cover::new(&layers.canvas_alpha(&[&part.name]));
                    (part.name.clone(), matte)
                })
                .collect();
            if let Some(bytes) = &self.head {
                layers.head = Some(pil::decode_rgba(bytes)?)
                    .filter(|head| head.shape() == (height, width))
                    .filter(|head| head.data().iter().any(|pixel| pixel[3] < 255));
            }
        }
        Ok(layers)
    }
}

pub fn attachments(names: &[String]) -> Result<Vec<(String, usize)>> {
    let split = |name: &str| -> (String, String) {
        let name = name.replace('\\', "/");
        match name.rsplit_once('/') {
            Some((folder, file)) => (folder.to_owned(), file.to_owned()),
            None => (String::new(), name),
        }
    };
    let files: Vec<(String, String)> = names.iter().map(|name| split(name)).collect();
    let psds: Vec<usize> = (0..files.len())
        .filter(|&index| {
            let file = files[index].1.to_lowercase();
            file.ends_with(".psd") && !file.ends_with("_depth.psd")
        })
        .collect();
    let optimized = |folder: &str| folder == "optimized" || folder.ends_with("/optimized");
    let info = (0..files.len())
        .filter(|&index| files[index].1 == "info.json")
        .max_by_key(|&index| optimized(&files[index].0));
    let nested = info.filter(|&index| optimized(&files[index].0));
    let mut out = Vec::new();
    let beside = match (
        nested.or_else(|| info.filter(|_| psds.is_empty())),
        psds.as_slice(),
    ) {
        (Some(info), _) => {
            let folder = &files[info].0;
            let beside = if optimized(folder) {
                split(folder).0
            } else {
                folder.clone()
            };
            out.push(("info".to_owned(), info));
            for (index, (at, file)) in files.iter().enumerate() {
                let Some(layer) = file.strip_suffix(".png") else {
                    continue;
                };
                let loose = *folder == beside && EXTRAS.iter().any(|(name, _)| name == file);
                if at == folder && !loose && !layer.ends_with("_depth") {
                    out.push((format!("texture:{layer}"), index));
                }
            }
            beside
        }
        (None, &[psd]) => {
            out.push(("psd".to_owned(), psd));
            let (folder, file) = &files[psd];
            let stem = &file[..file.len() - ".psd".len()];
            let named = if folder.is_empty() {
                stem.to_owned()
            } else {
                format!("{folder}/{stem}")
            };
            if files.iter().any(|(at, _)| *at == named) {
                named
            } else {
                folder.clone()
            }
        }
        (None, []) => return Err(source("expected a colour PSD or a folder with info.json")),
        (None, _) => return Err(source("expected one colour PSD")),
    };
    for (file, attachment) in EXTRAS {
        if let Some(index) = files
            .iter()
            .position(|(at, name)| *at == beside && name == file)
        {
            out.push((attachment.to_owned(), index));
        }
    }
    Ok(out)
}

fn locate(path: &Path) -> Result<PathBuf> {
    if !path.is_dir() {
        let psd = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("psd"));
        return if psd {
            Ok(path.to_path_buf())
        } else {
            Err(source(format!(
                "{}: expected an optimized directory or a colour PSD",
                path.display()
            )))
        };
    }
    let nested = path.join("optimized");
    if nested.join("info.json").is_file() {
        return Ok(nested);
    }
    let manifest = path.join("info.json");
    let named = path.file_name().is_some_and(|name| name == "optimized");
    if named && manifest.is_file() {
        return Ok(path.to_path_buf());
    }
    let mut sibling = path.as_os_str().to_owned();
    sibling.push(".psd");
    let sibling = PathBuf::from(sibling);
    if sibling.is_file() {
        return Ok(sibling);
    }
    if manifest.is_file() && serde_json::from_slice::<Info>(&fs::read(&manifest)?).is_ok() {
        return Ok(path.to_path_buf());
    }
    Err(source(format!(
        "{}: expected a completed optimized/info.json or a colour PSD",
        path.display()
    )))
}

fn optimized(info: &[u8], images: &BTreeMap<String, Vec<u8>>) -> Result<(usize, usize, Vec<Raw>)> {
    SeeThrough::image_names(info)?;
    let info: Info = serde_json::from_slice(info)?;
    let [height, width] = info.frame_size;
    if !(1..=MAX_SIDE).contains(&height) || !(1..=MAX_SIDE).contains(&width) {
        return Err(source("frame_size needs a usable height and width"));
    }
    let mut rows = Vec::new();
    let mut total = 0;
    for (name, value) in info.parts {
        let part: InfoPart =
            serde_json::from_value(value).map_err(|error| source(format!("{name}: {error}")))?;
        let bytes = images
            .get(&name)
            .ok_or_else(|| source(format!("{name}.png is missing")))?;
        let pixels = pil::decode_rgba(bytes)?;
        let [left, top, right, bottom] = part.xyxy;
        let size = (
            i64::from(bottom) - i64::from(top),
            i64::from(right) - i64::from(left),
        );
        if size != (pixels.h() as i64, pixels.w() as i64) {
            return Err(source(format!("{name}: expected a crop matching xyxy")));
        }
        total += pixels.data().len();
        if total > MAX_PIXELS {
            return Err(source("the layers are too large"));
        }
        rows.push((
            part.depth_median,
            Raw {
                name,
                left,
                top,
                pixels,
            },
        ));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    Ok((width, height, rows.into_iter().map(|row| row.1).collect()))
}

fn parts(width: usize, raw: Vec<Raw>) -> Result<Vec<Part>> {
    let axis = raw
        .iter()
        .filter(|layer| tags::norm(&layer.name) == "face")
        .find_map(|layer| {
            let window = layer.pixels.map(|pixel| pixel[3] > 0).bounds()?;
            Some(f64::from(layer.left) + (window.x0 + window.x1) as f64 / 2.0)
        })
        .unwrap_or(width as f64 / 2.0);
    let mut parts: Vec<Part> = Vec::new();
    for layer in raw {
        let tag = tags::norm(match layer.name.as_str() {
            "hairf" => "front hair",
            "hairb" => "back hair",
            "browl" => "eyebrow-l",
            "browr" => "eyebrow-r",
            name => name,
        });
        for (name, pixels) in sides(tag, layer.pixels, f64::from(layer.left), axis) {
            let Some(window) = pixels.map(|pixel| pixel[3] > 0).bounds() else {
                continue;
            };
            if parts.iter().any(|part| part.name == name) {
                return Err(source(format!("duplicate See-through layer {name:?}")));
            }
            parts.push(part(name, layer.left, layer.top, &pixels, window));
        }
    }
    if parts.iter().all(|part| part.name != "face") {
        return Err(source("the V3 export needs a visible face layer"));
    }
    Ok(parts)
}

/// See-through sometimes measures the fringe as farther away than the face.
/// Returns the garments the hair was moved over.
fn raise_front_hair(parts: &mut [Part]) -> Vec<String> {
    let at = |name: &str| parts.iter().position(|part| part.name == name);
    let (Some(hair), Some(face)) = (at("front hair"), at("face")) else {
        return Vec::new();
    };
    let Some(top) = parts.iter().rposition(|part| on_face(&part.name)) else {
        return Vec::new();
    };
    if hair > face {
        return Vec::new();
    }
    parts[hair..=top].rotate_left(1);
    parts[hair..top]
        .iter()
        .filter(|part| region(&part.name) == Region::Body)
        .map(|part| part.name.clone())
        .collect()
}

/// Hides the raised hair where the drawing shows the garment instead.
fn tuck_hair(layers: &mut Layers, garments: &[String]) {
    let (Some(source), Some(hair)) = (&layers.source, layers.get("front hair")) else {
        return;
    };
    if garments.is_empty() {
        return;
    }
    let drawn = source.map(|p| p.map(|v| f32::from(v) / 255.0));
    let passed = layers.parts.iter().filter(|p| garments.contains(&p.name));
    let (garment, cover) = layers.composite(passed, [1.0; 3]);
    let colour = layers.canvas_rgb(hair);
    let alpha = layers.canvas_alpha(&["front hair"]);
    let both = alpha.zip(&cover, |&a, &c| f32::from(u8::from(a > 0.5 && c > 0.5)));
    let off = |paint: &Rgb| {
        drawn.zip(paint, |drawn, paint| {
            (0..3).map(|c| (drawn[c] - paint[c]).abs()).sum::<f32>()
        })
    };
    let mut closer = off(&colour).zip(&off(&garment), |hair, garment| hair - garment);
    closer.zip_apply(&both, |closer, &both| *closer *= both);
    let sigma = TUCK_BLUR * layers.height as f64;
    let near = gaussian(&both, sigma);
    let hidden = gaussian(&closer, sigma)
        .zip(&near, |&closer, &near| closer > 0.0 && near > 1e-3)
        .zip(&cover, |&hidden, &cover| hidden && cover > 0.5);
    let keep = gaussian(&hidden.to_gray(), 1.0).zip(&cover, |hidden, cover| 1.0 - hidden * cover);
    let keep = hair.sample_canvas(&keep);
    if let Some(hair) = layers.get_mut("front hair") {
        hair.image.zip_apply(&keep, |pixel, keep| {
            let alpha = f32::from(pixel[3]) * keep;
            pixel[3] = alpha.round_ties_even().clamp(0.0, 255.0) as u8;
        });
    }
}

fn on_face(tag: &str) -> bool {
    let base = tag.strip_suffix("-l").or_else(|| tag.strip_suffix("-r"));
    matches!(
        base.unwrap_or(tag),
        "face" | "irides" | "eyebrow" | "eyewhite" | "eyelash" | "nose" | "mouth"
    )
}

fn part(name: String, left: i32, top: i32, pixels: &Rgba8, window: Window) -> Part {
    let place = [
        f64::from(left) + window.x0 as f64,
        f64::from(top) + window.y0 as f64,
        window.w() as f64,
        window.h() as f64,
    ];
    let mut part = Part::new(name, place, pixels.crop(window));
    part.region = Some(region(&part.name));
    part
}

fn region(tag: &str) -> Region {
    let base = tag.strip_suffix("-l").unwrap_or(tag);
    let base = base.strip_suffix("-r").unwrap_or(base);
    match base {
        "headwear" | "head" | "face" | "irides" | "eyebrow" | "eyewhite" | "eyelash"
        | "eyewear" | "nose" | "mouth" => Region::Head,
        "earwear" | "ears" => Region::Ears,
        "hair" | "front hair" | "back hair" | "side hair" => Region::Hair,
        _ => Region::Body,
    }
}

fn sides(tag: String, pixels: Rgba8, left: f64, axis: f64) -> Vec<(String, Rgba8)> {
    if !PAIRED.contains(&tag.as_str()) {
        return vec![(tag, pixels)];
    }
    let solid = pixels.map(|pixel| pixel[3] > 15);
    let labels = label(&solid, true);
    if labels.count == 0 {
        return Vec::new();
    }
    let mut sums = vec![(0.0, 0.0); labels.count];
    for (_, x, &island) in labels.map.cells() {
        if island > 0 {
            let (sum, count) = &mut sums[island as usize - 1];
            *sum += x as f64;
            *count += 1.0;
        }
    }
    let on_right: Vec<bool> = sums
        .iter()
        .map(|(sum, count)| sum / count + left < axis)
        .collect();
    let (_, nearest) = sample::nearest(&solid.not());
    [("r", true), ("l", false)]
        .into_iter()
        .filter(|(_, side)| on_right.contains(side))
        .map(|(suffix, side)| {
            let mut out = pixels.clone();
            out.zip_apply(&nearest, |pixel, &at| {
                let owner = labels.map[at] as usize - 1;
                if pixel[3] == 0 || on_right[owner] != side {
                    *pixel = [0; 4];
                }
            });
            (format!("{tag}-{suffix}"), out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str]) -> Vec<(String, String)> {
        let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
        attachments(&names)
            .unwrap()
            .into_iter()
            .map(|(attachment, index)| (attachment, names[index].clone()))
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|&(a, b)| (a.to_owned(), b.to_owned()))
            .collect()
    }

    #[test]
    fn a_psd_takes_the_pictures_beside_it() {
        assert_eq!(
            named(&["girl_depth.psd", "head.png", "girl.PSD", "notes.txt"]),
            pairs(&[("psd", "girl.PSD"), ("head", "head.png")])
        );
        assert_eq!(
            named(&["out/girl.psd", "out/girl/src_img.png", "out/src_img.png"]),
            pairs(&[("psd", "out/girl.psd"), ("drawing", "out/girl/src_img.png")])
        );
    }

    #[test]
    fn a_folder_takes_its_layers() {
        assert_eq!(
            named(&[
                "girl/info.json",
                "girl/face.png",
                "girl/head.png",
                "girl/mouth-sheet.png",
                "girl/head-graph.png",
                "girl/optimized/info.json",
                "girl/optimized/face.png",
                "girl/optimized/face_depth.png",
                "girl/optimized/head.png",
            ]),
            pairs(&[
                ("info", "girl/optimized/info.json"),
                ("texture:face", "girl/optimized/face.png"),
                ("texture:head", "girl/optimized/head.png"),
                ("head", "girl/head.png"),
                ("mouth_sheet", "girl/mouth-sheet.png"),
                ("head_graph", "girl/head-graph.png"),
            ])
        );
        assert_eq!(
            named(&["info.json", "face.png", "head.png"]),
            pairs(&[
                ("info", "info.json"),
                ("texture:face", "face.png"),
                ("head", "head.png")
            ])
        );
    }

    #[test]
    fn a_folder_is_read_with_its_own_pictures() {
        let root = std::env::temp_dir().join(format!("catchlight-layers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let info = r#"{"parts": {"face": {}, "head": {}}, "frame_size": [8, 8]}"#;
        for folder in ["flat", "nested/optimized"] {
            let folder = root.join(folder);
            fs::create_dir_all(&folder).unwrap();
            for (name, text) in [("info.json", info), ("face.png", ""), ("head.png", "")] {
                fs::write(folder.join(name), text).unwrap();
            }
        }
        for folder in ["", "flat", "nested"] {
            fs::write(root.join(folder).join("src_img.png"), folder).unwrap();
        }
        fs::write(root.join("nested/head.png"), "cut-out").unwrap();

        let pictures = |folder: &str| {
            let read = SeeThrough::read(&root.join(folder)).unwrap();
            let text = |bytes: Option<Vec<u8>>| bytes.map(|b| String::from_utf8(b).unwrap());
            (text(read.drawing), text(read.head))
        };
        let nested = (Some("nested".to_owned()), Some("cut-out".to_owned()));
        assert_eq!(pictures("flat"), (Some("flat".to_owned()), None));
        assert_eq!(pictures("nested"), nested);
        assert_eq!(pictures("nested/optimized"), nested);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unclear_picks_are_refused() {
        let pick =
            |names: &[&str]| attachments(&names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>());
        assert!(pick(&["face.png"]).is_err());
        assert!(pick(&["a.psd", "b.psd"]).is_err());
    }

    #[test]
    fn front_hair_behind_the_face_is_raised_over_its_features() {
        for (names, expected) in [
            (
                &["front hair", "face", "eyelash-l", "headwear"] as &[_],
                &["face", "eyelash-l", "front hair", "headwear"] as &[_],
            ),
            (
                &["face", "front hair", "mouth"],
                &["face", "front hair", "mouth"],
            ),
            (&["back hair", "face"], &["back hair", "face"]),
        ] {
            let mut parts: Vec<Part> = names
                .iter()
                .map(|&name| Part::new(name, [0.0, 0.0, 1.0, 1.0], Rgba8::new(1, 1, [0; 4])))
                .collect();
            raise_front_hair(&mut parts);
            let names: Vec<&str> = parts.iter().map(|part| part.name.as_str()).collect();
            assert_eq!(names, expected);
        }
    }

    #[test]
    fn raised_hair_is_hidden_only_where_the_drawing_shows_the_garment() {
        let part = |name: &str, colour: [u8; 4]| {
            Part::new(name, [0.0, 0.0, 60.0, 40.0], Rgba8::new(40, 60, colour))
        };
        let (hair, coat) = ([200, 120, 40, 255], [30, 30, 80, 255]);
        let mut parts = vec![
            part("front hair", hair),
            part("topwear", coat),
            part("face", [0; 4]),
        ];
        let garments = raise_front_hair(&mut parts);
        assert_eq!(garments, ["topwear"]);
        let drawing = crate::grid::Rgb8::from_fn(40, 60, |_, x| {
            let [r, g, b, _] = if x < 30 { hair } else { coat };
            [r, g, b]
        });
        let mut layers = Layers {
            width: 60,
            height: 40,
            parts,
            source: Some(drawing),
            mattes: BTreeMap::new(),
            head: None,
        };
        tuck_hair(&mut layers, &garments);
        let image = &layers.get("front hair").unwrap().image;
        assert_eq!((image[(20, 10)][3], image[(20, 50)][3]), (255, 0));
    }

    #[test]
    fn broken_exports_are_errors() {
        let load = |export| {
            SeeThrough {
                export,
                drawing: None,
                head: None,
            }
            .layers()
        };
        assert!(load(Export::Psd(Vec::new())).is_err());
        assert!(load(Export::Psd(b"8BPS\0\x01".to_vec())).is_err());
        let info = |text: &str| Export::Optimized {
            info: text.as_bytes().to_vec(),
            images: BTreeMap::new(),
        };
        assert!(load(info("{}")).is_err());
        assert!(load(info(r#"{"parts": {}, "frame_size": [0, 8]}"#)).is_err());
        assert!(load(info(r#"{"parts": {"../face": {}}, "frame_size": [8, 8]}"#)).is_err());
        assert!(load(info(r#"{"parts": {"face": {}}, "frame_size": [8, 8]}"#)).is_err());
    }
}
