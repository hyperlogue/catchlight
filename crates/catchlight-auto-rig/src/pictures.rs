//! Guides from isolated, transparent drawings at a shared pixel scale.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use crate::drawn_mouth;
use crate::grid::{Mask, Rgba8, Window};
use crate::images;
use crate::mouthsheet::teeth_share;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::{label, largest};
use crate::ops::math::{interp, linspace, percentiles_f32};
use crate::ops::morph::{dilate, disk};
use crate::paint::contact;
use crate::rig::expr::{self, Curve};
use crate::rig::expression_guides::{
    ClosedEye, Contour, ExpressionGuides, MouthArtwork, MouthGuide, MouthName, MouthShape,
    open_smile,
};
use crate::rig::frame::{Anchors, Roll, SIDES};
use crate::rig::layers::{Layer, Rect, SOLID, Stack};
use crate::{Result, RigError};

/// Drawings of single mouths and blinks, which need no sheet around them.
#[derive(Debug, Clone, Default)]
pub struct ExpressionPictures {
    /// Transparent PNGs. Supply Open and either Closed or a closed mouth
    /// layer. All other shapes are optional and override the inferred poses.
    pub mouths: BTreeMap<MouthName, Vec<u8>>,
    /// Isolated closed lashes in character left, right order. Each shares
    /// its open aperture's pixel scale. A hidden eye has none.
    pub blinks: [Option<Vec<u8>>; 2],
}

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

struct Stroke {
    corners: [DVec2; 2],
    upper: Contour,
    lower: Contour,
    teeth_fraction: f64,
}

impl Stroke {
    fn mouth(image: &Rgba8, name: MouthName) -> Result<Self> {
        let label = format!("{name:?} mouth");
        let solid = image.map(|p| p[3] > 100);
        let outline = Self::trace(&solid, &label)?;
        if name.is_closed() {
            let seam = contact::seam(image).and_then(|seam| Self::line(&seam.line));
            return Ok(seam
                .filter(|seam| seam.width() >= 0.85 * outline.width())
                .unwrap_or(outline));
        }
        // A transparent mouth picture can include both lips and a patch of
        // skin. Trace the cavity and teeth inside that paint, keeping the
        // alpha outline as a fallback for faint or interrupted strokes.
        // A pink tongue can be as bright as the surrounding skin. Its
        // weaker green channel keeps it with the opening in that case.
        let light = image.map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)).min(f32::from(g)));
        let [dark, lip, pale] = percentiles_f32(&light.select(&solid), [5.0, 85.0, 95.0]);
        if pale - dark < 24.0 {
            return Ok(outline);
        }
        // Exclude the lighter lip even if white teeth widen the range.
        let level = dark + (0.75 * (pale - dark)).min(0.85 * (lip - dark));
        let ink = solid.zip(&light, |&on, &l| on && f64::from(l) <= level);
        let teeth = crate::rig::expression_art::tooth_mask(image);
        let grin = name == MouthName::Wide
            && teeth.count() * 6 > solid.count()
            && teeth
                .bounds()
                .is_some_and(|b| b.w() as f64 > 0.55 * outline.width());
        // In a toothy grin the teeth themselves make up most of the light
        // tones. Use a stricter cut for its rim to exclude the painted lips.
        let ink = if grin {
            solid.zip(&light, |&on, &l| {
                on && f64::from(l) < dark + 0.32 * (pale - dark)
            })
        } else {
            ink
        };
        let stroke = ink.or(&teeth);
        let mut keep = largest(&stroke);
        // The edge of a shaded tooth can meet the drawn rim at just a
        // diagonal. Follow it only if the first pass lost a smile corner.
        if grin
            && keep
                .bounds()
                .is_some_and(|b| ((b.w() - 1) as f64) < 0.85 * outline.width())
        {
            let marks = crate::ops::label::label(&stroke, true);
            let hits = marks.counts(&teeth);
            keep = marks.mask(1 + crate::ops::math::argmax(&hits));
        }
        let Ok(mut stroke) = Self::trace(&keep, &label) else {
            return Ok(outline);
        };
        if stroke.width() < 0.85 * outline.width() || (!grin && 2 * keep.count() < solid.count()) {
            return Ok(outline);
        }
        let teeth = teeth.and(&keep);
        // A small highlight on the lower lip must not set the tooth depth.
        if let (Some(row), Some(mouth)) = (teeth.bounds(), keep.bounds())
            && row.w() * 4 >= mouth.w()
            && row.y0 < mouth.y0 + mouth.h() / 2
        {
            stroke.teeth_fraction = if grin {
                1.0
            } else {
                teeth_share(&keep, &teeth, stroke.corners[0].x, stroke.width())
            };
        }
        Ok(stroke)
    }

    fn line(points: &[DVec2]) -> Option<Self> {
        let (xs, ys): (Vec<_>, Vec<_>) = points.iter().map(|p| (p.x, p.y)).unzip();
        (xs.len() >= 4).then(|| Self::between(&xs, &ys, &ys))
    }

    fn trace(mask: &Mask, name: &str) -> Result<Self> {
        let (h, w) = mask.shape();
        let mut xs = Vec::new();
        let mut top = Vec::new();
        let mut bottom = Vec::new();
        for x in 0..w {
            let mut rows = (0..h).filter(|&y| mask[(y, x)]);
            if let Some(first) = rows.next() {
                xs.push(x as f64);
                top.push(first as f64);
                bottom.push(rows.next_back().unwrap_or(first) as f64);
            }
        }
        if xs.len() < 4 || mask.data().iter().all(|&on| on) {
            return Err(refused(format!(
                "{name} needs an isolated stroke on transparency"
            )));
        }
        Ok(Self::between(&xs, &top, &bottom))
    }

    fn between(xs: &[f64], top: &[f64], bottom: &[f64]) -> Self {
        let grid = linspace(xs[0], xs[xs.len() - 1], 33);
        let sample = |ys: &[f64]| {
            let values: Vec<_> = grid.iter().map(|&x| interp(x, xs, ys)).collect();
            gaussian_1d(&values, 0.8, Edge::Reflect)
        };
        let (top, bottom) = (sample(top), sample(bottom));
        let corners = [0, 32].map(|i| dvec2(grid[i], f64::midpoint(top[i], bottom[i])));
        let chord = linspace(corners[0].y, corners[1].y, 33);
        let relative = |ys: &[f64]| std::array::from_fn(|i| ys[i] - chord[i]);
        Self {
            corners,
            upper: relative(&top),
            lower: relative(&bottom),
            teeth_fraction: 0.0,
        }
    }

    fn width(&self) -> f64 {
        self.corners[1].x - self.corners[0].x
    }

    fn seam(&self, scale: f64) -> Contour {
        std::array::from_fn(|i| f64::midpoint(self.upper[i], self.lower[i]) / scale)
    }

    fn shape(&self, name: MouthName, scale: f64) -> MouthShape {
        let width = self.width() / scale;
        if name.is_closed() {
            let seam = self.seam(scale);
            return MouthShape {
                width,
                upper: seam,
                lower: seam,
                teeth_fraction: 0.0,
            };
        }
        // The outline and both lips meet at a single corner. Sampling a
        // blurred tip as two independent endpoints makes it rectangular.
        let mut upper = self.upper.map(|y| y / scale);
        let mut lower = self.lower.map(|y| y / scale);
        for i in [0, 32] {
            upper[i] = 0.0;
            lower[i] = 0.0;
        }
        // These two contours are often only a few dozen pixels across.
        // Temper pixel steps with an oval on the pursed lips and a shallow
        // bow on the smile, preserving their measured height and asymmetry.
        if matches!(name, MouthName::Round | MouthName::Wide) {
            for curve in [&mut upper, &mut lower] {
                let centre = (curve[14] + curve[16] + curve[18]) / 3.0;
                for (i, y) in curve.iter_mut().enumerate() {
                    let x = i as f64 / 16.0 - 1.0;
                    let depth = 1.0 - x * x;
                    let (arc, weight) = if name == MouthName::Round {
                        (depth.sqrt(), 0.72)
                    } else {
                        (depth, 0.6)
                    };
                    *y += weight * (centre * arc - *y);
                }
            }
        }
        MouthShape {
            width,
            upper,
            lower,
            teeth_fraction: self.teeth_fraction,
        }
    }
}

/// The line of the character's own closed lips, in the head's aligned frame.
pub struct OwnLine {
    pub ends: [DVec2; 2],
    pub curve: Curve,
    /// How far its ink reaches below it, by the share of the way across.
    pub below: Contour,
}

impl OwnLine {
    pub fn measure(lip: &Layer, roll: &Roll) -> Option<Self> {
        let seam = contact::seam(&lip.image)?;
        let aligned = |&p: &DVec2| roll.to_aligned(lip.to_canvas(p + 0.5));
        let line: Vec<DVec2> = seam.line.iter().map(aligned).collect();
        let painted = Rect::of(
            &lip.solid_points(SOLID)
                .iter()
                .map(|&p| roll.to_aligned(p))
                .collect::<Vec<_>>(),
        );
        let stroke = Stroke::line(&line)?;
        let across: Vec<f64> = linspace(0.0, 1.0, line.len());
        let below: Vec<f64> = (0..33)
            .map(|i| interp(f64::from(i) / 32.0, &across, &seam.below))
            .collect();
        let below = gaussian_1d(&below, 0.8, Edge::Nearest);
        let unit = lip.texels_per_unit().y;
        (stroke.width() >= 0.6 * painted.w() && line.is_sorted_by(|a, b| a.x < b.x)).then(|| Self {
            ends: stroke.corners,
            curve: Curve::new(&stroke.seam(stroke.width())),
            below: std::array::from_fn(|i| below[i] / unit),
        })
    }
}

fn between(closed: &MouthShape, open: &MouthShape, amount: f64, stretch: f64) -> MouthShape {
    let mix = |a, b| (1.0 - amount) * a + amount * b;
    let curve = |edge: &Contour| std::array::from_fn(|i| mix(closed.upper[i], edge[i]));
    MouthShape {
        width: mix(closed.width, open.width) * stretch,
        upper: curve(&open.upper),
        lower: curve(&open.lower),
        teeth_fraction: amount * open.teeth_fraction,
    }
}

// Keep a smile and frown available even when only the neutral lips were drawn.
fn expressive(base: &MouthShape, form: f64, height: f64) -> MouthShape {
    let bend = |edge: Contour| {
        std::array::from_fn(|i| {
            let x = i as f64 / 16.0 - 1.0;
            edge[i] + form * height * 0.25 * (1.0 - x * x)
        })
    };
    MouthShape {
        width: base.width * (1.0 + 0.05 * form),
        upper: bend(base.upper),
        lower: bend(base.lower),
        teeth_fraction: base.teeth_fraction,
    }
}

/// The mouth guide from pictures keyed by shape: Open, and Closed unless the
/// stack's mouth layer stands for it.
fn mouth_guide(mut pictures: BTreeMap<MouthName, Rgba8>, stack: &Stack) -> Result<MouthGuide> {
    use MouthName::{Closed, ClosedHappy, ClosedSad, Half, HalfHappy, HalfSad, Open, Round, Wide};
    let open_image = pictures
        .remove(&Open)
        .ok_or_else(|| refused("mouth pictures need an open mouth"))?;
    let closed_image = match pictures.remove(&Closed) {
        Some(picture) => picture,
        None => stack
            .get("mouth")
            .ok_or_else(|| refused("missing closed mouth"))?
            .image
            .clone(),
    };
    let seam = Stroke::mouth(&closed_image, Closed)?;
    let aperture = Stroke::mouth(&open_image, Open)?;
    let reference_width = seam.width();
    let closed = seam.shape(Closed, reference_width);
    let open = aperture.shape(Open, reference_width);
    let height = open
        .lower
        .iter()
        .zip(&open.upper)
        .map(|(a, b)| a - b)
        .fold(0.0, f64::max);
    let read = |name, fallback| -> Result<MouthShape> {
        let Some(picture) = pictures.get(&name) else {
            return Ok(fallback);
        };
        Ok(Stroke::mouth(picture, name)?.shape(name, reference_width))
    };
    let mut half = read(Half, between(&closed, &open, 0.5, 1.0))?;
    let mut wide = read(Wide, between(&closed, &open, 0.32, 1.18))?;
    let mut round = read(Round, between(&closed, &open, 0.85, 0.68))?;
    // Separately cropped pictures can put the widest smile inside the
    // closed corners. Recover a consistent scale for the smaller swatches.
    if wide.width < closed.width {
        let fit = |shape: &mut MouthShape, width: f64| {
            let gain = (width / shape.width).clamp(1.0, 1.5);
            shape.width *= gain;
            for y in shape.upper.iter_mut().chain(&mut shape.lower) {
                *y *= gain;
            }
        };
        fit(&mut wide, closed.width);
        fit(&mut half, f64::midpoint(closed.width, open.width));
        fit(&mut round, open.width * 0.5);
    }
    let mut guide = MouthGuide {
        shapes: std::array::from_fn(|_| closed.clone()),
        art: MouthArtwork {
            open_image,
            smile_image: None,
            closed_image,
            open_corners: aperture.corners,
            closed_corners: seam.corners,
            reference_width,
            line_width: (reference_width * 0.018).max(1.0),
        },
    };
    guide[Round] = round;
    guide[Wide] = wide;
    guide[ClosedHappy] = read(ClosedHappy, expressive(&closed, 1.0, height))?;
    guide[ClosedSad] = read(ClosedSad, expressive(&closed, -1.0, height))?;
    let half_happy = open_smile(&half, &closed, &guide[ClosedHappy]);
    guide[HalfHappy] = read(HalfHappy, half_happy)?;
    guide[HalfSad] = read(HalfSad, expressive(&half, -1.0, height))?;
    guide[Half] = half;
    guide[Open] = open;
    if guide[Wide].teeth_fraction == 1.0 {
        guide.art.smile_image = pictures.remove(&Wide);
    }
    Ok(guide)
}

/// A mouth guide drawn from the stack's own closed mouth, for a character
/// given no mouth art: see [`crate::drawn_mouth`]. `None` when the mouth
/// shows no line to part or its opening could not be placed.
pub fn drawn_mouth(stack: &Stack, anchors: &Anchors) -> Option<MouthGuide> {
    let lips = stack.get("mouth")?;
    let bounds = anchors.mouth.as_ref()?;
    let guide = mouth_guide(drawn_mouth::pictures(&lips.image)?.into(), stack).ok()?;
    expr::lip_ends(lips, &anchors.roll, bounds)?;
    let guides = ExpressionGuides {
        mouth: Some(guide),
        closed_eyes: None,
    };
    guides.check().ok()?;
    guides.mouth
}

/// Whether a texel is of a line rather than of a shade.
const fn inked([.., alpha]: &[u8; 4]) -> bool {
    *alpha > 100
}

/// A closed eye in parts: the stroke of its lash alone, the whole lash, and the
/// crease of the lid if one is drawn above it.
fn lash_and_fold(mut image: Rgba8) -> (Mask, Rgba8, Option<Rgba8>) {
    let marks = label(&image.map(|p| p[3] > 25), true);
    // A faint shade beside the lash can be larger.
    let (areas, windows) = (marks.counts(&image.map(inked)), marks.windows());
    let Some(largest) = (0..marks.count).max_by_key(|&i| areas[i]) else {
        return (image.map(|_| false), image, None);
    };
    // Where the lash is drawn in several strokes, the next one goes on beside
    // the last and no farther up or down than they are thick.
    let mut lash = windows[largest];
    let thick = areas[largest] / lash.w();
    let mut strokes = vec![1 + largest];
    let goes_on = |mark: usize, lash: Window| {
        let next = windows[mark - 1];
        let shared = next.x1.min(lash.x1).saturating_sub(next.x0.max(lash.x0));
        let apart = next.y0.max(lash.y0).saturating_sub(next.y1.min(lash.y1));
        2 * shared < next.w() && apart <= thick && 10 * areas[mark - 1] > areas[largest]
    };
    while let Some(mark) =
        (1..=marks.count).find(|&mark| !strokes.contains(&mark) && goes_on(mark, lash))
    {
        let next = windows[mark - 1];
        lash.x0 = lash.x0.min(next.x0);
        lash.x1 = lash.x1.max(next.x1);
        lash.y0 = lash.y0.min(next.y0);
        lash.y1 = lash.y1.max(next.y1);
        strokes.push(mark);
    }
    let stroke = marks.mask_where(|mark| strokes.contains(&mark));
    let above = |mark: usize| {
        let window = windows[mark - 1];
        !strokes.contains(&mark) && window.y0 + window.y1 < lash.y0 + lash.y1
    };
    let wide = |mark: usize| windows[mark - 1].w() * 3 > lash.w();
    let fold = (1..=marks.count).any(|mark| above(mark) && wide(mark));
    let fold = fold.then(|| {
        let part = dilate(&marks.mask_where(above), &disk(2), 1).and_not(&stroke);
        let mut fold = image.clone();
        fold.fill_where(&part.not(), [0; 4]);
        image.fill_where(&part, [0; 4]);
        fold
    });
    (stroke, image, fold)
}

impl ExpressionPictures {
    /// Whether there is a closed eye among them.
    #[must_use]
    pub fn has_blinks(&self) -> bool {
        self.blinks.iter().any(Option::is_some)
    }

    fn mouth(&self, stack: &Stack) -> Result<MouthGuide> {
        let mut pictures = BTreeMap::new();
        for (&name, bytes) in &self.mouths {
            pictures.insert(name, images::read(bytes, &format!("{name:?} mouth"))?);
        }
        mouth_guide(pictures, stack)
    }

    pub(crate) fn apply(&self, stack: &Stack, guides: &mut ExpressionGuides) -> Result<()> {
        if !self.mouths.is_empty() {
            if guides.mouth.is_some() {
                return Err(refused("choose either mouth pictures or a mouth sheet"));
            }
            guides.mouth = Some(self.mouth(stack)?);
        }
        if self.has_blinks() {
            if guides.closed_eyes.is_some() {
                return Err(refused(
                    "choose either separate blinks or a closed-eye picture",
                ));
            }
            let mut eyes = BTreeMap::new();
            for (side, bytes) in SIDES.into_iter().zip(&self.blinks) {
                let Some(bytes) = bytes else {
                    continue;
                };
                let name = format!("blink-{side}");
                let (stroke, lash_image, fold_image) = lash_and_fold(images::read(bytes, &name)?);
                let solid = stroke.zip(&lash_image, |&stroke, p| stroke && inked(p));
                let stroke = Stroke::trace(&solid, &name)?;
                let reference_height = stack
                    .get(&format!("eye-aperture-{side}"))
                    .ok_or_else(|| refused(format!("{name} needs its eye aperture")))?
                    .image
                    .h() as f64;
                eyes.insert(
                    side,
                    ClosedEye {
                        samples: stroke.seam(reference_height),
                        lash_image,
                        fold_image,
                        corners: stroke.corners,
                        reference_height,
                    },
                );
            }
            guides.closed_eyes = Some(eyes);
        }
        guides.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::tests::character;
    use crate::grid::Rgb8;
    use crate::ops::pil;
    use crate::{Character, ExpressionArt};
    use catchlight_extension_expressions::{Expressions, Group};

    fn drawing(width: usize, height: usize) -> Rgba8 {
        Rgba8::from_fn(height + 4, width + 4, |y, x| {
            let dx = (x as f64 - 2.0) * 2.0 / (width - 1) as f64 - 1.0;
            let dy = (y as f64 - 2.0) * 2.0 / (height - 1) as f64 - 1.0;
            [60, 20, 20, if dx * dx + dy * dy <= 1.0 { 255 } else { 0 }]
        })
    }

    #[test]
    fn a_pale_glow_round_the_lips_does_not_widen_their_line() {
        let image = Rgba8::from_fn(16, 60, |y, x| {
            if (6..54).contains(&x) && (7..10).contains(&y) {
                [90, 40, 40, 255]
            } else if (1..59).contains(&x) && (2..14).contains(&y) {
                [250, 235, 225, 255]
            } else {
                [0; 4]
            }
        });
        let lip = Layer::new("mouth", [100.0, 50.0, 30.0, 8.0], image);
        let roll = Roll {
            angle: 0.0,
            pivot: DVec2::ZERO,
        };
        let line = OwnLine::measure(&lip, &roll).unwrap();
        let ends = [dvec2(103.25, 54.25), dvec2(126.75, 54.25)];
        for (found, wanted) in line.ends.into_iter().zip(ends) {
            assert!(found.distance(wanted) < 1e-6, "{found}");
        }
        assert!((line.below[16] - 0.75).abs() < 1e-6, "{}", line.below[16]);
        assert!(line.curve.at(0.5).abs() < 1e-6);
    }

    #[test]
    fn embedded_pictures_supply_eyes_and_mouth_without_new_requests() {
        let drawing_png = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in crate::parts::tests::complete(character().layers) {
            layers
                .push(serde_json::json!({"name":layer.name,"file":layer.name,"place":layer.place}));
            textures.insert(layer.name, pil::encode_png(&layer.image).unwrap());
        }
        for (name, w, h) in [
            ("mouth", 101, 5),
            ("open", 91, 51),
            ("l", 25, 3),
            ("r", 27, 3),
        ] {
            textures.insert(name.to_owned(), pil::encode_png(&drawing(w, h)).unwrap());
        }
        let doc = serde_json::json!({"world":[300,400],"layers":layers,"mouths":{"open":"open"},"blinks":["l","r"]});
        let c = Character::from_layer_stack(
            &serde_json::to_vec(&doc).unwrap(),
            &textures,
            &drawing_png,
        )
        .unwrap();
        assert!(c.request(crate::Drawing::MouthSheet).unwrap().is_none());
        assert!(c.request(crate::Drawing::ClosedEyes).unwrap().is_none());
        let guides = c.guides(&ExpressionArt::default()).unwrap();
        assert_eq!(guides.mouth.unwrap()[MouthName::Open].width, 0.9);
        let eyes = guides.closed_eyes.unwrap();
        assert_eq!(
            [eyes["l"].lash_image.w(), eyes["r"].lash_image.w()],
            [29, 31]
        );
        let mut extra = ExpressionPictures::default();
        extra
            .mouths
            .insert(MouthName::Round, pil::encode_png(&drawing(41, 37)).unwrap());
        let merged = c
            .guides_with_pictures(&ExpressionArt::default(), &extra)
            .unwrap();
        assert_eq!(merged.mouth.unwrap()[MouthName::Round].width, 0.4);
    }

    #[test]
    fn a_hidden_eye_needs_no_blink_and_the_other_still_closes() {
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in crate::parts::tests::complete(character().layers) {
            if layer.name.ends_with("-r") && layer.name != "eyebrow-r" {
                continue;
            }
            layers
                .push(serde_json::json!({"name":layer.name,"file":layer.name,"place":layer.place}));
            textures.insert(layer.name, pil::encode_png(&layer.image).unwrap());
        }
        textures.insert("l".to_owned(), pil::encode_png(&drawing(25, 3)).unwrap());
        let white = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let doc = serde_json::json!({"world":[300,400],"layers":layers,"blinks":["l",null]});
        let doc = serde_json::to_vec(&doc).unwrap();
        let c = Character::from_layer_stack(&doc, &textures, &white).unwrap();
        let model = c.build(&ExpressionArt::default()).unwrap();
        let has = |name: &str| {
            let id = crate::rig::fixture::param(name).unwrap();
            model.param(&id).is_some()
        };
        assert!(has("eye_left_open") && !has("eye_right_open"));
        let closed = crate::rig::fixture::node("eyelash-closed-l").unwrap();
        assert!(model.node(&closed).is_some());
    }

    #[test]
    fn painted_lips_and_lower_highlights_stay_outside_the_opening() {
        use MouthName::{Closed, Open};
        let c = Character::from_stack(character(), Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut pictures = ExpressionPictures::default();
        pictures
            .mouths
            .insert(Closed, pil::encode_png(&drawing(101, 3)).unwrap());
        for (ink, tongue, lip) in [
            ([25, 10, 15, 255], [56, 39, 35, 255], [110, 64, 63, 255]),
            (
                [163, 115, 110, 255],
                [180, 146, 139, 255],
                [243, 202, 175, 255],
            ),
            (
                [125, 48, 45, 255],
                [247, 172, 169, 255],
                [254, 226, 212, 255],
            ),
        ] {
            let picture = Rgba8::from_fn(48, 105, |y, x| match (y, x) {
                (13..17, 25..80) | (40..43, 33..65) => [248, 246, 240, 255],
                (12..21, 2..103) => ink,
                (21..32, 2..103) => tongue,
                (9..36, 2..103) => lip,
                _ => [0; 4],
            });
            pictures
                .mouths
                .insert(Open, pil::encode_png(&picture).unwrap());
            let guides = c
                .guides_with_pictures(&ExpressionArt::default(), &pictures)
                .unwrap();
            let open = &guides.mouth.as_ref().unwrap()[Open];
            assert!((open.lower[16] - open.upper[16] - 0.19).abs() < 0.001);
            assert_eq!(open.teeth_fraction, 0.25);
        }
        // A narrow patch of contrast cannot establish the lip boundary.
        // Preserve the drawn aperture without turning a highlight into teeth.
        let faint = Rgba8::from_fn(24, 105, |y, x| match (y, x) {
            (4..8, 30..75) => [245, 246, 244, 255],
            (8..20, 40..65) => [62, 58, 60, 255],
            (2..22, 2..103) => [172, 136, 134, 255],
            _ => [0; 4],
        });
        pictures
            .mouths
            .insert(Open, pil::encode_png(&faint).unwrap());
        let guides = c
            .guides_with_pictures(&ExpressionArt::default(), &pictures)
            .unwrap();
        let open = &guides.mouth.as_ref().unwrap()[Open];
        assert_eq!((open.width, open.teeth_fraction), (1.0, 0.0));
    }

    #[test]
    fn a_broken_seam_and_a_cropped_grin_keep_the_resting_corners() {
        use MouthName::{Closed, Half, Open, Round, Wide};
        let c = Character::from_stack(character(), Rgb8::new(400, 300, [255; 3])).unwrap();
        let closed = Rgba8::from_fn(32, 105, |y, x| match (y, x) {
            (8..10, 2..44 | 60..103) => [55, 24, 19, 255],
            (7..11, 2..103) | (11..26, 22..86) => [235, 195, 172, 255],
            _ => [0; 4],
        });
        let wide = Rgba8::from_fn(28, 85, |y, x| match (y, x) {
            // The antialiased rim meets each end of this bright row
            // diagonally, with a strip of lighter lip along both sides.
            (6..19, 10..75) => [250, 245, 243, 255],
            (6..19, 2..9 | 76..83) | (5 | 19, 2..10 | 75..83) => [60, 20, 20, 255],
            (2..24, 2..83) => [235, 195, 172, 255],
            _ => [0; 4],
        });
        let mut pictures = ExpressionPictures::default();
        for (name, image) in [
            (Open, drawing(81, 43)),
            (Closed, closed),
            (Wide, wide),
            (Half, drawing(69, 23)),
            (Round, drawing(33, 29)),
        ] {
            pictures
                .mouths
                .insert(name, pil::encode_png(&image).unwrap());
        }
        let guides = c
            .guides_with_pictures(&ExpressionArt::default(), &pictures)
            .unwrap();
        let mouth = guides.mouth.unwrap();
        assert!(mouth[Closed].upper[16].abs() < 0.005);
        assert_eq!(mouth[Wide].teeth_fraction, 1.0);
        assert!(mouth[Wide].width >= 1.0);
        assert!(mouth[Half].width > mouth[Open].width);
        for shape in [Wide, Round] {
            for end in [0, 32] {
                assert_eq!(mouth[shape].upper[end], mouth[shape].lower[end]);
            }
        }
    }

    #[test]
    fn a_cropped_opening_supplies_enough_tooth_to_cover_an_entire_grin() {
        use crate::rig::fixture::{node, param};
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, textured};
        use MouthName::{Closed, Open, Wide};

        let c = Character::from_stack(character(), Rgb8::new(400, 300, [255; 3])).unwrap();
        let open = Rgba8::from_fn(45, 85, |y, x| match (y, x) {
            (3..9, 9..76) => [242, 240, 237, 255],
            (1..43, 2..83) => [74, 22, 24, 255],
            _ => [0; 4],
        });
        let wide = Rgba8::from_fn(29, 107, |y, x| match (y, x) {
            (12..16, 8..99) => [198, 206, 201, 255],
            (5..24, 8..99) => [232, 238, 234, 255],
            (4..25, 2..105) => [55, 19, 18, 255],
            _ => [0; 4],
        });
        let mut pictures = ExpressionPictures::default();
        for (name, image) in [(Closed, drawing(101, 5)), (Open, open), (Wide, wide)] {
            pictures
                .mouths
                .insert(name, pil::encode_png(&image).unwrap());
        }
        let guides = c
            .guides_with_pictures(&ExpressionArt::default(), &pictures)
            .unwrap();
        let model = c.build_with_guides(&guides).unwrap();
        let pose = [
            (param("mouth_open").unwrap(), 0.4),
            (param("mouth_width").unwrap(), 1.0),
        ];
        let (hole, teeth) = (node("mouth-cavity").unwrap(), node("mouth-teeth").unwrap());
        let pose = geometry(
            &model,
            &pose.each_ref().map(|(id, x)| (id, *x)),
            [&hole, &teeth],
        )
        .unwrap();
        let centre = |part| {
            let (mesh, paint) = textured(&model, part).unwrap();
            let x = paint.w() / 2;
            let mut solid = (0..paint.h()).filter(|&y| paint[(y, x)] >= 128);
            let ys = [solid.next().unwrap(), solid.next_back().unwrap()];
            let uv = ys.map(|y| dvec2(0.5, (y as f64 + 0.5) / paint.h() as f64));
            let edges = bind(&mesh.uvs, &mesh.tris, &uv).evaluate(&pose[part]);
            [0, 1].map(|i| edges[i].unwrap().y)
        };
        let [top, bottom] = centre(&hole);
        let [above, below] = centre(&teeth);
        assert!(
            above >= top - 0.35 && below <= bottom + 0.5,
            "{above} {top} {bottom} {below}"
        );

        // Only the smile has a shaded line between two rows of teeth.
        // It should appear inside the posed opening, not above the lip.
        let catchlight_core::ModelNodeKind::Part(part) = &model.node(&teeth).unwrap().kind else {
            panic!("missing teeth");
        };
        let paint = model.texture(part.albedo().unwrap()).unwrap();
        let paint = pil::decode_rgba(&paint.data).unwrap();
        let rows = (0..paint.h()).filter(|&y| {
            let [r, g, _, a] = paint[(y, paint.w() / 2)];
            a > 200 && r < 215 && g > r
        });
        let uv: Vec<_> = rows
            .map(|y| dvec2(0.5, (y as f64 + 0.5) / paint.h() as f64))
            .collect();
        let (mesh, _) = textured(&model, &teeth).unwrap();
        let line = bind(&mesh.uvs, &mesh.tris, &uv).evaluate(&pose[&teeth]);
        assert!(
            line.into_iter()
                .flatten()
                .any(|p| (bottom..top).contains(&p.y))
        );
    }

    #[test]
    fn a_crease_over_a_shut_eye_is_not_taken_for_its_lash() {
        type Marks<'a> = &'a [([usize; 2], [usize; 2])];
        let drawn = |marks: Marks| {
            Rgba8::from_fn(40, 80, |y, x| {
                let on = |([y0, y1], [x0, x1]): &([usize; 2], [usize; 2])| {
                    (*y0..*y1).contains(&y) && (*x0..*x1).contains(&x)
                };
                [60, 20, 20, if marks.iter().any(on) { 255 } else { 0 }]
            })
        };
        let lash = ([28, 32], [5, 75]);
        let (crease, more) = (([8, 10], [15, 65]), ([14, 16], [4, 14]));
        let (stroke, shut, fold) = lash_and_fold(drawn(&[lash, crease, more]));
        let alpha = |image: &Rgba8| image.map(|p| p[3]).into_data();
        assert!(alpha(&shut) == alpha(&drawn(&[lash])));
        assert!(alpha(&fold.unwrap()) == alpha(&drawn(&[crease, more])));
        assert_eq!(stroke.count(), 4 * 70);

        let tick = ([20, 24], [70, 74]);
        let (stroke, shut, fold) = lash_and_fold(drawn(&[lash, tick]));
        assert!(fold.is_none());
        assert!(alpha(&shut) == alpha(&drawn(&[lash, tick])));
        assert_eq!(stroke.count(), 4 * 70);

        let broken = [([28, 32], [5, 45]), ([25, 29], [48, 75])];
        let (stroke, shut, fold) = lash_and_fold(drawn(&[broken[0], broken[1], crease]));
        assert!(alpha(&shut) == alpha(&drawn(&broken)));
        assert!(alpha(&fold.unwrap()) == alpha(&drawn(&[crease])));
        assert_eq!(stroke.count(), 4 * (40 + 27));

        // A faint shade below it, which is larger.
        let shade = Rgba8::from_fn(40, 80, |y, x| match drawn(&[lash])[(y, x)] {
            [.., 0] if (34..40).contains(&y) => [60, 20, 20, 70],
            texel => texel,
        });
        assert_eq!(lash_and_fold(shade).0.count(), 4 * 70);
    }

    #[test]
    fn separate_pictures_supply_blinks_visemes_and_optional_overrides() {
        use MouthName::{Closed, Half, Open, Round, Wide};
        let mut stack = character();
        let index = stack.position("mouth").unwrap();
        stack.layers[index] = Layer::new("mouth", [140.0, 130.0, 20.0, 4.0], drawing(101, 5));
        let character = Character::from_stack(stack, Rgb8::new(400, 300, [255; 3])).unwrap();
        let png = |w, h| pil::encode_png(&drawing(w, h)).unwrap();
        let mut pictures = ExpressionPictures::default();
        pictures.mouths.insert(Open, png(91, 51));
        pictures.blinks = [png(25, 3), png(27, 3)].map(Some);
        let read = |pictures: &ExpressionPictures| {
            character
                .guides_with_pictures(&ExpressionArt::default(), pictures)
                .unwrap()
        };
        let guides = read(&pictures);
        let mouth = guides.mouth.as_ref().unwrap();
        assert_eq!(mouth[Open].width, 0.9);
        assert_eq!(mouth[Half].width, 0.95);
        assert!(mouth[Round].width < mouth[Open].width && mouth[Wide].width > 1.0);
        let eyes = guides.closed_eyes.as_ref().unwrap();
        assert_eq!(eyes["l"].lash_image.w(), 29);
        assert_eq!(eyes["r"].lash_image.w(), 31);

        pictures.mouths.insert(Closed, png(81, 5));
        pictures.mouths.insert(Round, png(41, 37));
        let changed = read(&pictures).mouth.unwrap();
        assert_eq!(changed[Open].width, 1.125);
        assert_eq!(changed[Round].width, 0.5);

        pictures.mouths.remove(&Open);
        assert!(
            character
                .guides_with_pictures(&ExpressionArt::default(), &pictures)
                .is_err()
        );
        let model = character.build_with_guides(&guides).unwrap();
        let cavity = crate::rig::fixture::node("mouth-cavity").unwrap();
        let width = |funnel| {
            let pose = [
                ("mouth_open", 0.3),
                ("mouth_width", -1.0),
                ("mouth_funnel", funnel),
            ]
            .map(|(name, value)| (crate::rig::fixture::param(name).unwrap(), value));
            let points = crate::rigmeasure::geometry(
                &model,
                &pose.each_ref().map(|(id, x)| (id, *x)),
                [&cavity],
            )
            .unwrap();
            Rect::of(&points[&cavity]).w()
        };
        // A rounded vowel can drive both controls to their limits.
        assert!(width(2.0) > 0.9 * width(0.0));
        assert_eq!(
            model
                .extension::<Expressions>()
                .unwrap()
                .count(Group::Viseme),
            21
        );
    }
}
