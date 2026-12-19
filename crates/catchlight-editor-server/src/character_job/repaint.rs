//! A layer repainted from the drawing: the drawing's colour on every texel
//! the layer shows at rest, every hidden texel kept as it is.

use catchlight_editor_protocol::{RepaintedLayer, SessionId};
use image::{Rgba, RgbaImage, imageops};

use super::{CharacterJobs, LAYER_INFO, LAYERS, bad};
use crate::EditorError;
use crate::lettering;

/// A texel shows at rest where the composite has its colour within this
/// much in every channel, of 255,
const TOLERANCE: i16 = 24;
/// and it is at least this opaque.
const MIN_ALPHA: u8 = 230;
/// Pixels kept away from the edge of what shows when no erosion is asked.
pub const ERODE: u32 = 1;
/// The most erosion asked for, in pixels.
const MOST_ERODE: u32 = 64;
/// Room around a layer in the preview, in canvas pixels.
const MARGIN: u32 = 8;
/// The preview's pictures are grown to at least this long a side…
const LEAST_SIDE: u32 = 256;
/// …and shrunk to at most this one.
const MOST_SIDE: u32 = 640;
const GAP: u32 = 4;
const GAP_COLOUR: Rgba<u8> = Rgba([0x80, 0x80, 0x80, 0xff]);

fn rgba(bytes: &[u8], what: &str) -> Result<RgbaImage, EditorError> {
    image::load_from_memory(bytes)
        .map(image::DynamicImage::into_rgba8)
        .map_err(|e| bad(format!("{what}: {e}")))
}

/// Each texel keeps its place only where its four neighbours that exist
/// are in `mask` too, `steps` times over.
fn eroded(mut mask: Vec<bool>, width: usize, height: usize, steps: u32) -> Vec<bool> {
    for _ in 0..steps {
        let inner: Vec<bool> = (0..mask.len())
            .map(|i| {
                let (x, y) = (i % width, i / width);
                mask[i]
                    && (y == 0 || mask[i - width])
                    && (y + 1 == height || mask[i + width])
                    && (x == 0 || mask[i - 1])
                    && (x + 1 == width || mask[i + 1])
            })
            .collect();
        mask = inner;
    }
    mask
}

fn near(a: Rgba<u8>, b: Rgba<u8>) -> bool {
    (0..3).all(|c| (i16::from(a[c]) - i16::from(b[c])).abs() <= TOLERANCE)
}

/// What a repaint makes of one layer on the canvas.
pub struct Repaint {
    pub after: RgbaImage,
    pub shown: u64,
    pub changed: u64,
}

/// `layer` with `drawing`'s colour wherever it shows in `composite` at
/// rest, within `within` when given; all three on one canvas.
pub fn repaint(
    drawing: &RgbaImage,
    composite: &RgbaImage,
    layer: &RgbaImage,
    within: Option<[u32; 4]>,
    erode: u32,
) -> Repaint {
    let (w, h) = layer.dimensions();
    let shows: Vec<bool> = layer
        .enumerate_pixels()
        .map(|(x, y, texel)| texel[3] >= MIN_ALPHA && near(*composite.get_pixel(x, y), *texel))
        .collect();
    let shows = eroded(shows, w as usize, h as usize, erode);
    let mut after = layer.clone();
    let (mut shown, mut changed) = (0, 0);
    for (i, show) in shows.into_iter().enumerate() {
        let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
        let inside = within.is_none_or(|[x0, y0, x1, y1]| x >= x0 && x < x1 && y >= y0 && y < y1);
        if !(show && inside) {
            continue;
        }
        shown += 1;
        let from = *drawing.get_pixel(x, y);
        let texel = after.get_pixel_mut(x, y);
        if texel.0[..3] != from.0[..3] {
            changed += 1;
        }
        texel.0[..3].copy_from_slice(&from.0[..3]);
    }
    Repaint {
        after,
        shown,
        changed,
    }
}

/// `image` laid over white.
fn on_white(image: &RgbaImage) -> RgbaImage {
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let p = image.get_pixel(x, y);
        let a = u32::from(p[3]);
        let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
        Rgba([mix(p[0]), mix(p[1]), mix(p[2]), 255])
    })
}

/// The box round what `layer` draws, with room, within the canvas.
fn drawn_box(layer: &RgbaImage) -> Option<[u32; 4]> {
    let mut found: Option<[u32; 4]> = None;
    for (x, y, p) in layer.enumerate_pixels() {
        if p[3] == 0 {
            continue;
        }
        let b = found.get_or_insert([x, y, x + 1, y + 1]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
    }
    found.map(|[x0, y0, x1, y1]| {
        [
            x0.saturating_sub(MARGIN),
            y0.saturating_sub(MARGIN),
            (x1 + MARGIN).min(layer.width()),
            (y1 + MARGIN).min(layer.height()),
        ]
    })
}

/// One row a layer: its key and counts above, before and after beside
/// each other on white, cut to what it draws.
fn sheet(rows: &[(String, RgbaImage, RgbaImage)]) -> Result<Vec<u8>, EditorError> {
    let mut pictures = Vec::with_capacity(rows.len());
    for (label, before, after) in rows {
        let [x0, y0, x1, y1] = drawn_box(before).unwrap_or([0, 0, 1, 1]);
        let (w, h) = (x1 - x0, y1 - y0);
        let long = w.max(h);
        let size = if long < LEAST_SIDE {
            let grow = (LEAST_SIDE / long).max(1);
            [w * grow, h * grow]
        } else if long > MOST_SIDE {
            let shrink = MOST_SIDE as f32 / long as f32;
            [
                ((w as f32 * shrink).round() as u32).max(1),
                ((h as f32 * shrink).round() as u32).max(1),
            ]
        } else {
            [w, h]
        };
        let filter = if size[0] >= w {
            imageops::FilterType::Nearest
        } else {
            imageops::FilterType::Triangle
        };
        let cut = |image: &RgbaImage| {
            let piece = imageops::crop_imm(image, x0, y0, w, h).to_image();
            on_white(&imageops::resize(&piece, size[0], size[1], filter))
        };
        pictures.push((label, cut(before), cut(after)));
    }
    let scale = lettering::scale_for(MOST_SIDE);
    let band = lettering::band_height(scale);
    let half = pictures
        .iter()
        .map(|(_, before, _)| before.width())
        .max()
        .unwrap_or(1)
        .max(lettering::width_of("after", scale));
    let width = pictures
        .iter()
        .map(|(label, _, _)| lettering::width_of(label, scale))
        .fold(half * 2 + GAP, u32::max);
    let height: u32 = pictures
        .iter()
        .map(|(_, before, _)| 2 * band + before.height() + GAP)
        .sum();
    let mut out = RgbaImage::from_pixel(width, height.saturating_sub(GAP).max(1), GAP_COLOUR);
    let mut y = 0;
    for (label, before, after) in pictures {
        lettering::band(&mut out, 0, y, width, scale, label);
        lettering::band(&mut out, 0, y + band, half, scale, "before");
        lettering::band(&mut out, half + GAP, y + band, half, scale, "after");
        imageops::replace(&mut out, &before, 0, (y + 2 * band).into());
        imageops::replace(&mut out, &after, (half + GAP).into(), (y + 2 * band).into());
        y += 2 * band + before.height() + GAP;
    }
    let mut png = Vec::new();
    out.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| bad(format!("the preview: {e}")))?;
    Ok(png)
}

impl CharacterJobs<'_> {
    /// Repaints each layer `keys` names from the drawing and gives the
    /// result as its current version, or with `preview` only draws before
    /// and after.
    pub(crate) fn repaint(
        &self,
        session: SessionId,
        keys: &[String],
        within: Option<[u32; 4]>,
        erode: Option<u32>,
        preview: bool,
    ) -> Result<(Vec<RepaintedLayer>, Option<Vec<u8>>), EditorError> {
        if keys.is_empty() {
            return Err(bad("name the layers to repaint, as layers/<tag>"));
        }
        let erode = erode.unwrap_or(ERODE);
        if erode > MOST_ERODE {
            return Err(bad(format!("erode at most {MOST_ERODE} pixels")));
        }
        if let Some([x0, y0, x1, y1]) = within
            && (x0 >= x1 || y0 >= y1)
        {
            return Err(bad("a box is x0,y0,x1,y1 with x0 below x1 and y0 below y1"));
        }
        let mut tags = Vec::with_capacity(keys.len());
        for key in keys {
            let tag = key
                .strip_prefix(LAYERS)
                .filter(|tag| !tag.is_empty() && *key != LAYER_INFO)
                .ok_or_else(|| bad(format!("{key} is no layer: name one as layers/<tag>")))?;
            if tags.contains(&tag) {
                return Err(bad(format!("{key} is named twice")));
            }
            tags.push(tag);
        }
        let drawing = self
            .drawing(session)?
            .ok_or_else(|| bad("the job has no drawing to repaint from"))?;
        let drawing = rgba(&drawing, "the drawing")?;
        let job = self.open(session)?;
        let set = job
            .layer_sets()
            .into_iter()
            .find(|s| s.current)
            .ok_or_else(|| bad("there are no layers yet"))?;
        let composite = rgba(
            &self.layer_set_picture(session, set.id, set.size.0.max(set.size.1))?,
            "the layers put together",
        )?;
        if drawing.dimensions() != composite.dimensions() {
            return Err(bad(format!(
                "the drawing is {}x{} and the layers' canvas {}x{}: give a drawing the \
                 canvas's size",
                drawing.width(),
                drawing.height(),
                composite.width(),
                composite.height()
            )));
        }
        let mut made = Vec::with_capacity(tags.len());
        for (key, tag) in keys.iter().zip(tags) {
            let layer = rgba(&self.full_canvas_layer(session, tag)?, key)?;
            if layer.dimensions() != composite.dimensions() {
                return Err(bad(format!("{key} is not on the drawing's canvas")));
            }
            let repaint = repaint(&drawing, &composite, &layer, within, erode);
            made.push((key.clone(), layer, repaint));
        }
        if preview {
            let rows: Vec<(String, RgbaImage, RgbaImage)> = made
                .iter()
                .map(|(key, layer, r)| {
                    (
                        format!("{key}: {} shown, {} changed", r.shown, r.changed),
                        layer.clone(),
                        r.after.clone(),
                    )
                })
                .collect();
            let layers = made
                .into_iter()
                .map(|(key, _, r)| RepaintedLayer {
                    key,
                    shown: r.shown,
                    changed: r.changed,
                    version: None,
                })
                .collect();
            return Ok((layers, Some(sheet(&rows)?)));
        }
        let mut layers = Vec::with_capacity(made.len());
        for (key, _, r) in made {
            let version = if r.changed == 0 {
                None
            } else {
                let mut png = Vec::new();
                r.after
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .map_err(|e| bad(format!("{key}: {e}")))?;
                Some(self.give(session, &key, &png, "repainted from the drawing")?)
            };
            layers.push(RepaintedLayer {
                key,
                shown: r.shown,
                changed: r.changed,
                version,
            });
        }
        Ok((layers, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: u32, h: u32, p: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(p))
    }

    #[test]
    fn only_what_shows_at_rest_takes_the_drawings_colour() {
        let drawing = canvas(6, 6, [10, 20, 30, 255]);
        let mut layer = canvas(6, 6, [200, 0, 0, 255]);
        layer.put_pixel(0, 0, Rgba([200, 0, 0, 100]));
        let mut composite = canvas(6, 6, [200, 0, 0, 255]);
        composite.put_pixel(5, 5, Rgba([0, 0, 200, 255]));
        let r = repaint(&drawing, &composite, &layer, None, 0);
        assert_eq!(r.shown, 34);
        assert_eq!(r.changed, 34);
        assert_eq!(
            *r.after.get_pixel(0, 0),
            Rgba([200, 0, 0, 100]),
            "too clear"
        );
        assert_eq!(*r.after.get_pixel(5, 5), Rgba([200, 0, 0, 255]), "covered");
        assert_eq!(*r.after.get_pixel(2, 2), Rgba([10, 20, 30, 255]));
    }

    #[test]
    fn erosion_keeps_off_the_edge_and_a_box_bounds_the_change() {
        let drawing = canvas(7, 7, [0, 0, 0, 255]);
        let mut layer = canvas(7, 7, [0, 0, 0, 0]);
        for y in 1..6 {
            for x in 1..6 {
                layer.put_pixel(x, y, Rgba([250, 250, 250, 255]));
            }
        }
        let r = repaint(&drawing, &layer, &layer, None, 1);
        assert_eq!(r.shown, 9, "the 3 by 3 inside the 5 by 5");
        let r = repaint(&drawing, &layer, &layer, Some([0, 0, 3, 7]), 0);
        assert_eq!(r.shown, 10, "columns 1 and 2 only");
    }
}
