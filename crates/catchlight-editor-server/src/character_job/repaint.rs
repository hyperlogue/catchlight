//! A layer repainted from the drawing: the drawing's colour on every texel
//! where the layer alone decides the drawing's pixel at rest, every other
//! texel kept as it is.

use catchlight_auto_rig::images::{linear, srgb};
use catchlight_auto_rig::layers::Blend;
use catchlight_core::{Model, NodeId, NodeIdx, Puppet};
use catchlight_editor_protocol::{LeftUnder, RepaintedLayer, SessionId};
use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};
#[cfg(not(target_arch = "wasm32"))]
use catchlight_wgpu::{Background, Framing};
use image::{Rgba, RgbaImage, imageops};

use super::{CharacterJobs, LAYER_INFO, LAYERS, bad, source};
use crate::EditorError;
#[cfg(not(target_arch = "wasm32"))]
use crate::PreviewError;
#[cfg(not(target_arch = "wasm32"))]
use crate::editor::lock;
use crate::lettering;
#[cfg(not(target_arch = "wasm32"))]
use crate::preview::{Look, PreviewRenderer};

/// A texel shows at rest where the composite has its colour within this
/// much in every channel, of 255,
const TOLERANCE: i16 = 24;
/// and it is at least this opaque.
const MIN_ALPHA: u8 = 230;
/// A part paints a texel where its alpha is above this, of 255, or where
/// it changes the picture there by more than this in a channel.
const PAINTS: u8 = 2;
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

/// What paints over each texel of a box of the canvas at rest, besides
/// the layer repainted: the first part marked there.
pub struct Over {
    /// `[x0, y0, x1, y1]` on the canvas.
    at: [u32; 4],
    /// By texel of the box, row by row: 0 for nothing, else one more than
    /// the index of its part in `parts`.
    by: Vec<u16>,
    parts: Vec<String>,
}

impl Over {
    /// Nothing over the box `at`.
    pub fn new(at: [u32; 4]) -> Self {
        let [x0, y0, x1, y1] = at;
        Self {
            at,
            by: vec![0; ((x1 - x0) * (y1 - y0)) as usize],
            parts: Vec::new(),
        }
    }

    const fn width(&self) -> u32 {
        self.at[2] - self.at[0]
    }

    /// The box, as a pixel's offset into [`Self::by`].
    fn index(&self, x: i64, y: i64) -> Option<usize> {
        let [x0, y0, x1, y1] = self.at.map(i64::from);
        (x >= x0 && x < x1 && y >= y0 && y < y1).then(|| ((y - y0) * (x1 - x0) + (x - x0)) as usize)
    }

    /// Marks `part` over every texel `paints` holds for, where nothing is
    /// marked yet; `paints` takes the texel's place within the box.
    fn mark(&mut self, part: &str, mut paints: impl FnMut(u32, u32) -> bool) {
        let mut id = None;
        let width = self.width();
        for (i, by) in self.by.iter_mut().enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            if *by != 0 || !paints(x, y) {
                continue;
            }
            let id = *id.get_or_insert_with(|| {
                self.parts.push(part.to_owned());
                self.parts.len().min(usize::from(u16::MAX)) as u16
            });
            *by = id;
        }
    }

    /// Marks `part` where `image`, placed with its top-left corner at
    /// `corner` on the canvas, paints at all; a blended layer only where
    /// it would change `under`, the colour the repaint would give.
    pub fn layer(
        &mut self,
        part: &str,
        image: &RgbaImage,
        corner: [i64; 2],
        blend: Blend,
        under: &RgbaImage,
    ) {
        let [x0, y0] = [self.at[0], self.at[1]];
        self.mark(part, |x, y| {
            let (x, y) = (x0 + x, y0 + y);
            let (u, v) = (i64::from(x) - corner[0], i64::from(y) - corner[1]);
            if u < 0 || v < 0 {
                return false;
            }
            let Some(&over) = image.get_pixel_checked(u as u32, v as u32) else {
                return false;
            };
            over[3] > PAINTS
                && (blend == Blend::Normal
                    || under
                        .get_pixel_checked(x, y)
                        .is_some_and(|&under| blended(blend, under, over)))
        });
    }

    /// Marks `part` where the box drawn `with` it differs from the box
    /// drawn `without` it, both on white.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn changed(&mut self, part: &str, with: &RgbaImage, without: &RgbaImage) {
        self.mark(part, |x, y| {
            let a = on_white_pixel(*with.get_pixel(x, y));
            let b = on_white_pixel(*without.get_pixel(x, y));
            a.iter().zip(&b).any(|(a, b)| a.abs_diff(*b) > PAINTS)
        });
    }

    fn at(&self, x: u32, y: u32) -> Option<usize> {
        let id = *self.by.get(self.index(x.into(), y.into())?)?;
        (id != 0).then(|| usize::from(id) - 1)
    }
}

/// What a repaint makes of one layer on the canvas.
pub struct Repaint {
    pub after: RgbaImage,
    pub shown: u64,
    pub changed: u64,
    /// Texels that show but were left under another part, and by part,
    /// most first.
    pub left: u64,
    pub under: Vec<LeftUnder>,
}

/// `layer` with `drawing`'s colour wherever it shows in `composite` at
/// rest and nothing in `over` paints over it, within `within` when given;
/// all three on one canvas.
pub fn repaint(
    drawing: &RgbaImage,
    composite: &RgbaImage,
    layer: &RgbaImage,
    over: &Over,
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
    let mut under = vec![0u64; over.parts.len()];
    for (i, show) in shows.into_iter().enumerate() {
        let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
        let inside = within.is_none_or(|[x0, y0, x1, y1]| x >= x0 && x < x1 && y >= y0 && y < y1);
        if !(show && inside) {
            continue;
        }
        if let Some(part) = over.at(x, y) {
            under[part] += 1;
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
    let mut under: Vec<LeftUnder> = over
        .parts
        .iter()
        .zip(under)
        .filter(|(_, texels)| *texels > 0)
        .map(|(part, texels)| LeftUnder {
            part: part.clone(),
            texels,
        })
        .collect();
    under.sort_by(|a, b| b.texels.cmp(&a.texels).then(a.part.cmp(&b.part)));
    Repaint {
        after,
        shown,
        changed,
        left: under.iter().map(|u| u.texels).sum(),
        under,
    }
}

/// Whether `over`, laid on `under` in `blend` as the rig lays a layer
/// folder's layers, moves a channel of it by more than [`PAINTS`].
fn blended(blend: Blend, under: Rgba<u8>, over: Rgba<u8>) -> bool {
    let a = f64::from(over[3]) / 255.0;
    (0..3).any(|c| {
        let (u, o) = (f64::from(under[c]) / 255.0, f64::from(over[c]) / 255.0);
        let out = match blend {
            Blend::Multiply => srgb(linear(u) * (1.0 - a + a * linear(o))),
            Blend::ColorBurn => {
                let burnt = (1.0 - (1.0 - u) / o.max(1.0 / 255.0)).clamp(0.0, 1.0);
                burnt * a + u * (1.0 - a)
            }
            Blend::Normal => o * a + u * (1.0 - a),
            Blend::Add => srgb((linear(u) + a * linear(o)).min(1.0)),
        };
        ((out - u) * 255.0).abs() > f64::from(PAINTS)
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn on_white_pixel(p: Rgba<u8>) -> [u8; 3] {
    let a = u32::from(p[3]);
    std::array::from_fn(|c| ((u32::from(p[c]) * a + 255 * (255 - a) + 127) / 255) as u8)
}

/// The part Ids of `model`.
#[cfg(not(target_arch = "wasm32"))]
fn parts(model: &Model) -> Vec<NodeId> {
    model
        .node_ids()
        .filter(|id| {
            model
                .node(id)
                .is_some_and(|node| matches!(node.kind, catchlight_core::ModelNodeKind::Part(_)))
        })
        .cloned()
        .collect()
}

/// `model` at rest: every param at its default, motion responses still.
fn rest(model: &Model) -> Puppet {
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    AnimationPlayer::default().advance_with(
        &mut puppet,
        0.0,
        Rig::of(model),
        &LiveInputs::default(),
    );
    puppet.tick(model, 0.0);
    puppet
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
        let held = self.held(session)?;
        let set = held
            .job
            .record
            .current_set()
            .ok_or_else(|| bad("there are no layers yet"))?;
        let composite = rgba(
            &self.layer_set_picture(session, set.id, set.frame[0].max(set.frame[1]))?,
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
        let painting = source::painting(&held.files, set)?;
        let rigged = match held.job.rigged() {
            Some(_) => Some(self.editor.with_session(session, |s| Ok(s.model.clone()))?),
            None => None,
        };
        let mut made = Vec::with_capacity(tags.len());
        for (key, tag) in keys.iter().zip(tags) {
            let layer = rgba(&self.full_canvas_layer(session, tag)?, key)?;
            if layer.dimensions() != composite.dimensions() {
                return Err(bad(format!("{key} is not on the drawing's canvas")));
            }
            let at = drawn_box(&layer).unwrap_or([0, 0, 1, 1]);
            let at = match within {
                Some([x0, y0, x1, y1]) => [
                    at[0].max(x0),
                    at[1].max(y0),
                    at[2].min(x1).max(at[0].max(x0)),
                    at[3].min(y1).max(at[1].max(y0)),
                ],
                None => at,
            };
            let mut over = Over::new(at);
            let behind = painting.iter().position(|p| p.name == tag);
            let above = behind.map_or(&[][..], |at| &painting[at + 1..]);
            for painted in above.iter().rev() {
                let [x0, y0, x1, y1] = painted.xyxy;
                let overlaps = x0 < i64::from(at[2])
                    && y0 < i64::from(at[3])
                    && x1 > i64::from(at[0])
                    && y1 > i64::from(at[1]);
                if !overlaps {
                    continue;
                }
                let mut image = rgba(&painted.png, &painted.name)?;
                let size = [(x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32];
                if image.dimensions() != (size[0], size[1]) {
                    image = imageops::resize(&image, size[0], size[1], imageops::Lanczos3);
                }
                over.layer(&painted.name, &image, [x0, y0], painted.blend, &drawing);
            }
            if let Some(model) = &rigged {
                self.editor
                    .painted_by_rig(session, model, &mut over, composite.dimensions())?;
            }
            let repaint = repaint(&drawing, &composite, &layer, &over, within, erode);
            made.push((key.clone(), layer, repaint));
        }
        if preview {
            let rows: Vec<(String, RgbaImage, RgbaImage)> = made
                .iter()
                .map(|(key, layer, r)| {
                    (
                        format!(
                            "{key}: {} shown, {} changed, {} left",
                            r.shown, r.changed, r.left
                        ),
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
                    left: r.left,
                    under: r.under,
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
                left: r.left,
                under: r.under,
                version,
            });
        }
        Ok((layers, None))
    }
}

impl crate::Editor {
    /// Marks in `over` each part of `model` the rig paints itself where it
    /// changes the rest pose drawn over the layers' canvas of `size`. A
    /// shadow the set holds as a layer counts too: the rig reshapes it.
    fn painted_by_rig(
        &self,
        session: SessionId,
        model: &Model,
        over: &mut Over,
        (width, height): (u32, u32),
    ) -> Result<(), EditorError> {
        let [x0, y0, x1, y1] = over.at;
        let puppet = rest(model);
        // The canvas lies centred on the world's origin, a unit a pixel,
        // as the rest check places the drawing.
        let (half_w, half_h) = (width as f32 / 2.0, height as f32 / 2.0);
        let painted: Vec<NodeId> = catchlight_player::part_points(model, &puppet, 64)
            .into_iter()
            .filter(|points| {
                points.max.x + half_w > x0 as f32
                    && points.min.x + half_w < x1 as f32
                    && half_h - points.min.y > y0 as f32
                    && half_h - points.max.y < y1 as f32
            })
            .filter_map(|points| puppet.node_id(NodeIdx(points.slot)).cloned())
            .filter(|id| catchlight_auto_rig::tags::is_painted_by_rig(id.as_str()))
            .collect();
        if painted.is_empty() {
            return Ok(());
        }
        self.rig_paints(session, model, &puppet, over, painted, (half_w, half_h))
    }

    /// Marks in `over` where each of `painted` changes `model` drawn as
    /// `puppet` poses it.
    #[cfg(not(target_arch = "wasm32"))]
    fn rig_paints(
        &self,
        session: SessionId,
        model: &Model,
        puppet: &Puppet,
        over: &mut Over,
        painted: Vec<NodeId>,
        (half_w, half_h): (f32, f32),
    ) -> Result<(), EditorError> {
        let [x0, y0, x1, y1] = over.at;
        let all = parts(model);
        let (w, h) = (x1 - x0, y1 - y0);
        let framing = Framing {
            center: glam::Vec2::new(
                (x0 + x1) as f32 / 2.0 - half_w,
                half_h - (y0 + y1) as f32 / 2.0,
            ),
            height: h as f32,
        };
        let mut renderer = lock(&self.preview);
        if renderer.is_none() {
            *renderer = Some(PreviewRenderer::new()?);
        }
        let renderer = renderer.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        if w.max(h) > renderer.max_texture_dimension() {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: renderer.max_texture_dimension().into(),
                requested: w.max(h).into(),
            });
        }
        let mut drawn = |keep: Vec<NodeId>| -> Result<RgbaImage, EditorError> {
            let look = Look {
                background: Background::TRANSPARENT,
                keep: Some(keep),
            };
            let (pixels, pw, ph) =
                renderer.render_rgba(session, model, puppet, &look, w, h, framing)?;
            RgbaImage::from_raw(pw, ph, pixels).ok_or_else(|| bad("the renderer drew no picture"))
        };
        let with = drawn(all.clone())?;
        for part in painted {
            let without = drawn(all.iter().filter(|id| **id != part).cloned().collect())?;
            over.changed(part.as_str(), &with, &without);
        }
        Ok(())
    }

    /// Drawing the rig's parts takes the native renderer.
    #[cfg(target_arch = "wasm32")]
    #[expect(clippy::unused_self, reason = "as the native one")]
    fn rig_paints(
        &self,
        _: SessionId,
        _: &Model,
        _: &Puppet,
        _: &mut Over,
        _: Vec<NodeId>,
        _: (f32, f32),
    ) -> Result<(), EditorError> {
        Err(EditorError::NativeOnly)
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
        let r = repaint(&drawing, &composite, &layer, &Over::new([0; 4]), None, 0);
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
        let none = Over::new([0; 4]);
        let r = repaint(&drawing, &layer, &layer, &none, None, 1);
        assert_eq!(r.shown, 9, "the 3 by 3 inside the 5 by 5");
        let r = repaint(&drawing, &layer, &layer, &none, Some([0, 0, 3, 7]), 0);
        assert_eq!(r.shown, 10, "columns 1 and 2 only");
    }

    #[test]
    fn a_layer_above_that_paints_at_all_keeps_the_texels_under_it() {
        let drawing = canvas(4, 4, [10, 20, 30, 255]);
        let layer = canvas(4, 4, [200, 0, 0, 255]);
        // Soft edges too faint to move the composite out of tolerance.
        let mut above = canvas(2, 1, [0, 0, 0, 0]);
        above.put_pixel(0, 0, Rgba([0, 0, 0, PAINTS + 1]));
        above.put_pixel(1, 0, Rgba([0, 0, 0, PAINTS]));
        let mut over = Over::new([0, 0, 4, 4]);
        over.layer("eyelash-l", &above, [1, 2], Blend::Normal, &drawing);
        // A multiply wash paints only where its colour would darken.
        let mut wash = canvas(2, 1, [255, 255, 255, 200]);
        wash.put_pixel(1, 0, Rgba([120, 120, 120, 200]));
        over.layer("face-shadow", &wash, [0, 0], Blend::Multiply, &drawing);
        let r = repaint(&drawing, &layer, &layer, &over, None, 0);
        assert_eq!((r.shown, r.changed, r.left), (14, 14, 2));
        assert_eq!(*r.after.get_pixel(0, 0), Rgba([10, 20, 30, 255]), "white");
        assert_eq!(*r.after.get_pixel(1, 0), Rgba([200, 0, 0, 255]), "darkened");
        let under = |part: &str| LeftUnder {
            part: part.into(),
            texels: 1,
        };
        assert_eq!(r.under, [under("eyelash-l"), under("face-shadow")]);
        assert_eq!(*r.after.get_pixel(1, 2), Rgba([200, 0, 0, 255]), "left");
        assert_eq!(
            *r.after.get_pixel(2, 2),
            Rgba([10, 20, 30, 255]),
            "too faint"
        );
    }

    #[test]
    fn a_part_the_rig_paints_over_the_layer_keeps_the_texels_under_it() {
        let drawing = canvas(4, 4, [10, 20, 30, 255]);
        let layer = canvas(4, 4, [200, 0, 0, 255]);
        let without = canvas(2, 2, [200, 0, 0, 255]);
        let mut with = without.clone();
        // A shadow at rest over one texel; another, behind the layer,
        // changes nothing.
        with.put_pixel(1, 1, Rgba([180, 0, 0, 255]));
        let mut over = Over::new([2, 2, 4, 4]);
        over.changed("face-shadow", &with, &without);
        over.changed("hair-shadow", &without, &without);
        let r = repaint(&drawing, &layer, &layer, &over, None, 0);
        assert_eq!((r.shown, r.left), (15, 1));
        assert_eq!(r.under[0].part, "face-shadow");
        assert_eq!(r.under.len(), 1);
        assert_eq!(*r.after.get_pixel(3, 3), Rgba([200, 0, 0, 255]));
        assert_eq!(*r.after.get_pixel(2, 2), Rgba([10, 20, 30, 255]));
    }
}
