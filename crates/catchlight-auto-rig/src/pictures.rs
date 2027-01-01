//! Guides from isolated, transparent drawings at a shared pixel scale.

use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use crate::drawn_mouth;
use crate::grid::{Mask, Rgba8};
use crate::images;
use crate::mouthsheet::teeth_share;
use crate::opening::{Below, Opening, Row};
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace};
use crate::paint::contact;
use crate::rig::expr::{self, Curve};
use crate::rig::expression_art::teeth_art;
use crate::rig::expression_guides::{
    ClosedFrom, Contour, ExpressionGuides, MouthArtwork, MouthGuide, MouthName, MouthShape, bow,
    lip_depth, open_smile,
};
use crate::rig::frame::{Anchors, Roll};
use crate::rig::layers::{Layer, Rect, SOLID, Stack};
use crate::{Result, RigError};

/// Drawings of single mouths, which need no sheet around them.
#[derive(Debug, Clone, Default)]
pub struct ExpressionPictures {
    /// Transparent PNGs. Supply Open and either Closed or a closed mouth
    /// layer. All other shapes are optional and override the inferred poses.
    pub mouths: BTreeMap<MouthName, Vec<u8>>,
}

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

struct Picture {
    image: Rgba8,
    /// The upper teeth of a mouth that our own code drew.
    teeth: Option<Mask>,
}

struct Stroke {
    corners: [DVec2; 2],
    upper: Contour,
    lower: Contour,
    teeth: [Option<Row>; 2],
    below: Below,
}

impl Stroke {
    fn mouth(Picture { image, teeth }: &Picture, name: MouthName) -> Result<Self> {
        let label = format!("{name:?} mouth");
        let solid = image.map(|p| p[3] > 100);
        let light = image.map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)));
        let outline = Self::trace(&solid, &label)?;
        if name.is_closed() {
            let seam = contact::seam(image).and_then(|seam| {
                let points = seam.line.iter().zip(&seam.below);
                let (xs, edge): (Vec<_>, Vec<_>) = points.map(|(p, ink)| (p.x, p.y + ink)).unzip();
                Some(Self {
                    below: Below::read(&light, &solid, &xs, &edge),
                    ..Self::line(&seam.line)?
                })
            });
            return Ok(seam
                .filter(|seam| seam.width() >= 0.85 * outline.width())
                .unwrap_or(outline));
        }
        if let Some(teeth) = teeth {
            let share = teeth_share(&solid, teeth, outline.corners[0].x, outline.width());
            let upper = teeth.any().then(|| Row::new(teeth.clone(), share, false));
            return Ok(Self {
                teeth: [upper, None],
                ..outline
            });
        }
        // A picture can show both lips and a patch of skin round the opening. One
        // that shows no line round it is taken as the opening itself.
        let Some(opening) = Opening::read(image) else {
            return Ok(outline);
        };
        let [top, bottom] = &opening.edges;
        Ok(Self {
            teeth: opening.teeth,
            below: Below::read(&light, &solid, &opening.xs, bottom),
            ..Self::between(&opening.xs, top, bottom)
        })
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
            teeth: [None, None],
            below: Below::NOTHING,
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
                teeth: [0.0; 2],
                bows: [bow(&seam); 2],
                lip: lip_depth(&self.below.lip) / scale,
                shadow: self.below.shadow,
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
                        (depth.sqrt(), 0.85)
                    } else {
                        (depth, 0.6)
                    };
                    *y += weight * (centre * arc - *y);
                }
            }
        }
        let share = |row: &Option<Row>| row.as_ref().map_or(0.0, |row| row.share);
        let mut bows = [bow(&upper), bow(&lower)];
        for (bow, row) in bows.iter_mut().zip(&self.teeth) {
            if let Some(row) = row {
                *bow = row.bow(self.corners) / scale;
            }
        }
        MouthShape {
            width,
            upper,
            lower,
            teeth: self.teeth.each_ref().map(share),
            bows,
            lip: lip_depth(&self.below.lip) / scale,
            shadow: self.below.shadow,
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
        teeth: open.teeth.map(|share| amount * share),
        bows: std::array::from_fn(|i| mix(closed.bows[i], open.bows[i])),
        lip: open.lip,
        shadow: open.shadow,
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
        ..base.clone()
    }
    .with_teeth(base)
}

/// The mouth guide from pictures keyed by shape: Open, and Closed unless the
/// stack's mouth layer stands for it.
fn mouth_guide(mut pictures: BTreeMap<MouthName, Picture>, stack: &Stack) -> Result<MouthGuide> {
    use MouthName::{Closed, ClosedHappy, ClosedSad, Half, HalfHappy, HalfSad, Open, Round, Wide};
    let open_picture = pictures
        .remove(&Open)
        .ok_or_else(|| refused("mouth pictures need an open mouth"))?;
    let closed_from = if pictures.contains_key(&Closed) {
        ClosedFrom::Picture
    } else {
        ClosedFrom::Drawing
    };
    let closed_picture = match pictures.remove(&Closed) {
        Some(picture) => picture,
        None => Picture {
            image: stack
                .get("mouth")
                .ok_or_else(|| refused("missing closed mouth"))?
                .image
                .clone(),
            teeth: None,
        },
    };
    let seam = Stroke::mouth(&closed_picture, Closed)?;
    let aperture = Stroke::mouth(&open_picture, Open)?;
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
    let grin = pictures
        .get(&Wide)
        .map(|picture| Stroke::mouth(picture, Wide));
    let grin = grin.transpose()?;
    let mut half = read(Half, between(&closed, &open, 0.5, 1.0))?;
    let mut wide = grin.as_ref().map_or_else(
        || between(&closed, &open, 0.32, 1.18),
        |grin| grin.shape(Wide, reference_width),
    );
    let mut round = read(Round, between(&closed, &open, 0.85, 0.68))?;
    // Separately cropped pictures can put the widest smile inside the
    // closed corners. Recover a consistent scale for the smaller swatches,
    // though not at once where a pixel decides it.
    let inside = ((1.0 - wide.width / closed.width) / 0.05).clamp(0.0, 1.0);
    if inside > 0.0 {
        let fit = |shape: &mut MouthShape, width: f64| {
            let gain = 1.0 + inside * ((width / shape.width).clamp(1.0, 1.5) - 1.0);
            shape.width *= gain;
            let lips = shape.upper.iter_mut().chain(&mut shape.lower);
            for y in lips.chain(&mut shape.bows).chain([&mut shape.lip]) {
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
            open_image: open_picture.image,
            open_teeth: aperture.teeth.each_ref().map(|row| {
                let row = row.as_ref()?;
                Some(row.paint.clone())
            }),
            closed_image: closed_picture.image,
            closed_from,
            lip: Some(seam.below.lip.map(|depth| depth / reference_width)),
            teeth: [None, None],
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
    let grin = pictures.get(&Wide).zip(grin.as_ref());
    let grin = grin.map(|(picture, grin)| (Wide, &picture.image, grin.corners, &grin.teeth));
    let open = (
        Open,
        &guide.art.open_image,
        aperture.corners,
        &aperture.teeth,
    );
    guide.art.teeth = teeth_art(&guide, grin.into_iter().chain([open]));
    guide.compare_lips();
    Ok(guide)
}

/// A mouth guide drawn from the stack's own closed mouth, for a character
/// given no mouth art: see [`crate::drawn_mouth`]. `None` when the mouth
/// shows no line to part or its opening could not be placed.
pub fn drawn_mouth(stack: &Stack, anchors: &Anchors) -> Option<MouthGuide> {
    let lips = stack.get("mouth")?;
    let bounds = anchors.mouth.as_ref()?;
    let pictures = drawn_mouth::pictures(&lips.image)?.map(|drawn| {
        let teeth = Some(drawn.teeth);
        let image = drawn.image;
        (drawn.name, Picture { image, teeth })
    });
    let guide = mouth_guide(pictures.into(), stack).ok()?;
    expr::lip_ends(lips, &anchors.roll, bounds)?;
    guide.check().ok()?;
    Some(guide)
}

impl ExpressionPictures {
    fn mouth(&self, stack: &Stack) -> Result<MouthGuide> {
        let mut pictures = BTreeMap::new();
        for (&name, bytes) in &self.mouths {
            let image = images::read(bytes, &format!("{name:?} mouth"))?;
            pictures.insert(name, Picture { image, teeth: None });
        }
        mouth_guide(pictures, stack)
    }

    pub(crate) fn apply(&self, stack: &Stack, guides: &mut ExpressionGuides) -> Result<()> {
        if self.mouths.is_empty() {
            return Ok(());
        }
        if guides.mouth.is_some() {
            return Err(refused("choose either mouth pictures or a mouth sheet"));
        }
        let mouth = self.mouth(stack)?;
        mouth.check()?;
        guides.mouth = Some(mouth);
        Ok(())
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
    fn embedded_pictures_supply_the_mouth_without_a_new_request() {
        let drawing_png = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let mut textures = BTreeMap::new();
        let mut layers = Vec::new();
        for layer in crate::parts::tests::complete(character().layers) {
            layers
                .push(serde_json::json!({"name":layer.name,"file":layer.name,"place":layer.place}));
            textures.insert(layer.name, pil::encode_png(&layer.image).unwrap());
        }
        for (name, w, h) in [("mouth", 101, 5), ("open", 91, 51)] {
            textures.insert(name.to_owned(), pil::encode_png(&drawing(w, h)).unwrap());
        }
        let doc = serde_json::json!({"world":[300,400],"layers":layers,"mouths":{"open":"open"}});
        let c = Character::from_layer_stack(
            &serde_json::to_vec(&doc).unwrap(),
            &textures,
            &drawing_png,
        )
        .unwrap();
        assert!(c.request(crate::Drawing::MouthSheet).unwrap().is_none());
        let guides = c.guides(&ExpressionArt::default()).unwrap();
        assert_eq!(guides.mouth.unwrap()[MouthName::Open].width, 0.9);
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
    fn an_eye_beside_one_that_is_hidden_still_closes() {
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
        let white = pil::encode_rgb_png(&Rgb8::new(400, 300, [255; 3])).unwrap();
        let doc = serde_json::json!({"world":[300,400],"layers":layers});
        let doc = serde_json::to_vec(&doc).unwrap();
        let c = Character::from_layer_stack(&doc, &textures, &white).unwrap();
        let model = c.build(&ExpressionArt::default()).unwrap();
        let has = |name: &str| {
            let id = crate::rig::fixture::param(name).unwrap();
            model.param(&id).is_some()
        };
        assert!(has("eye_left_open") && !has("eye_right_open"));
        let shut = ["l", "r"].map(|side| {
            let name = format!("eyelash-shut-{side}");
            model.node(&crate::rig::fixture::node(&name).unwrap())
        });
        assert!(shut[0].is_some() && shut[1].is_none());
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
            assert!((open.gap() - 0.195).abs() < 0.01, "{}", open.gap());
            assert!((open.teeth[0] - 0.25).abs() < 0.03, "{:?}", open.teeth);
            assert_eq!(open.teeth[1], 0.0);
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
        assert_eq!((open.width, open.teeth), (1.0, [0.0; 2]));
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
        assert!(mouth[Wide].teeth[0] > 0.9);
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
            (param("mouth_open").unwrap(), 0.2),
            (param("mouth_width").unwrap(), 1.0),
        ];
        let [hole, teeth, below] =
            ["mouth-cavity", "mouth-teeth", "mouth-teeth-lower"].map(|name| node(name).unwrap());
        let pose = geometry(
            &model,
            &pose.each_ref().map(|(id, x)| (id, *x)),
            [&hole, &teeth, &below],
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
        let [[top, bottom], upper, lower] = [&hole, &teeth, &below].map(centre);
        assert!(
            upper[0] >= top - 0.35 && upper[1] <= lower[0] && lower[1] <= bottom + 0.5,
            "{top} {bottom} {upper:?} {lower:?}"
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
    fn separate_pictures_supply_visemes_and_optional_overrides() {
        use MouthName::{Closed, Half, Open, Round, Wide};
        let mut stack = character();
        let index = stack.position("mouth").unwrap();
        stack.layers[index] = Layer::new("mouth", [140.0, 130.0, 20.0, 4.0], drawing(101, 5));
        let character = Character::from_stack(stack, Rgb8::new(400, 300, [255; 3])).unwrap();
        let png = |w, h| pil::encode_png(&drawing(w, h)).unwrap();
        let mut pictures = ExpressionPictures::default();
        pictures.mouths.insert(Open, png(91, 51));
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
