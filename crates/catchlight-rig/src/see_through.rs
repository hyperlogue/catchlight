use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Result, RigError};
use crate::grid::{Rgb8, Rgba8, Window};
use crate::layers::{Layers, Part, Region};
use crate::ops::label::label;
use crate::ops::{pil, sample};
use crate::psd::{self, MAX_PIXELS, MAX_SIDE};
use crate::tags;

const PAIRED: [&str; 6] = [
    "eyewhite", "eyebrow", "eyelash", "irides", "ears", "handwear",
];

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
        let (export, beside) = if path.is_dir() {
            let info = fs::read(path.join("info.json"))?;
            let mut images = BTreeMap::new();
            for name in Self::image_names(&info)? {
                let bytes = fs::read(path.join(format!("{name}.png")))
                    .map_err(|error| source(format!("{name}.png: {error}")))?;
                images.insert(name, bytes);
            }
            let beside = path.parent().map(Path::to_path_buf).unwrap_or_default();
            (Export::Optimized { info, images }, beside)
        } else {
            (Export::Psd(fs::read(&path)?), path.with_extension(""))
        };
        let optional = |name: &str| {
            let file = beside.join(name);
            file.is_file().then(|| fs::read(file)).transpose()
        };
        Ok(Self {
            export,
            drawing: optional("src_img.png")?,
            head: optional("head.png")?,
        })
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
        let mut layers = Layers {
            width,
            height,
            parts: parts(width, raw)?,
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        };
        if let Some(bytes) = &self.drawing {
            let drawing = pil::decode_rgba(bytes)?;
            if drawing.shape() != (height, width) {
                return Err(source("src_img.png: size differs from the layer canvas"));
            }
            layers.source = Some(on_white(&drawing));
            layers.mattes = layers
                .parts
                .iter()
                .map(|part| (part.name.clone(), layers.canvas_alpha(&[&part.name])))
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
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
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

fn on_white(drawing: &Rgba8) -> Rgb8 {
    let mut page = Rgba8::new(drawing.h(), drawing.w(), [255; 4]);
    pil::alpha_composite(&mut page, drawing, (0, 0));
    page.rgb8()
}
