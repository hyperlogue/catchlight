use catchlight_core::Model;

use crate::ExpressionPictures;
use crate::error::{Result, RigError};
use crate::expressions::{self, ArtRequest, Drawing, decode, enhance, on_white, small_enough};
use crate::face_landmarks::FaceLandmarker;
use crate::grid::Rgb8;
use crate::headgraph;
use crate::rig::build::{Rig, document};
use crate::rig::expression_guides::ExpressionGuides;
use crate::rig::fields::{self, Override};
use crate::rig::fits::{fit_hair_with, fit_mouth};
use crate::rig::frame::{self, Anchors};
use crate::rig::hair_flow::HairFlow;
use crate::rig::head_fit::{self, HeadFit};
use crate::rig::head_track::{self, Track};
use crate::rig::jaw_shadow::{with_chest_cast, with_wide_cast};
use crate::rig::layers::{
    HairPiece, Stack, with_chest_shadow_join, with_head_guide, with_neck_under_face,
};
use crate::rig::motion_fit::{DEFAULT_AMPLITUDE, DEFAULT_DAMPING};
use crate::rig::sway_map::{self, Maps};

#[derive(Debug, Clone, Default)]
pub struct ExpressionArt {
    pub mouth_sheet: Option<Vec<u8>>,
    pub closed_eyes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct FittedHead {
    stack: Stack,
    anchors: Anchors,
    tuning: fields::Tuning,
    track: Option<Track>,
    cast: headgraph::shadow::Cast,
}

fn prepare(stack: Stack, anchors: Anchors, middle: Option<&headgraph::Front>) -> Stack {
    let stack = with_head_guide(stack, Some(anchors), middle);
    with_chest_cast(with_neck_under_face(with_chest_shadow_join(
        with_wide_cast(stack),
    )))
}

#[derive(Debug, Clone)]
pub struct Character {
    picture: Rgb8,
    stack: Stack,
    anchors: Anchors,
    tune_hair: bool,
    head: Option<FittedHead>,
    tuning: Vec<Override>,
    hair_depth: std::collections::BTreeMap<String, crate::rig::hair_depth::Guide>,
    pub(crate) hair_sway: std::collections::BTreeMap<String, sway_map::Map>,
    pub(crate) pictures: ExpressionPictures,
    clothing: crate::Clothing,
}

impl Character {
    /// Start from repaired paint, before the head, chest and neck joins.
    /// The reference uses the same canvas as the stack.
    pub fn from_stack(stack: Stack, picture: Rgb8, tune_hair: bool) -> Result<Self> {
        let (height, width) = picture.shape();
        if stack.world.x != width as f64 || stack.world.y != height as f64 {
            return Err(RigError::Source(
                "reference and stack canvases differ".into(),
            ));
        }
        if let Some(layer) = stack.layers.iter().find(|l| {
            matches!(
                l.name.as_str(),
                "topwear"
                    | "bottomwear"
                    | "legwear"
                    | "footwear"
                    | "handwear"
                    | "legwear-l"
                    | "legwear-r"
                    | "handwear-l"
                    | "handwear-r"
                    | "footwear-l"
                    | "footwear-r"
                    | "trouser-l"
                    | "trouser-r"
            )
        }) {
            return Err(RigError::Source(format!(
                "{} is a garment tag, supply named torso, pelvis and limb pieces",
                layer.name
            )));
        }
        let stack = crate::rig::whole_limb::split_hands(stack);
        let anchors = frame::measure(&stack)?;
        Ok(Self {
            picture,
            stack,
            anchors,
            tune_hair,
            head: None,
            tuning: Vec::new(),
            hair_depth: Default::default(),
            hair_sway: Default::default(),
            pictures: ExpressionPictures::default(),
            clothing: crate::Clothing::new(),
        })
    }

    /// One line for each thing the given parts keep the rig from doing.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        crate::parts::notes(&self.stack.layers)
    }

    /// Original and cleaned textures keyed by the receiving layer's name.
    #[must_use]
    pub fn with_clothing(mut self, clothing: crate::Clothing) -> Self {
        self.clothing = clothing;
        self
    }

    /// Values that replace the rig's measured tuning, and what
    /// [`Self::fit_head`] found.
    #[must_use]
    pub fn with_tuning(mut self, tuning: Vec<Override>) -> Self {
        self.tuning = tuning;
        self
    }

    /// Place a depth PNG of any resolution over an individual hair or
    /// headwear layer.
    /// Black is behind the skull, mid-grey is at its centre, white is in
    /// front. The alpha channel is confidence in this override.
    pub fn with_hair_depth(mut self, name: &str, png: &[u8]) -> Result<Self> {
        let hair = |layer: &crate::rig::layers::Layer| {
            HairPiece::of(layer).is_some() || layer.tag == "headwear"
        };
        let (layer, map) = self.hair_map(name, png, "hair depth", hair)?;
        let key = layer.name.clone();
        match map.map(|map| crate::rig::hair_depth::Guide::new(layer, &map, self.anchors.rx)) {
            Some(guide) => self.hair_depth.insert(key, guide),
            None => self.hair_depth.remove(&key),
        };
        Ok(self)
    }

    /// Place a hair sway PNG of any resolution over an individual hair
    /// layer. Black is held to the head, white is the free tip, and greys
    /// between say how far along the lock the hair is. The alpha channel
    /// is confidence in this override.
    pub fn with_hair_sway(mut self, name: &str, png: &[u8]) -> Result<Self> {
        let hair = |layer: &crate::rig::layers::Layer| {
            HairPiece::of(layer).is_some() && layer.tag != "headwear"
        };
        let (layer, map) = self.hair_map(name, png, "hair sway", hair)?;
        let key = layer.name.clone();
        match map.map(|map| sway_map::Map::new(layer, &map, self.anchors.rx)) {
            Some(map) => self.hair_sway.insert(key, map),
            None => self.hair_sway.remove(&key),
        };
        Ok(self)
    }

    /// The hair layer called `name` and its grey map, or `None` for a map
    /// that is transparent throughout.
    fn hair_map(
        &self,
        name: &str,
        png: &[u8],
        what: &str,
        hair: impl Fn(&crate::rig::layers::Layer) -> bool,
    ) -> Result<(&crate::rig::layers::Layer, Option<crate::grid::Rgba8>)> {
        use crate::ops::pil;

        let layer = self
            .stack
            .layers
            .iter()
            .find(|l| {
                hair(l)
                    && l.tag != "hair-shadow"
                    && (l.name == name || l.name.replace(' ', "-") == name)
            })
            .ok_or_else(|| RigError::Source(format!("no hair layer named {name:?}")))?;
        let (rows, cols) = pil::shape(png)?;
        small_enough((rows, cols), what)?;
        let [_, _, width, height] = layer.place;
        // A map made in another frame would stretch over the layer.
        if (rows as f64 * width - cols as f64 * height).abs() > width.max(height) {
            return Err(RigError::Source(format!(
                "{what} must have the proportions of {name}"
            )));
        }
        let map = pil::decode_rgba(png)?;
        if map
            .data()
            .iter()
            .any(|&[r, g, b, a]| a != 0 && (r != g || g != b))
        {
            return Err(RigError::Source(format!(
                "expected grayscale {what} for {name}"
            )));
        }
        let painted = map.data().iter().any(|p| p[3] != 0);
        Ok((layer, painted.then_some(map)))
    }

    /// Fits the head's turn and nod to a head graph, the picture
    /// [`Drawing::HeadGraph`] asks for.
    pub fn fit_head(&mut self, graph: &[u8], landmarker: &FaceLandmarker) -> Result<HeadFit> {
        let mut timing = crate::Timings::start();
        let graph = decode(graph, "head graph", small_enough, on_white)?;
        let sent = headgraph::frame(&self.picture, &self.anchors)?;
        let read = headgraph::read(&graph, &sent, |picture, region, framing| {
            landmarker.locate_framed(picture, region, framing)
        });
        timing.stage("head landmarks");
        let fit = self.apply_guide(&graph, read);
        timing.stage("head fit and tracking");
        fit
    }

    fn apply_guide(&mut self, graph: &Rgb8, read: headgraph::Reading) -> Result<HeadFit> {
        if !read.doubts.is_empty() {
            let doubts = read.doubts.join(", ");
            return Err(RigError::Expression(format!(
                "unreadable head graph: {doubts}"
            )));
        }
        let middle = read
            .middle
            .map(|outline| headgraph::Front::new(outline, graph));
        // Keep the original layers and registration for expression art and
        // subsequent fits. Build from the exact surface the solver measured.
        let stack = prepare(self.stack.clone(), self.anchors.clone(), middle.as_ref());
        let anchors = frame::measure(&stack)?;
        // Keep the guide fit independent of the playback nod limit. Its
        // starting angles also serve as priors for the landmark solver.
        let start = fields::Tuning {
            nod_degrees: 4.5,
            ..fields::single_image_tuning(&anchors)
        };
        let mut fit = head_fit::fit(&anchors, &read.rest, &read.views, &start);
        let uncovered = fit.uncovered();
        if !uncovered.is_empty() {
            return Err(RigError::Expression(format!(
                "unreadable head graph: {}",
                uncovered.join(", ")
            )));
        }
        let mut fitted = start;
        fitted.apply(&fit.tuning);
        let misdrawn: Vec<bool> = fit.views.iter().map(head_fit::ViewPose::misdrawn).collect();
        let shown: Vec<headgraph::Pose> = fit.views.iter().map(head_fit::ViewPose::shown).collect();
        let mut track = head_track::track(
            &anchors,
            &read.rest,
            &read.views,
            &misdrawn,
            middle.as_ref().map(|front| &front.silhouette),
            &fitted,
        );
        if let (Some(track), Some(face), Some(front)) =
            (&mut track, stack.get("face"), middle.as_ref())
        {
            track.fit_forehead(&anchors, face, &front.silhouette);
        }
        fit.tracked = track.as_ref().map(|track| {
            head_fit::tracked_miss(&anchors, &read.rest, &read.views, &shown, &fitted, track)
        });
        let mut casts = read.casts;
        for view in fit.views.iter().filter(|view| view.misdrawn()) {
            casts[view.cell.cell()] = None;
        }
        self.head = Some(FittedHead {
            stack,
            anchors,
            tuning: fitted,
            track,
            cast: headgraph::shadow::Cast::fit(&casts),
        });
        Ok(fit)
    }

    pub fn request(&self, drawing: Drawing) -> Result<Option<ArtRequest>> {
        if self.has_picture(drawing) {
            return Ok(None);
        }
        expressions::request(drawing, &self.picture, &self.anchors)
    }

    #[must_use]
    pub fn has_picture(&self, drawing: Drawing) -> bool {
        match drawing {
            Drawing::MouthSheet => !self.pictures.mouths.is_empty(),
            Drawing::ClosedEyes => self.pictures.has_blinks(),
            Drawing::HeadGraph => false,
        }
    }

    pub fn build(self, art: &ExpressionArt) -> Result<Model> {
        let guides = self.guides(art)?;
        self.build_with_guides(&guides)
    }

    /// Read the expression art once for a family of tuning variants.
    pub fn guides(&self, art: &ExpressionArt) -> Result<ExpressionGuides> {
        self.guides_with_pictures(art, &ExpressionPictures::default())
    }

    /// Read separate mouth or blink images. For each feature, supply
    /// either the original sheet or the isolated drawings.
    pub fn guides_with_pictures(
        &self,
        art: &ExpressionArt,
        pictures: &ExpressionPictures,
    ) -> Result<ExpressionGuides> {
        let mut timing = crate::Timings::start();
        let mut guides = enhance(
            &self.stack,
            &self.anchors,
            &self.picture,
            art.mouth_sheet.as_deref(),
            art.closed_eyes.as_deref(),
        )?;
        if self.pictures.mouths.is_empty() && !self.pictures.has_blinks() {
            pictures.apply(&self.stack, &mut guides)?;
        } else if pictures.mouths.is_empty() && !pictures.has_blinks() {
            self.pictures.apply(&self.stack, &mut guides)?;
        } else {
            let mut merged = self.pictures.clone();
            merged.mouths.extend(pictures.mouths.clone());
            for (blink, given) in merged.blinks.iter_mut().zip(&pictures.blinks) {
                if given.is_some() {
                    blink.clone_from(given);
                }
            }
            merged.apply(&self.stack, &mut guides)?;
        }
        if guides.mouth.is_none() {
            guides.mouth = crate::pictures::drawn_mouth(&self.stack, &self.anchors);
        }
        timing.stage("expression guides");
        Ok(guides)
    }

    /// Reuse guides measured against this character's original stack.
    pub fn build_with_guides(self, guides: &ExpressionGuides) -> Result<Model> {
        let mut model = self.assemble(guides)?;
        crate::standard::move_to_controls(&mut model)?;
        crate::rig::coverage::grids(&mut model, [])?;
        Ok(model)
    }

    pub fn build_project(
        self,
        name: impl Into<String>,
        art: &ExpressionArt,
    ) -> Result<catchlight_project::Contents> {
        let guides = self.guides(art)?;
        Ok(self.build_project_with_guides(name, &guides)?.into())
    }

    /// A single entry ready to insert into an existing or a new Project.
    pub fn build_project_with_guides(
        mut self,
        name: impl Into<String>,
        guides: &ExpressionGuides,
    ) -> Result<catchlight_project::ProjectModel> {
        let clothing = std::mem::take(&mut self.clothing);
        let tune_hair = self.tune_hair;
        let (base, maps, flow) = self.base(guides)?;
        crate::tuning::create(name.into(), base, tune_hair, &maps, flow, clothing)
    }

    /// The model with its visemes still written as param settings.
    fn assemble(self, guides: &ExpressionGuides) -> Result<Model> {
        let tune_hair = self.tune_hair;
        let (base, maps, flow) = self.base(guides)?;
        let mut model = assemble(base, tune_hair, &maps)?;
        flow.fit(&mut model, [])?;
        Ok(model)
    }

    fn base(self, guides: &ExpressionGuides) -> Result<(Model, Maps, HairFlow)> {
        let mut timing = crate::Timings::start();
        guides.check()?;
        let mut rig = if let Some(head) = self.head {
            drop(self.stack);
            let mut rig = Rig::measured(
                &head.stack,
                head.anchors,
                head.tuning,
                Some(guides),
                &self.tuning,
            )?
            .with_track(head.track);
            rig.cast = head.cast;
            rig.limit_fitted_travel(&self.tuning);
            rig
        } else {
            let stack = prepare(self.stack, self.anchors, None);
            Rig::tuned(&stack, Some(guides), &self.tuning)?
        };
        rig.hair_depth = self.hair_depth;
        timing.stage("preparation");
        let file = document(&rig)?;
        let mut timing = crate::Timings::start();
        let maps = Maps::resolve(&self.hair_sway, &rig.stack, &file);
        let mut model = Model::from_clm_file(&file)?;
        fit_mouth(&mut model, guides.mouth.as_ref().zip(rig.mouth_hole()))?;
        timing.stage("model loading and mouth fit");
        crate::standard::mark_body(&mut model, crate::standard::Waypoints::of(&rig))?;
        crate::standard::name_arm_copies(&mut model)?;
        Ok((model, maps, HairFlow::new(&rig.stack, &file)))
    }
}

pub fn assemble(mut model: Model, tune_hair: bool, maps: &Maps) -> Result<Model> {
    let mut timing = crate::Timings::start();
    if tune_hair {
        fit_hair_with(&mut model, DEFAULT_AMPLITUDE, DEFAULT_DAMPING, maps)?;
    }
    crate::standard::author(&mut model)?;
    timing.stage("hair fit and controls");
    Ok(model)
}

#[cfg(test)]
mod tests {
    use catchlight_core::ParamId;
    use catchlight_extension_expressions::{Expressions, Group, Target};

    use super::*;
    use crate::expressions::tests::character;
    use crate::mouthsheet::tests::atlas;
    use crate::ops::pil;
    fn portrait() -> Character {
        let mut stack = character();
        stack.layers.retain(|layer| !layer.name.contains("hair"));
        stack.layers.push(crate::rig::layers::Layer::new(
            "blush-l",
            [166., 103., 26., 9.],
            crate::grid::Rgba8::new(9, 26, [215, 125, 105, 110]),
        ));
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        Character::from_stack(stack, reference, true).unwrap()
    }

    #[test]
    fn registered_hair_depth_separates_a_tie_and_tail_from_the_fringe() {
        use crate::grid::Rgba8;
        use crate::rig::layers::Layer;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};
        use catchlight_core::NodeId;
        use glam::{DVec2, dvec2};

        let mut stack = character();
        let index = stack.position("front hair").unwrap();
        stack.layers[index] = Layer::new(
            "front hair",
            [90., 20., 120., 100.],
            Rgba8::new(50, 60, [55, 70, 80, 255]),
        );
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let base = Character::from_stack(stack, reference, false).unwrap();
        let art = ExpressionArt::default();
        let map = |colour| pil::encode_png(&Rgba8::new(50, 60, colour)).unwrap();
        let blank = map([0; 4]);
        assert!(base.clone().with_hair_depth("face", &blank).is_err());
        assert!(base.clone().with_hair_depth("back-hair", &blank).is_err());
        assert!(
            base.clone()
                .with_hair_depth("front-hair", &map([1, 50, 70, 255]))
                .is_err()
        );
        let initial = base.clone().build(&art).unwrap();
        let ignored = base
            .clone()
            .with_hair_depth("front-hair", &blank)
            .unwrap()
            .build(&art)
            .unwrap();
        let tie = Rgba8::from_fn(50, 60, |y, x| {
            if y < 10 && (20..40).contains(&x) {
                [128, 128, 128, 255]
            } else {
                [0; 4]
            }
        });
        let tail = Rgba8::new(160, 130, [0, 0, 0, 255]);
        let model = base
            .with_hair_depth("front-hair", &pil::encode_png(&tie).unwrap())
            .unwrap()
            .with_hair_depth("back-hair", &pil::encode_png(&tail).unwrap())
            .unwrap()
            .build(&art)
            .unwrap();
        let parts = ["front-hair", "back-hair"].map(|s| NodeId::new(s).unwrap());
        let [yaw, pitch] = ["head_yaw", "head_pitch"].map(|s| ParamId::new(s).unwrap());
        let rest = geometry(&model, &[], &parts).unwrap();
        let points = [dvec2(-8., 170.), dvec2(8., 170.), dvec2(0., 100.)];
        let tracks = parts
            .each_ref()
            .map(|id| bind(&rest[id], &mesh(&model, id).unwrap().tris, &points));
        for sign in [-1., 1.] {
            let pose = [(&yaw, sign * 30.)];
            let without = geometry(&initial, &pose, &parts).unwrap();
            assert_eq!(geometry(&ignored, &pose, &parts).unwrap(), without);
            let moved = geometry(&model, &pose, &parts).unwrap();
            let front = tracks[0].evaluate(&moved[&parts[0]]);
            let back = tracks[1].evaluate(&moved[&parts[1]]);
            for i in 0..2 {
                assert!(front[i].unwrap().distance(points[i]) < 1., "{front:?}");
                assert!(sign * (back[i].unwrap().x - points[i].x) < -10., "{back:?}");
            }
            assert!(sign * front[2].unwrap().x > 10., "{front:?}");
            for nod in [-30., 30.] {
                let moved = geometry(&model, &[(&yaw, sign * 30.), (&pitch, nod)], &parts).unwrap();
                for id in &parts {
                    for [i, j, k] in mesh(&model, id).unwrap().tris {
                        let area = |p: &[DVec2]| (p[j] - p[i]).perp_dot(p[k] - p[i]);
                        assert!(area(&moved[id]) * area(&rest[id]) > 0., "{id} {sign} {nod}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_hair_sway_map_reaches_the_part_the_hair_fit_moves() {
        use crate::grid::Rgba8;
        use crate::rig::layers::Layer;
        use crate::rigmeasure::hair_parts;
        use catchlight_core::NodeId;

        let mut stack = character();
        let index = stack.position("front hair").unwrap();
        stack.layers[index] = Layer::new(
            "front hair",
            [90., 20., 120., 100.],
            Rgba8::new(50, 60, [55, 70, 80, 255]),
        );
        let mut shadow = Layer::new(
            "hair shadow",
            [100., 30., 100., 40.],
            Rgba8::new(20, 50, [20, 20, 30, 120]),
        );
        shadow.tag = "hair-shadow".into();
        stack.layers.insert(index, shadow);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let base = Character::from_stack(stack, reference, false).unwrap();
        let map = |h, w, colour| pil::encode_png(&Rgba8::new(h, w, colour)).unwrap();
        let grey = map(50, 60, [90, 90, 90, 255]);
        let refused = |layer: &str, png: &[u8]| {
            let error = base.clone().with_hair_sway(layer, png).unwrap_err();
            error.to_string()
        };
        assert!(refused("face", &grey).contains("no hair layer"));
        assert!(refused("hair-shadow", &map(20, 50, [90, 90, 90, 255])).contains("no hair layer"));
        let coloured = refused("front-hair", &map(50, 60, [1, 50, 70, 255]));
        assert!(coloured.contains("grayscale hair sway"), "{coloured}");
        let stretched = refused("front-hair", &map(60, 60, [90, 90, 90, 255]));
        assert!(
            stretched.contains("hair sway must have the proportions"),
            "{stretched}"
        );
        let mapped = base.clone().with_hair_sway("front-hair", &grey).unwrap();
        assert!(mapped.hair_sway.contains_key("front hair"));
        let cleared = mapped
            .clone()
            .with_hair_sway("front hair", &map(50, 60, [0; 4]));
        assert!(cleared.unwrap().hair_sway.is_empty());

        let guides = mapped.guides(&ExpressionArt::default()).unwrap();
        let (model, maps, _) = mapped.base(&guides).unwrap();
        let part = NodeId::new("front-hair").unwrap();
        let texture = maps.get(&part).unwrap();
        assert!(texture.trust.data().iter().all(|&t| t == 255));
        assert!(hair_parts(&model).contains(&part));
    }

    #[test]
    fn one_painted_lock_follows_its_grey_ramp_through_a_turn() {
        use crate::grid::Rgba8;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};
        use catchlight_core::NodeId;
        use glam::dvec2;

        let stack = character();
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let base = Character::from_stack(stack, reference, false).unwrap();
        // One continuous ridge. The lower half repeats the same profile
        // with a pixel-scale checkerboard that should not move the mesh.
        let ramp = Rgba8::from_fn(160, 130, |y, x| {
            let offset = x as f64 + 0.5 - 65.;
            let grey = (192. + 16. * (std::f64::consts::TAU * offset / 32.).cos()).round() as u8;
            let grey = if y < 80 {
                grey
            } else if (x + y).is_multiple_of(2) {
                grey + 24
            } else {
                grey - 24
            };
            [grey, grey, grey, 255]
        });
        let model = base
            .with_hair_depth("back-hair", &pil::encode_png(&ramp).unwrap())
            .unwrap()
            .build(&ExpressionArt::default())
            .unwrap();
        let parts = [NodeId::new("back-hair").unwrap()];
        let id = &parts[0];
        let yaw = ParamId::new("head_yaw").unwrap();
        let rest = geometry(&model, &[], &parts).unwrap();
        let points: Vec<_> = [145., 75.]
            .into_iter()
            .flat_map(|y| [-16., -8., 0., 8., 16.].map(move |x| dvec2(x, y)))
            .collect();
        let track = bind(&rest[id], &mesh(&model, id).unwrap().tris, &points);
        for sign in [-1., 1.] {
            let pose = [(&yaw, sign * 30.)];
            let moved = geometry(&model, &pose, &parts).unwrap();
            let travel: Vec<_> = track
                .evaluate(&moved[id])
                .into_iter()
                .zip(&points)
                .map(|(p, q)| sign * (p.unwrap().x - q.x))
                .collect();
            for row in travel.as_chunks::<5>().0 {
                for (low, mid) in [(0, 1), (4, 3)] {
                    assert!(row[mid] > row[low] + 1.5, "{travel:?}");
                    assert!(row[2] > row[mid] + 1.5, "{travel:?}");
                }
            }
            for i in 0..5 {
                assert!((travel[i] - travel[i + 5]).abs() < 0.3, "{travel:?}");
            }
        }
    }

    #[test]
    fn an_exact_guide_keeps_its_calibration_even_if_a_later_guide_fails() {
        use crate::rig::head_fit::tests::{rest, views};
        let mut character = portrait();
        let stack = prepare(character.stack.clone(), character.anchors.clone(), None);
        let anchors = frame::measure(&stack).unwrap();
        let expected = fields::Tuning {
            nod_degrees: 4.5,
            ..fields::single_image_tuning(&anchors)
        };
        let marks = rest(&anchors);
        let mut read = headgraph::Reading {
            rest: marks,
            views: views(&anchors, &marks, &expected),
            middle: None,
            casts: [None; 9],
            doubts: Vec::new(),
        };
        let graph = Rgb8::new(3, 3, [255; 3]);
        let fit = character.apply_guide(&graph, read.clone()).unwrap();
        assert!(fit.tuning.is_empty());
        read.doubts.push("missing middle view".into());
        assert!(character.apply_guide(&graph, read).is_err());
        let head = character.head.unwrap();
        assert_eq!(head.tuning, expected);
        assert_eq!(head.anchors, anchors);
    }

    #[test]
    fn a_graph_with_no_head_turned_one_way_is_refused() {
        use crate::rig::head_fit::tests::{drawn_at, rest};
        let mut character = portrait();
        let stack = prepare(character.stack.clone(), character.anchors.clone(), None);
        let anchors = frame::measure(&stack).unwrap();
        let drawn = fields::Tuning {
            turn_degrees: 30.0,
            nod_degrees: 12.0,
            ..fields::single_image_tuning(&anchors)
        };
        let marks = rest(&anchors);
        let leftward = |cell: headgraph::Pose| headgraph::Pose {
            yaw: -cell.yaw.abs(),
            ..cell
        };
        let read = headgraph::Reading {
            rest: marks,
            views: drawn_at(&anchors, &marks, &drawn, leftward),
            middle: None,
            casts: [None; 9],
            doubts: Vec::new(),
        };
        let refused = character.apply_guide(&Rgb8::new(3, 3, [255; 3]), read);
        assert_eq!(
            refused.unwrap_err().to_string(),
            "unreadable head graph: no view turns to the viewer's right"
        );
        assert!(character.head.is_none());
    }

    #[test]
    fn a_mouth_sheet_gives_the_model_visemes() {
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
            ..ExpressionArt::default()
        };
        let model = portrait().build(&art).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 21);
        let value = |viseme: &str, param: &str| {
            let param = ParamId::new(param).unwrap();
            let posed = evaluate(&model, &[], &[(viseme, 1.0)]);
            posed.into_iter().find(|(p, _)| *p == param).unwrap().1
        };
        assert!(value("aa", "mouth_open") > value("pp", "mouth_open"));
        assert!(value("uw", "mouth_funnel") > value("aa", "mouth_funnel"));
        assert!(value("ss", "teeth_upper_raise") < value("aa", "teeth_upper_raise"));

        let character = portrait();
        let guides = character.guides(&art).unwrap();
        let again = character.build_with_guides(&guides).unwrap();
        assert_eq!(model.to_clm_bytes().unwrap(), again.to_clm_bytes().unwrap());
    }

    /// What `catchlight-cli expression list` reports as warnings: the core's
    /// findings about refs the expressions use, then the group's own check.
    fn expression_warnings(model: &Model) -> Vec<String> {
        use catchlight_core::extension::Extension;
        let expressions = model.extension::<Expressions>().unwrap();
        let own = format!("{}/", Expressions::KEY);
        let mut out: Vec<String> = model
            .extension_warnings()
            .into_iter()
            .filter(|w| w.key.as_str() == Expressions::KEY)
            .map(|w| w.warning)
            .filter(|w| !w.code.starts_with(&own))
            .filter(|w| {
                w.subjects.is_empty()
                    || w.subjects
                        .iter()
                        .any(|r| expressions.uses(Group::Expression, r))
            })
            .map(|w| w.message)
            .collect();
        let own_check = expressions.check_group(Group::Expression, model);
        out.extend(own_check.into_iter().map(|w| w.message));
        out
    }

    #[test]
    fn a_build_maps_the_controls_and_sets_the_emotions() {
        use catchlight_extension_expressions::standard_emotions;
        use catchlight_extension_humanoid::Humanoid;
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
            ..ExpressionArt::default()
        };
        let model = portrait().build(&art).unwrap();
        let humanoid = model.extension::<Humanoid>().unwrap();
        let mut mapped: Vec<&str> = Vec::new();
        for (control, mapping) in humanoid.mappings() {
            assert_eq!(mapping.param.as_str(), control, "{control}");
            mapped.push(control);
        }
        mapped.sort_unstable();
        // The fixture has no brows or legs, so their controls stay unmapped,
        // but for the inner brow heights that the upper lids follow.
        let wanted = [
            "blush",
            "body_move_x",
            "body_move_y",
            "body_pitch",
            "body_roll",
            "body_yaw",
            "brow_left_inner_height",
            "brow_right_inner_height",
            "cheek_left_raise",
            "cheek_right_raise",
            "eye_left_gaze_x",
            "eye_left_gaze_y",
            "eye_left_open",
            "eye_left_squint",
            "eye_right_gaze_x",
            "eye_right_gaze_y",
            "eye_right_open",
            "eye_right_squint",
            "head_pitch",
            "head_roll",
            "head_yaw",
            "lip_lower_drop",
            "mouth_funnel",
            "mouth_open",
            "mouth_press",
            "mouth_smile",
            "mouth_width",
            "teeth_upper_raise",
            "tongue_out",
        ];
        assert_eq!(mapped, wanted);
        let expressions = model.extension::<Expressions>().unwrap();
        let names: Vec<String> = expressions.all(Group::Expression).map(|e| e.name).collect();
        assert_eq!(names, ["happy", "angry", "sad", "relaxed", "surprised"]);
        for emotion in standard_emotions() {
            let got = expressions.get(Group::Expression, &emotion.name).unwrap();
            let wanted: Vec<_> = emotion
                .settings
                .into_iter()
                .filter(|s| matches!(&s.target, Target::Control(c) if mapped.contains(&c.as_str())))
                .collect();
            assert_eq!(got.settings, wanted, "{}", emotion.name);
        }
        assert_eq!(expression_warnings(&model), Vec::<String>::new());
        assert_eq!(expressions.count(Group::Viseme), 21);
    }

    /// Every param's value once a player has applied the weighted
    /// expressions and visemes, as a frame would.
    fn evaluate(
        model: &Model,
        expressions: &[(&str, f32)],
        visemes: &[(&str, f32)],
    ) -> Vec<(ParamId, f32)> {
        use catchlight_core::Puppet;
        use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};
        let mut inputs = LiveInputs::default();
        for &(name, weight) in expressions {
            inputs.expressions.set(name, weight);
        }
        for &(name, weight) in visemes {
            inputs.visemes.set(name, weight);
        }
        let mut puppet = Puppet::new(model);
        AnimationPlayer::default().advance_with(&mut puppet, 0.0, Rig::of(model), &inputs);
        let ids: Vec<ParamId> = puppet.param_ids().cloned().collect();
        ids.into_iter()
            .map(|p| {
                let value = puppet
                    .param_value_posed(&p)
                    .or_else(|| puppet.param_limits(&p).map(|l| l.default))
                    .unwrap();
                (p, value)
            })
            .collect()
    }

    #[test]
    fn visemes_move_to_controls_only_where_every_setting_fits_and_play_the_same() {
        use catchlight_core::extension::Extension;
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
            ..ExpressionArt::default()
        };
        let character = portrait();
        let guides = character.guides(&art).unwrap();
        let before = character.assemble(&guides).unwrap();
        let after = portrait().build(&art).unwrap();

        let data = after.extension::<Expressions>().unwrap();
        let targets = |kind: fn(&Target) -> Option<String>| {
            let mut names: Vec<String> = data
                .all(Group::Viseme)
                .flat_map(|v| v.settings)
                .filter_map(|s| kind(&s.target))
                .collect();
            names.sort();
            names.dedup();
            names
        };
        assert_eq!(
            targets(|t| match t {
                Target::Control(c) => Some(c.clone()),
                Target::Param(_) => None,
            }),
            ["mouth_funnel", "mouth_open", "mouth_smile", "mouth_width"]
        );
        // Some value of each lies below rest, out of its one-sided control's
        // reach, and speech_weight has no control.
        assert_eq!(
            targets(|t| match t {
                Target::Param(p) => Some(p.as_str().to_string()),
                Target::Control(_) => None,
            }),
            [
                "lip_lower_drop",
                "speech_weight",
                "teeth_upper_raise",
                "tongue_out"
            ]
        );
        let codes: Vec<String> = after
            .extension_warnings()
            .into_iter()
            .filter(|w| w.key.as_str() == Expressions::KEY)
            .map(|w| w.warning.code.into_owned())
            .collect();
        assert_eq!(codes, Vec::<String>::new());

        let visemes: Vec<String> = data.names(Group::Viseme).map(String::from).collect();
        type Weighted<'a> = Vec<(&'a str, f32)>;
        let mut cases: Vec<(Weighted, Weighted)> = Vec::new();
        for v in &visemes {
            cases.push((vec![], vec![(v, 1.0)]));
            cases.push((vec![], vec![(v, 0.3)]));
            cases.push((vec![("happy", 1.0)], vec![(v, 0.5)]));
            cases.push((vec![("surprised", 0.6)], vec![(v, 0.3)]));
        }
        // ae/eh and ll/ao give teeth_upper_raise and tongue_out values on
        // both sides of rest.
        for pair in [["ae", "eh"], ["ll", "ao"], ["aa", "uw"], ["ss", "oy"]] {
            cases.push((vec![], vec![(pair[0], 0.5), (pair[1], 0.5)]));
            cases.push((vec![], vec![(pair[0], 0.3), (pair[1], 0.3)]));
            cases.push((vec![("sad", 0.5)], vec![(pair[0], 0.5), (pair[1], 0.5)]));
        }
        for (expressions, visemes) in &cases {
            let was = evaluate(&before, expressions, visemes);
            let is = evaluate(&after, expressions, visemes);
            assert_eq!(was.len(), is.len());
            for ((param, a), (_, b)) in was.iter().zip(&is) {
                assert!(
                    (a - b).abs() <= 1e-5,
                    "{param} {expressions:?} {visemes:?}: {a} before, {b} after"
                );
            }
        }
    }

    #[test]
    fn a_drawn_mouth_line_speaks_without_mouth_art() {
        let mut stack = character();
        let at = stack.position("mouth").unwrap();
        let line = crate::grid::Rgba8::from_fn(9, 101, |y, x| {
            let u = (x as f64 - 50.0) / 48.0;
            let on = u.abs() <= 1.0 && (y as f64 - 4.0 + u * u).abs() < 1.5;
            [70, 30, 30, if on { 255 } else { 0 }]
        });
        stack.layers[at] = crate::rig::layers::Layer::new("mouth", [140.0, 129.0, 20.0, 1.8], line);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let character = Character::from_stack(stack, reference, false).unwrap();
        let guides = character.guides(&ExpressionArt::default()).unwrap();
        let mouth = guides.mouth.as_ref().unwrap();
        assert!(
            mouth[crate::MouthName::Round].width < 0.8
                && mouth[crate::MouthName::Open].width > 0.95
        );
        let open = &mouth[crate::MouthName::Open];
        let gap = open.lower[16] - open.upper[16];
        assert!((0.55..0.75).contains(&gap), "{gap}");
        assert!(
            (0.1..0.4).contains(&open.teeth_fraction),
            "{}",
            open.teeth_fraction
        );
        let model = character.build_with_guides(&guides).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 21);
        let surprised = expressions.get(Group::Expression, "surprised").unwrap();
        let opens = |s: &catchlight_extension_expressions::Setting| matches!(&s.target, Target::Control(c) if c == "mouth_open");
        assert!(surprised.settings.iter().any(opens));
    }

    #[test]
    fn a_model_whose_mouth_shows_no_line_has_no_visemes() {
        let model = portrait().build(&ExpressionArt::default()).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 0);
        let names: Vec<String> = expressions.all(Group::Expression).map(|e| e.name).collect();
        // Without a mouth rig or brows, every emotion still sets the lids.
        assert_eq!(names, ["happy", "angry", "sad", "relaxed", "surprised"]);
    }

    #[test]
    fn a_build_marks_the_zones_without_the_long_hair_and_the_chest_above_the_waist() {
        use catchlight_extension_humanoid::{Body, Humanoid};
        let mut stack = character();
        stack.layers.retain(|layer| !layer.name.contains("hair"));
        let hair = |name: &str, place: [f64; 4]| {
            let size = (place[3] as usize, place[2] as usize);
            let image = crate::grid::Rgba8::new(size.0, size.1, [90, 60, 120, 255]);
            crate::rig::layers::Layer::new(name, place, image)
        };
        // The back hair hangs past the waist; the front hair stays on the head.
        stack
            .layers
            .insert(0, hair("back hair", [85.0, 20.0, 130.0, 310.0]));
        stack
            .layers
            .push(hair("front hair", [100.0, 30.0, 100.0, 40.0]));
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let model = Character::from_stack(stack, reference, false)
            .unwrap()
            .build(&ExpressionArt::default())
            .unwrap();

        let humanoid = model.extension::<Humanoid>().unwrap();
        let zone = |name: &str| -> Vec<String> {
            humanoid
                .zone(name)
                .unwrap()
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect()
        };
        assert!(
            zone("head")
                .iter()
                .any(|id| id.starts_with("mg-front-hair"))
        );
        assert!(!zone("head").iter().any(|id| id.starts_with("mg-back-hair")));
        assert!(zone("face").contains(&"mg-face".to_owned()));
        assert!(!zone("face").iter().any(|id| id.contains("hair")));
        assert_eq!(zone("full_body"), ["mg-body"]);
        assert!(model.extension_warnings().is_empty());

        let body = Body::at_rest(&model).unwrap();
        let (head, face, full) = (
            body.head.unwrap(),
            body.face.unwrap(),
            body.full_body.unwrap(),
        );
        let face_height = face.max.y - face.min.y;
        assert!(
            head.min.y > face.min.y - 0.6 * face_height,
            "{head:?} {face:?}"
        );
        assert!(head.max.y >= face.max.y && full.min.y < head.min.y);
        let (chest, waist) = (body.chest.unwrap(), body.waist.unwrap());
        assert!(head.min.y > chest.y && chest.y > waist.y && waist.y > full.min.y);
        assert!((chest.x - waist.x).abs() < 0.2 * face_height);
        assert!(crate::notes(&model).is_empty());
    }

    #[test]
    fn a_hand_without_its_arm_is_named_in_the_notes() {
        let mut stack = portrait().stack;
        let image = crate::grid::Rgba8::new(24, 16, [230, 190, 170, 255]);
        let hand = crate::rig::layers::Layer::new("hand-l", [214.0, 250.0, 16.0, 24.0], image);
        stack.layers.push(hand);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::reference(&expressions::tests::layers(&stack));
        let model = Character::from_stack(stack, reference, false)
            .unwrap()
            .build(&ExpressionArt::default())
            .unwrap();
        let notes = crate::notes(&model);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("`wrist_left_bend`"), "{notes:?}");
    }
}
