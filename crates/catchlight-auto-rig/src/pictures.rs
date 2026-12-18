//! Guides from isolated, transparent drawings at a shared pixel scale.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use crate::drawn_mouth;
use crate::expressions::{decode, small_enough};
use crate::grid::{Mask, Rgba8};
use crate::mouthsheet::teeth_share;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::largest;
use crate::ops::math::{interp, linspace, percentiles_f32};
use crate::ops::pil;
use crate::rig::expr;
use crate::rig::expression_guides::{
    ClosedEye, Contour, ExpressionGuides, MouthArtwork, MouthGuide, MouthName, MouthShape,
};
use crate::rig::frame::{Anchors, SIDES};
use crate::rig::layers::Stack;
use crate::{Result, RigError};

#[derive(Debug, Clone, Default)]
pub struct ExpressionPictures {
    /// Transparent PNGs. Supply Open and either Closed or a closed mouth
    /// layer. All other shapes are optional and override the inferred poses.
    pub mouths: BTreeMap<MouthName, Vec<u8>>,
    /// Isolated closed lashes in character left, right order. Each shares
    /// its open aperture's pixel scale.
    pub blinks: Option<[Vec<u8>; 2]>,
}

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

fn image(bytes: &[u8], name: &str) -> Result<Rgba8> {
    decode(bytes, name, small_enough, pil::decode_rgba)
}

struct Stroke {
    corners: [DVec2; 2],
    upper: Contour,
    lower: Contour,
    teeth_fraction: f64,
}

impl Stroke {
    fn measure(image: &Rgba8, name: &str) -> Result<Self> {
        Self::trace(&image.map(|p| p[3] > 100), name)
    }

    fn mouth(image: &Rgba8, name: MouthName) -> Result<Self> {
        let label = format!("{name:?} mouth");
        let solid = image.map(|p| p[3] > 100);
        let outline = Self::trace(&solid, &label)?;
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
        let closed = name.is_closed();
        let level = dark
            + if closed {
                0.4 * (pale - dark)
            } else {
                // Exclude the lighter lip even if white teeth widen the range.
                (0.75 * (pale - dark)).min(0.85 * (lip - dark))
            };
        let ink = solid.zip(&light, |&on, &l| on && f64::from(l) <= level);
        let teeth = largest(&image.map(|&[r, g, b, a]| {
            let low = r.min(g).min(b);
            !closed && a > 100 && low > 185 && r.max(g).max(b) - low < 24
        }));
        let keep = largest(&ink.or(&teeth));
        let Ok(mut stroke) = Self::trace(&keep, &label) else {
            return Ok(outline);
        };
        if stroke.width() < 0.85 * outline.width() || (!closed && 2 * keep.count() < solid.count())
        {
            return Ok(outline);
        }
        if !closed {
            let teeth = teeth.and(&keep);
            // A small highlight on the lower lip must not set the tooth depth.
            if let (Some(row), Some(mouth)) = (teeth.bounds(), keep.bounds())
                && row.w() * 4 >= mouth.w()
                && row.y0 < mouth.y0 + mouth.h() / 2
            {
                stroke.teeth_fraction =
                    teeth_share(&keep, &teeth, stroke.corners[0].x, stroke.width());
            }
        }
        Ok(stroke)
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
        let grid = linspace(xs[0], xs[xs.len() - 1], 33);
        let sample = |ys: &[f64]| {
            let values: Vec<_> = grid.iter().map(|&x| interp(x, &xs, ys)).collect();
            gaussian_1d(&values, 0.8, Edge::Reflect)
        };
        let (top, bottom) = (sample(&top), sample(&bottom));
        let corners = [0, 32].map(|i| dvec2(grid[i], f64::midpoint(top[i], bottom[i])));
        let chord = linspace(corners[0].y, corners[1].y, 33);
        let relative = |ys: &[f64]| std::array::from_fn(|i| ys[i] - chord[i]);
        Ok(Self {
            corners,
            upper: relative(&top),
            lower: relative(&bottom),
            teeth_fraction: 0.0,
        })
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
        MouthShape {
            width,
            upper: self.upper.map(|y| y / scale),
            lower: self.lower.map(|y| y / scale),
            teeth_fraction: self.teeth_fraction,
        }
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
    let half = read(Half, between(&closed, &open, 0.5, 1.0))?;
    let mut guide = MouthGuide {
        shapes: std::array::from_fn(|_| closed.clone()),
        art: MouthArtwork {
            open_image,
            closed_image,
            open_corners: aperture.corners,
            closed_corners: seam.corners,
            reference_width,
            line_width: (reference_width * 0.018).max(1.0),
        },
    };
    guide[Round] = read(Round, between(&closed, &open, 0.85, 0.68))?;
    guide[Wide] = read(Wide, between(&closed, &open, 0.32, 1.18))?;
    guide[ClosedHappy] = read(ClosedHappy, expressive(&closed, 1.0, height))?;
    guide[ClosedSad] = read(ClosedSad, expressive(&closed, -1.0, height))?;
    guide[HalfHappy] = read(HalfHappy, expressive(&half, 1.0, height))?;
    guide[HalfSad] = read(HalfSad, expressive(&half, -1.0, height))?;
    guide[Half] = half;
    guide[Open] = open;
    Ok(guide)
}

/// A mouth guide drawn from the stack's own closed mouth, for a character
/// given no mouth art: see [`crate::drawn_mouth`]. `None` when the mouth
/// shows no line to part or its opening could not be placed.
pub fn drawn_mouth(stack: &Stack, anchors: &Anchors) -> Option<MouthGuide> {
    let lips = stack.get("mouth")?;
    let bounds = anchors.mouth.as_ref()?;
    let guide = mouth_guide(drawn_mouth::pictures(&lips.image)?.into(), stack).ok()?;
    expr::sheet_hole(Some(lips), &anchors.roll, bounds, &guide[MouthName::Open])?;
    let guides = ExpressionGuides {
        mouth: Some(guide),
        closed_eyes: None,
    };
    guides.check().ok()?;
    guides.mouth
}

impl ExpressionPictures {
    fn mouth(&self, stack: &Stack) -> Result<MouthGuide> {
        let mut pictures = BTreeMap::new();
        for (&name, bytes) in &self.mouths {
            pictures.insert(name, image(bytes, &format!("{name:?} mouth"))?);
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
        if let Some(blinks) = &self.blinks {
            if guides.closed_eyes.is_some() {
                return Err(refused(
                    "choose either separate blinks or a closed-eye picture",
                ));
            }
            let mut eyes = BTreeMap::new();
            for (side, bytes) in SIDES.into_iter().zip(blinks) {
                let name = format!("blink-{side}");
                let lash_image = image(bytes, &name)?;
                let stroke = Stroke::measure(&lash_image, &name)?;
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
                        fold_image: None,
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
    fn embedded_pictures_supply_eyes_and_mouth_without_new_requests() {
        let drawing_png = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in character().layers {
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
            false,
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
    fn painted_lips_and_lower_highlights_stay_outside_the_opening() {
        use MouthName::{Closed, Open};
        let c = Character::from_stack(character(), Rgb8::new(400, 300, [255; 3]), false).unwrap();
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
    fn separate_pictures_supply_blinks_visemes_and_optional_overrides() {
        use MouthName::{Closed, Half, Open, Round, Wide};
        let mut stack = character();
        let index = stack.position("mouth").unwrap();
        stack.layers[index] =
            crate::rig::layers::Layer::new("mouth", [140.0, 130.0, 20.0, 4.0], drawing(101, 5));
        let character = Character::from_stack(stack, Rgb8::new(400, 300, [255; 3]), false).unwrap();
        let png = |w, h| pil::encode_png(&drawing(w, h)).unwrap();
        let mut pictures = ExpressionPictures::default();
        pictures.mouths.insert(Open, png(91, 51));
        pictures.blinks = Some([png(25, 3), png(27, 3)]);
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
            crate::rig::layers::Rect::of(&points[&cavity]).w()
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
