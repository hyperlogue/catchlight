use std::collections::BTreeSet;

use catchlight_core::Model;
use catchlight_project::{Files, ProjectModel};
use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::expressions::{self, ArtRequest, Drawing, enhance};
use crate::grid::{Rgb8, Rgba8};
use crate::layer_stack::DrawnNeck;
use crate::rig::build::{Given, Rig};
use crate::rig::expression_guides::ExpressionGuides;
use crate::rig::fields::{Override, Tuning};
use crate::rig::frame::{self, Anchors};
use crate::rig::jaw_shadow::{with_chest_cast, with_wide_cast};
use crate::rig::layers::{HairPiece, Layer, Stack, with_chest_shadow_join};
use crate::rig::neck_up::with_neck_under_face;
use crate::rig::side_face::with_side_face;
use crate::rig::{cloth, far_ear, hair_sway, whole_limb};
use crate::step::{LeftOut, Step};
use crate::{ExpressionPictures, cut, finish, images, parts, tags};

/// The sheet that an image model drew for the
/// [request](Character::request) of a character, as a PNG or JPEG file.
#[derive(Debug, Clone, Default)]
pub struct ExpressionArt {
    pub mouth_sheet: Option<Vec<u8>>,
}

/// A drawing in layers and what was measured on it: where a rig starts.
#[derive(Debug, Clone)]
pub struct Character {
    picture: Rgb8,
    pub(crate) stack: Stack,
    /// The name and the tag of each layer that was found in order.
    labels: BTreeSet<[String; 2]>,
    /// What was measured last, and the same as a caller corrected it.
    measured: Anchors,
    anchors: Anchors,
    tuning: Vec<Override>,
    hair_depth: std::collections::BTreeMap<String, crate::rig::hair_depth::Guide>,
    pub(crate) hair_sway: std::collections::BTreeMap<String, hair_sway::Map>,
    /// The map laid over the torso, where that was.
    body_parts: Option<Layer>,
    pub(crate) hair_strands: Option<Rgba8>,
    pub(crate) cloth_sway: cloth::Maps,
    pub(crate) pictures: ExpressionPictures,
    clothing: crate::Clothing,
    /// The neck as it was drawn, once its shadow has been lifted off it.
    pub(crate) drawn_neck: Option<DrawnNeck>,
    left_out: LeftOut,
}

impl Character {
    /// Start from repaired paint, before the head, chest and neck joins.
    /// The reference uses the same canvas as the stack.
    pub fn from_stack(mut stack: Stack, picture: Rgb8) -> Result<Self> {
        stack.check()?;
        crate::rig::ear_pieces::gather(&mut stack.layers);
        Self::from_whole_ears(stack, picture)
    }

    /// The same, once each ear has all of itself.
    pub(crate) fn from_whole_ears(mut stack: Stack, picture: Rgb8) -> Result<Self> {
        let (height, width) = picture.shape();
        if stack.world.x != width as f64 || stack.world.y != height as f64 {
            return Err(RigError::Source(
                "reference and stack canvases differ".into(),
            ));
        }
        refuse_garment_tags(&stack)?;
        crate::rig::hair_scraps::clear(&mut stack.layers);
        let mut stack = whole_limb::split_arms(stack);
        let mut anchors = frame::measure(&stack)?;
        if crate::rig::eye_repair::repair(&mut stack, &picture, &anchors) {
            anchors = frame::measure(&stack)?;
        }
        for side in frame::SIDES {
            crate::rig::lid_skin::even(&mut stack.layers, side);
        }
        Ok(Self {
            picture,
            labels: stack.layers.iter().map(label).collect(),
            stack,
            measured: anchors.clone(),
            anchors,
            tuning: Vec::new(),
            hair_depth: Default::default(),
            hair_sway: Default::default(),
            body_parts: None,
            hair_strands: None,
            cloth_sway: Default::default(),
            pictures: ExpressionPictures::default(),
            clothing: crate::Clothing::new(),
            drawn_neck: None,
            left_out: LeftOut::default(),
        })
    }

    /// The layers it was given, from back to front.
    #[must_use]
    pub fn layers(&self) -> &[Layer] {
        &self.stack.layers
    }

    /// Changes, adds, removes or reorders layers and measures the character
    /// again. What was corrected in its [anchors](Self::anchors_mut) stays. The
    /// names and tags of new layers are checked, and a limb added whole is cut
    /// at its joints, as if they came with the others. After an error the layers
    /// stay, for another edit to mend.
    ///
    /// A map goes by the name of its layer. Lay it after a change of that name,
    /// and a transparent one before the layer is removed.
    pub fn edit_layers(&mut self, edit: impl FnOnce(&mut Vec<Layer>)) -> Result<()> {
        self.stack.edit(edit);
        self.take_in()?;
        let measured = frame::measure(&self.stack)?;
        let given = &self.anchors;
        self.anchors = corrected(measured.clone(), &self.measured, given, given);
        self.measured = measured;
        Ok(())
    }

    /// Checks the layers after an edit, and cuts the limbs that it added.
    fn take_in(&mut self) -> Result<()> {
        self.stack.check()?;
        let layers = &self.stack.layers;
        let new = |layer: &Layer| !self.labels.contains(&label(layer));
        parts::check_new(layers, new)?;
        if layers.iter().any(|l| new(l) && whole_limb::is_whole(l)) {
            let mut layers = layers.clone();
            whole_limb::separate(&mut layers, &mut Default::default(), &Default::default())?;
            self.stack = Stack::new(self.stack.world, layers);
        }
        let none = Stack::new(self.stack.world, Vec::new());
        self.stack = whole_limb::split_arms(std::mem::replace(&mut self.stack, none));
        self.labels = self.stack.layers.iter().map(label).collect();
        Ok(())
    }

    /// Where the figure's features lie in the drawing.
    #[must_use]
    pub const fn anchors(&self) -> &Anchors {
        &self.anchors
    }

    /// The same, to correct what was measured. The rig keeps every field that
    /// is changed here. Only the box of an ear that it paints itself is measured
    /// from that ear.
    pub const fn anchors_mut(&mut self) -> &mut Anchors {
        &mut self.anchors
    }

    /// One line for each thing the given parts keep the rig from doing.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        parts::notes(&self.stack.layers)
    }

    /// Original and cleaned textures keyed by the receiving layer's name.
    #[must_use]
    pub fn with_clothing(mut self, clothing: crate::Clothing) -> Self {
        self.clothing = clothing;
        self
    }

    /// Values that replace the rig's own tuning.
    #[must_use]
    pub fn with_tuning(mut self, tuning: Vec<Override>) -> Self {
        self.tuning = tuning;
        self
    }

    /// Leave out one step of the build.
    #[must_use]
    pub fn without(mut self, step: Step) -> Self {
        self.left_out.add(step);
        if step == Step::NeckShadow
            && let Some(neck) = self.drawn_neck.take()
        {
            neck.put_back(&mut self.stack, &mut self.clothing);
        }
        self
    }

    /// Place a depth PNG of any resolution over an individual hair or
    /// headwear layer.
    /// Black is behind the skull, mid-grey is at its centre, white is in
    /// front. The alpha channel is confidence in this override.
    pub fn with_hair_depth(mut self, name: &str, png: &[u8]) -> Result<Self> {
        let hair = |layer: &Layer| HairPiece::of(layer).is_some() || layer.tag == "headwear";
        let (layer, map) = self.grey_map(name, png, "hair depth", hair)?;
        let key = layer.name.clone();
        match map.map(|map| crate::rig::hair_depth::Guide::new(layer, &map, self.anchors.rx)) {
            Some(guide) => self.hair_depth.insert(key, guide),
            None => self.hair_depth.remove(&key),
        };
        Ok(self)
    }

    /// Place a hair sway PNG of any resolution over an individual hair
    /// layer. Black is held still on the head, white is the free tip of its
    /// lock, and the greys between say how far along it the hair is. The alpha
    /// channel is confidence in this override.
    pub fn with_hair_sway(mut self, name: &str, png: &[u8]) -> Result<Self> {
        let hair = |layer: &Layer| HairPiece::of(layer).is_some() && layer.tag != "headwear";
        let (layer, map) = self.grey_map(name, png, "hair sway", hair)?;
        let key = layer.name.clone();
        match map.map(|map| hair_sway::Map::new(layer, &map, self.anchors.rx)) {
            Some(map) => self.hair_sway.insert(key, map),
            None => self.hair_sway.remove(&key),
        };
        Ok(self)
    }

    /// Place a PNG of any resolution over the `torso` layer that says in flat
    /// colours what each part of it is, so that the arms drawn on it bend at
    /// their joints and its hands stay where they rest. The arm on the
    /// picture's left is red down to the elbow, orange down to the wrist and
    /// yellow at the hand, the other one dark green, bright green and cyan.
    /// The torso is blue, the hips and legs mid-grey, what the hands hold
    /// black, a cape brown, the neck and head white. A thin line where an arm
    /// meets the body is black if the arm lies in front there, white if the
    /// body does. Any other colour takes on what is nearest to it.
    pub fn with_body_parts(mut self, png: &[u8]) -> Result<Self> {
        let torso = |layer: &Layer| layer.name == "torso";
        let (layer, map) = self.map_over("torso", png, "body parts", torso)?;
        if let Some(map) = &map {
            crate::rig::posture::check(layer, map)?;
        }
        self.body_parts = map.map(|map| Layer::new("body parts", layer.place, map));
        Ok(self)
    }

    /// Place a PNG of any resolution over the whole drawing that gives each
    /// lock of hair a flat colour of its own, all the way from its root to its
    /// tip, so that none of them is cut apart in its middle. White, black, grey
    /// and what is transparent tell nothing.
    pub fn with_hair_strands(mut self, png: &[u8]) -> Result<Self> {
        self.hair_strands = map_of(self.stack.world, "the drawing", png, "hair strands")?;
        Ok(self)
    }

    /// Place a PNG of any resolution over a garment that says in greys what
    /// hangs loose on it, so that this swings. Black, or transparent, goes
    /// along with the body. A ribbon's tail, an open jacket's front, a hem or
    /// a cape grows evenly brighter from where it is held to white at its free
    /// end.
    pub fn with_cloth_sway(mut self, name: &str, png: &[u8]) -> Result<Self> {
        let garment = |layer: &Layer| cloth::swings(layer);
        let (layer, map) = self.grey_map(name, png, "cloth sway", garment)?;
        let key = layer.name.clone();
        match map.map(|map| cloth::Map::new(layer, &map)) {
            Some(map) => self.cloth_sway.insert(key, map),
            None => self.cloth_sway.remove(&key),
        };
        Ok(self)
    }

    /// Refuses a map whose layer is gone.
    fn check_maps(&self) -> Result<()> {
        let depth = self.hair_depth.keys().map(|name| ("hair depth", &**name));
        let sway = self.hair_sway.keys().map(|name| ("hair sway", &**name));
        let cloth = self.cloth_sway.keys().map(|name| ("cloth sway", &**name));
        let body = self.body_parts.iter().map(|_| ("body parts", "torso"));
        for (map, name) in depth.chain(sway).chain(cloth).chain(body) {
            if self.stack.piece(name).is_none() {
                let why = format!("no layer named {name:?} is left for its {map} map");
                return Err(RigError::Source(why));
            }
        }
        Ok(())
    }

    /// The layer called `name` and its grey map.
    fn grey_map(
        &self,
        name: &str,
        png: &[u8],
        what: &str,
        fits: impl Fn(&Layer) -> bool,
    ) -> Result<(&Layer, Option<Rgba8>)> {
        let fits = |l: &Layer| fits(l) && l.tag != "hair-shadow" && tags::means(name, &l.name);
        let (layer, map) = self.map_over(name, png, what, fits)?;
        let pixels = map.iter().flat_map(Rgba8::data);
        if pixels
            .into_iter()
            .any(|&[r, g, b, a]| a != 0 && (r != g || g != b))
        {
            return Err(RigError::Source(format!(
                "expected grayscale {what} for {name}"
            )));
        }
        Ok((layer, map))
    }

    /// The layer a map is for and the map, or `None` for one that is
    /// transparent throughout.
    fn map_over(
        &self,
        name: &str,
        png: &[u8],
        what: &str,
        wanted: impl Fn(&Layer) -> bool,
    ) -> Result<(&Layer, Option<Rgba8>)> {
        let mut layers = self.stack.layers.iter();
        let layer = layers
            .find(|layer| wanted(layer))
            .ok_or_else(|| RigError::Source(format!("no layer named {name:?} for {what}")))?;
        let [_, _, width, height] = layer.place;
        Ok((layer, map_of(dvec2(width, height), name, png, what)?))
    }

    /// What to ask an image model for, unless the character has that drawing or
    /// no use for it.
    pub fn request(&self, drawing: Drawing) -> Result<Option<ArtRequest>> {
        if self.has_picture(drawing) {
            return Ok(None);
        }
        expressions::request(drawing, &self.picture, &self.anchors)
    }

    /// Whether the character came with that drawing.
    #[must_use]
    pub fn has_picture(&self, drawing: Drawing) -> bool {
        match drawing {
            Drawing::MouthSheet => !self.pictures.mouths.is_empty(),
        }
    }

    /// The model with every step taken that was not left out.
    pub fn build(self, art: &ExpressionArt) -> Result<Model> {
        let guides = self.guides(art)?;
        self.build_with_guides(&guides)
    }

    /// Read the expression art once for a family of tuning variants.
    pub fn guides(&self, art: &ExpressionArt) -> Result<ExpressionGuides> {
        self.guides_with_pictures(art, &ExpressionPictures::default())
    }

    /// Read separate mouth images. Supply either those or a mouth sheet.
    pub fn guides_with_pictures(
        &self,
        art: &ExpressionArt,
        pictures: &ExpressionPictures,
    ) -> Result<ExpressionGuides> {
        let mut timing = crate::Timings::start();
        let mut guides = enhance(&self.anchors, art.mouth_sheet.as_deref())?;
        let mut merged = self.pictures.clone();
        merged.mouths.extend(pictures.mouths.clone());
        merged.apply(&self.stack, &mut guides)?;
        if guides.mouth.is_none() {
            guides.mouth = crate::pictures::drawn_mouth(&self.stack, &self.anchors);
        }
        timing.stage("expression guides");
        Ok(guides)
    }

    /// Reuse guides measured against this character's original stack.
    pub fn build_with_guides(self, guides: &ExpressionGuides) -> Result<Model> {
        Ok(self.finished(guides)?.1)
    }

    /// [`build`](Self::build) as a Project, with what a person can choose in it.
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
        self,
        name: impl Into<String>,
        guides: &ExpressionGuides,
    ) -> Result<ProjectModel> {
        let left_out = self.left_out;
        let (rig, model) = self.finished(guides)?;
        let mut held = ProjectModel {
            name: name.into(),
            model,
            files: Files::default(),
        };
        if !left_out.has(Step::Tuning) {
            let mut timing = crate::Timings::start();
            finish::tuning(&mut held, rig.clothing())?;
            timing.stage("project tuning");
        }
        Ok(held)
    }

    fn finished(self, guides: &ExpressionGuides) -> Result<(Rig, Model)> {
        let left_out = self.left_out;
        let rig = self.rig(guides)?;
        let mut model = rig.model()?;
        let mut timing = crate::Timings::start();
        if !left_out.has(Step::Visemes) {
            finish::visemes(&mut model, &rig)?;
        }
        timing.stage("speech");
        finish::controls(&mut model, &rig)?;
        if !left_out.has(Step::Emotions) {
            finish::emotions(&mut model)?;
        }
        timing.stage("controls");
        if !left_out.has(Step::Thinning) {
            finish::thin(&mut model)?;
        }
        timing.stage("mesh thinning");
        Ok((rig, model))
    }

    /// Cuts the character into the pieces the model draws and finds what moves
    /// them: [`uncut`](Self::uncut) and then each step in [`cut`] that was not
    /// left out, in order. The build methods go on from here with
    /// [`Rig::model`] and the steps in [`finish`].
    pub fn rig(self, guides: &ExpressionGuides) -> Result<Rig> {
        let left_out = self.left_out;
        let mut rig = self.uncut(guides)?;
        let mut timing = crate::Timings::start();
        cut::all(&mut rig, left_out);
        timing.stage("cuts");
        Ok(rig)
    }

    /// The character measured and painted whole, with nothing cut yet. Go on
    /// with the steps in [`cut`]. `guides` are measured against this
    /// character.
    pub fn uncut(mut self, guides: &ExpressionGuides) -> Result<Rig> {
        let mut timing = crate::Timings::start();
        self.check_maps()?;
        let before = self.anchors.clone();
        if !self.left_out.has(Step::FarEar) {
            far_ear::paint(&mut self.stack, &mut self.anchors, &self.picture);
        }
        let given = Given {
            picture: Some(&self.picture),
            guides: Some(guides),
            tuning: &self.tuning,
            body_parts: self.body_parts.as_ref(),
            left_out: self.left_out,
        };
        let backed = !self.left_out.has(Step::BackHair);
        let stack = with_side_face(self.stack, &self.anchors, backed);
        let stack = with_chest_shadow_join(with_wide_cast(stack));
        let stack = with_chest_cast(with_neck_under_face(stack, &self.anchors));
        // The painted skull says nothing of how the face was drawn.
        let anchors = frame::measure(&stack)?.facing_as(&self.anchors);
        let anchors = corrected(anchors, &self.measured, &before, &self.anchors);
        let mut rig = Rig::uncut(&stack, anchors, Tuning::default(), &given)?;
        rig.hair_depth = self.hair_depth;
        rig.hair_sway = self.hair_sway;
        rig.hair_strands = self.hair_strands;
        rig.cloth_sway = self.cloth_sway;
        rig.clothing = self.clothing;
        timing.stage("preparation");
        Ok(rig)
    }
}

fn label(layer: &Layer) -> [String; 2] {
    [layer.name.clone(), layer.tag.clone()]
}

fn refuse_garment_tags(stack: &Stack) -> Result<()> {
    let garment = stack.layers.iter().find(|l| {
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
    });
    garment.map_or(Ok(()), |layer| {
        Err(RigError::Source(format!(
            "{} is a garment tag, supply named torso, pelvis and limb pieces",
            layer.name
        )))
    })
}

/// `fresh`, but as it is `now` in each field that a caller corrected: where
/// `given` differs from what had been `measured`.
fn corrected(fresh: Anchors, measured: &Anchors, given: &Anchors, now: &Anchors) -> Anchors {
    // The pattern names every field, so that none is forgotten.
    macro_rules! keep {
        ($($field:ident),+ $(,)?) => {{
            let Anchors { $($field),+ } = fresh;
            Anchors {
                $($field: if given.$field == measured.$field {
                    $field
                } else {
                    now.$field.clone()
                }),+
            }
        }};
    }
    keep!(
        roll,
        face,
        cx,
        axis,
        facing,
        unit,
        rx,
        ry,
        eye_y,
        mouth_y,
        chin_y,
        crown_y,
        head_outline,
        eyes,
        brows,
        ears,
        hidden_ear,
        nose,
        nose_middle,
        mouth,
        torso,
        shoulder_y,
        waist_y,
    )
}

/// The map in `png` over something of the given `size` that is called `of`, or
/// `None` for one that is transparent throughout.
fn map_of(size: DVec2, of: &str, png: &[u8], what: &str) -> Result<Option<Rgba8>> {
    let map = images::read(png, what)?;
    let (rows, cols) = map.shape();
    // A map made in another frame would stretch.
    if (rows as f64 * size.x - cols as f64 * size.y).abs() > size.max_element() {
        return Err(RigError::Source(format!(
            "{what} must have the proportions of {of}"
        )));
    }
    let painted = map.data().iter().any(|p| p[3] != 0);
    Ok(painted.then_some(map))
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
        stack.layers.push(Layer::new(
            "blush-l",
            [166., 103., 26., 9.],
            Rgba8::new(9, 26, [215, 125, 105, 110]),
        ));
        let reference = expressions::tests::layers(&stack).drawing();
        Character::from_stack(stack, reference).unwrap()
    }

    #[test]
    fn registered_hair_depth_separates_a_tie_and_tail_from_the_fringe() {
        use crate::grid::Rgba8;
        use crate::rig::fixture::Points;
        use crate::rigmeasure::{geometry, mesh};
        use glam::{DVec2, dvec2};

        let mut stack = character();
        let index = stack.position("front hair").unwrap();
        stack.layers[index] = Layer::new(
            "front hair",
            [90., 20., 120., 100.],
            Rgba8::new(50, 60, [55, 70, 80, 255]),
        );
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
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
        let parts = ["front-hair", "back-hair"];
        let points = [dvec2(-8., 170.), dvec2(8., 170.), dvec2(0., 100.)];
        let [front, back] = parts.map(|part| Points::on(&model, part, &points).unwrap());
        let [yaw, pitch] = ["head_yaw", "head_pitch"].map(|s| ParamId::new(s).unwrap());
        let mut parts = model.nodes_in_order();
        parts.retain(|id| {
            ["front-hair", "back-hair"]
                .iter()
                .any(|s| id.as_str().starts_with(s))
        });
        let rest = geometry(&model, &[], &parts).unwrap();
        for sign in [-1., 1.] {
            let pose = [(&yaw, sign * 30.)];
            let without = geometry(&initial, &pose, &parts).unwrap();
            assert_eq!(geometry(&ignored, &pose, &parts).unwrap(), without);
            let front = front.posed(&model, &pose).unwrap();
            let back = back.posed(&model, &pose).unwrap();
            for i in 0..2 {
                assert!(front[i].distance(points[i]) < 1.5, "{front:?}");
                assert!(sign * (back[i].x - points[i].x) < -10., "{back:?}");
            }
            assert!(sign * front[2].x > 10., "{front:?}");
            for nod in [-30., 30.] {
                let moved = geometry(&model, &[(&yaw, sign * 30.), (&pitch, nod)], &parts).unwrap();
                for id in &parts {
                    for [i, j, k] in mesh(&model, id).unwrap().tris {
                        let area = |p: &[DVec2]| (p[j] - p[i]).perp_dot(p[k] - p[i]);
                        let share = area(&moved[id]) / area(&rest[id]);
                        assert!(share > -0.1, "{id} {sign} {nod} {share}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_hair_sway_map_reaches_the_part_the_hair_fit_moves() {
        use crate::grid::Rgba8;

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
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        let map = |h, w, colour| pil::encode_png(&Rgba8::new(h, w, colour)).unwrap();
        let grey = map(50, 60, [90, 90, 90, 255]);
        let refused = |layer: &str, png: &[u8]| {
            let error = base.clone().with_hair_sway(layer, png).unwrap_err();
            error.to_string()
        };
        assert!(refused("face", &grey).contains("no layer named \"face\""));
        assert!(refused("hair-shadow", &map(20, 50, [90, 90, 90, 255])).contains("no layer named"));
        let coloured = refused("front-hair", &map(50, 60, [1, 50, 70, 255]));
        assert!(coloured.contains("grayscale hair sway"), "{coloured}");
        let stretched = refused("front-hair", &map(60, 60, [90, 90, 90, 255]));
        assert!(
            stretched.contains("hair sway must have the proportions"),
            "{stretched}"
        );
        let mapped = base.clone().with_hair_sway("front-hair", &grey).unwrap();
        assert!(mapped.hair_sway.contains_key("front hair"));
        let cleared = mapped.with_hair_sway("front hair", &map(50, 60, [0; 4]));
        assert!(cleared.unwrap().hair_sway.is_empty());
    }

    #[test]
    fn a_picture_of_the_strands_covers_the_whole_drawing() {
        let map = |h, w, colour| pil::encode_png(&Rgba8::new(h, w, colour)).unwrap();
        let base = portrait();
        let [w, h] = base.stack.world.to_array().map(|v| v as usize / 2);
        let red = map(h, w, [255, 0, 0, 255]);
        let mapped = base.clone().with_hair_strands(&red).unwrap();
        assert!(mapped.hair_strands.is_some());
        let cleared = mapped.with_hair_strands(&map(h, w, [0; 4])).unwrap();
        assert!(cleared.hair_strands.is_none());
        let stretched = base.clone().with_hair_strands(&map(h, h, [255, 0, 0, 255]));
        let stretched = stretched.unwrap_err().to_string();
        assert!(
            stretched.contains("hair strands must have the proportions of the drawing"),
            "{stretched}"
        );
        assert!(base.with_hair_strands(b"no picture").is_err());
    }

    #[test]
    fn one_painted_lock_follows_its_grey_ramp_through_a_turn() {
        use crate::grid::Rgba8;
        use crate::rig::fixture::Points;
        use glam::dvec2;

        let stack = character();
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        // One continuous ridge down the middle. The lower half repeats the
        // same profile with a pixel-scale checkerboard that should not move
        // the mesh.
        let ramp = Rgba8::from_fn(160, 130, |y, x| {
            let offset = x as f64 + 0.5 - 65.;
            let grey = (192. + 32. * (std::f64::consts::TAU * offset / 130.).cos()).round() as u8;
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
        let yaw = ParamId::new("head_yaw").unwrap();
        let points: Vec<_> = [145., 75.]
            .into_iter()
            .flat_map(|y| [-50., -25., 0., 25., 50.].map(move |x| dvec2(x, y)))
            .collect();
        let hair = Points::on(&model, "back-hair", &points).unwrap();
        for sign in [-1., 1.] {
            let moved = hair.posed(&model, &[(&yaw, sign * 30.)]).unwrap();
            let moved = moved.iter().zip(&points);
            let travel: Vec<_> = moved.map(|(p, q)| sign * (p.x - q.x)).collect();
            for row in travel.as_chunks::<5>().0 {
                for (low, mid) in [(0, 1), (4, 3)] {
                    assert!(row[mid] > row[low] + 1.5, "{travel:?}");
                    assert!(row[2] > row[mid] + 1.5, "{travel:?}");
                }
            }
            for i in 0..5 {
                assert!((travel[i] - travel[i + 5]).abs() < 1.5, "{travel:?}");
            }
        }
    }

    #[test]
    fn a_body_parts_map_bends_the_arms_and_leaves_the_hands_in_the_lap() {
        use crate::rig::fixture::Points;
        use crate::rig::posture::tests as posture;

        let mut shapes = vec![posture::trunk(300.0), posture::lap()];
        shapes.extend(posture::arms(posture::ARM));
        let (torso, map) = posture::draw(&shapes);
        let stack = posture::figure(&torso);
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        let plum = map.map(|_| [90, 40, 90, 255]);
        let narrow = Rgba8::from_fn(map.h(), map.w() / 2, |y, x| map[(y, x)]);
        for wrong in [plum, narrow] {
            let png = pil::encode_png(&wrong).unwrap();
            assert!(base.clone().with_body_parts(&png).is_err());
        }

        let png = pil::encode_png(&map).unwrap();
        let mapped = base.with_body_parts(&png).unwrap();
        let art = ExpressionArt::default();
        let model = mapped.clone().build(&art).unwrap();
        let roll = ParamId::new("body_roll").unwrap();
        let [shoulder, elbow, wrist, tip] = posture::ARM;
        let hand = wrist.midpoint(tip);
        let world = |p: DVec2| dvec2(p.x - 150.0, 200.0 - p.y);
        let points = [shoulder, elbow, hand].map(world);
        let arm = Points::on(&model, "arm-l", &points).unwrap();
        for lean in [-10.0, 10.0] {
            let moved = arm.posed(&model, &[(&roll, lean)]).unwrap();
            let travel = [0, 1, 2].map(|i| moved[i].distance(points[i]));
            assert!(
                travel[0] > travel[1] && travel[1] > travel[2] + 1.0,
                "{travel:?}"
            );
            assert!(travel[2] < 0.8, "{travel:?}");
        }

        let blank = pil::encode_png(&map.map(|_| [0; 4])).unwrap();
        let cleared = mapped.with_body_parts(&blank).unwrap();
        let whole = cleared.build(&art).unwrap();
        assert!(Points::on(&whole, "arm-l", &points).is_err());
    }

    #[test]
    fn a_body_parts_map_stays_in_its_place_as_the_torso_is_cropped() {
        use crate::rig::posture::tests as posture;

        let mut shapes = vec![posture::trunk(300.0), posture::lap()];
        shapes.extend(posture::arms(posture::ARM));
        let (torso, map) = posture::draw(&shapes);
        let stack = posture::figure(&torso);
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        // Less below, and more room beside it.
        let cropped = |image: &Rgba8| {
            Rgba8::from_fn(image.h() - 60, image.w() + 20, |y, x| {
                x.checked_sub(20).map_or([0; 4], |x| image[(y, x)])
            })
        };
        let crop = |layers: &mut Vec<Layer>| {
            let torso = layers.iter_mut().find(|layer| layer.name == "torso");
            let torso = torso.unwrap();
            let [x, y, w, h] = torso.place;
            torso.place = [x - 10.0, y, w + 10.0, h - 30.0];
            torso.repaint(cropped(&torso.image));
        };
        let laid = |character: Character, map: &Rgba8| {
            let png = pil::encode_png(map).unwrap();
            character.with_body_parts(&png).unwrap()
        };
        let pieces = |character: Character| {
            let guides = character.guides(&ExpressionArt::default()).unwrap();
            character.rig(&guides).unwrap().pieces().to_vec()
        };
        let mut before = base.clone();
        before.edit_layers(crop).unwrap();
        let mut after = laid(base, &map);
        after.edit_layers(crop).unwrap();
        let before = pieces(laid(before, &cropped(&map)));
        assert!(before.iter().any(|piece| piece.name == "arm-l"));
        assert!(pieces(after) == before);
    }

    #[test]
    fn a_map_whose_layer_is_gone_is_refused_by_name() {
        const GREY: [u8; 4] = [90, 90, 90, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let stack = character();
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        let guides = base.guides(&ExpressionArt::default()).unwrap();
        let [back, front, torso] = ["back hair", "front hair", "torso"];
        let map = |name: &str, colour| {
            let (h, w) = base.stack.piece(name).unwrap().image.shape();
            pil::encode_png(&Rgba8::new(h, w, colour)).unwrap()
        };
        let base = || base.clone();
        let depth = base().with_hair_depth(back, &map(back, GREY));
        let sway = base().with_hair_sway(front, &map(front, GREY));
        let cloth = base().with_cloth_sway(torso, &map(torso, GREY));
        let body = base().with_body_parts(&map(torso, BLUE));
        for (map, name, mapped) in [
            ("hair depth", back, depth),
            ("hair sway", front, sway),
            ("cloth sway", torso, cloth),
            ("body parts", torso, body),
        ] {
            let mut mapped = mapped.unwrap();
            assert!(mapped.clone().uncut(&guides).is_ok(), "{map}");
            let rename = |layers: &mut Vec<Layer>| {
                let layer = layers.iter_mut().find(|layer| layer.name == name);
                layer.unwrap().name = "another".to_owned();
            };
            mapped.edit_layers(rename).unwrap();
            let error = mapped.uncut(&guides).unwrap_err().to_string();
            assert!(error.contains(map) && error.contains(name), "{error}");
        }
    }

    #[test]
    fn a_cloth_sway_map_swings_the_tails_of_a_ribbon_and_nothing_else() {
        use crate::rig::cloth::tests::{TAILS, TORSO, garment, map};
        use crate::rig::fixture::Points;

        let mut stack = character();
        let index = stack.position("topwear").unwrap();
        stack.layers[index] = garment("torso", TORSO);
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack, reference).unwrap();
        let png = |map: &Rgba8| pil::encode_png(map).unwrap();
        let sway = map(TORSO);
        let coloured = sway.map(|&[grey, ..]| [grey, 10, 60, 255]);
        assert!(
            base.clone()
                .with_cloth_sway("torso", &png(&coloured))
                .is_err()
        );
        assert!(base.clone().with_cloth_sway("face", &png(&sway)).is_err());

        let mapped = base.with_cloth_sway("torso", &png(&sway)).unwrap();
        let art = ExpressionArt::default();
        let model = mapped.clone().build(&art).unwrap();
        let [knot, tip] = TAILS[0];
        let world = |p: DVec2| dvec2(p.x - 150.0, 200.0 - p.y);
        let points = [0.2, 0.95].map(|at| world(knot.lerp(tip, at)));
        let tail = Points::on(&model, "torso-loose", &points).unwrap();
        let torso = Points::on(&model, "torso", &[world(dvec2(150.0, 260.0))]).unwrap();
        let bends = model.param_ids().iter().filter(|id| {
            let id = id.as_str();
            id.starts_with("cloth_") && id.ends_with("bend_1")
        });
        let bends: Vec<_> = bends.cloned().collect();
        assert_eq!(bends.len(), 2);
        let springs = model.node_ids().filter(|id| cloth::is_spring(id));
        assert!(springs.count() >= 2 * bends.len());
        let swung = |points: &Points, bend: &ParamId| {
            let limit = model.param(bend).unwrap().max;
            points.posed(&model, &[(bend, f64::from(limit))]).unwrap()
        };
        let travel = bends
            .iter()
            .map(|bend| swung(&tail, bend)[1].distance(points[1]));
        assert!(travel.fold(0.0, f64::max) > 5.0);
        for bend in &bends {
            assert!(swung(&tail, bend)[0].distance(points[0]) < 1.0);
            let still = swung(&torso, bend)[0];
            assert!(still.distance(world(dvec2(150.0, 260.0))) < 1e-3);
        }

        let blank = sway.map(|_| [0; 4]);
        let skipped = mapped.clone().without(Step::Cloth);
        let cleared = mapped.with_cloth_sway("torso", &png(&blank)).unwrap();
        for character in [skipped, cleared] {
            let whole = character.build(&art).unwrap();
            assert!(Points::on(&whole, "torso-loose", &points).is_err());
        }
    }

    #[test]
    fn a_mouth_sheet_gives_the_model_visemes() {
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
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
        use catchlight_extension_humanoid::{HeadGaze, Humanoid};
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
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
            "eye_left_smile",
            "eye_left_squint",
            "eye_right_gaze_x",
            "eye_right_gaze_y",
            "eye_right_open",
            "eye_right_smile",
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
            "shoulder_left_lift",
            "shoulder_right_lift",
            "teeth_upper_raise",
            "tongue_out",
        ];
        assert_eq!(mapped, wanted);
        let head = humanoid.head_gaze().unwrap();
        for ([low, high], degrees) in [(head.yaw, 22.0), (head.pitch, 12.0)] {
            let turned = high * HeadGaze::FULL;
            assert!((turned - degrees).abs() < 0.1 && (low + high).abs() < 0.01);
        }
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

    #[test]
    fn the_controls_take_the_body_the_way_the_standard_says() {
        use crate::rig::fixture::Points;
        use catchlight_extension_humanoid::Humanoid;
        use glam::DVec2;

        let model = portrait().build(&ExpressionArt::default()).unwrap();
        let humanoid = model.extension::<Humanoid>().unwrap();
        let posed = |points: &Points, control: &str, value: f32| {
            let mapping = humanoid.mapping(control).unwrap();
            let pose = [(&mapping.param, mapping.value_at(value).into())];
            points.posed(&model, &pose).unwrap()
        };

        let brow = DVec2::new(0.0, 115.0);
        let face = Points::on(&model, "face", &[brow]).unwrap();
        for (control, way) in [
            ("head_yaw", DVec2::X),
            ("head_pitch", DVec2::Y),
            ("head_roll", DVec2::X),
            ("body_yaw", DVec2::X),
            ("body_roll", DVec2::X),
            ("body_move_x", DVec2::X),
        ] {
            for value in [-1.0, 1.0] {
                let travel = posed(&face, control, value)[0] - brow;
                assert!(
                    travel.dot(way) * f64::from(value) > 0.5,
                    "{control} at {value}: {travel}"
                );
            }
        }

        // Each mapping says how far it goes, in degrees or in heights of the face.
        let face_height = 1.0 / f64::from(humanoid.travel_at("body_move_x", 1.0).unwrap())
            * (posed(&face, "body_move_x", 1.0)[0].x - brow.x);
        let measured = portrait().anchors().face.h();
        assert!((face_height / measured - 1.0).abs() < 0.02, "{face_height}");
        let line = Points::on(&model, "face", &[brow, brow + DVec2::X * 20.0]).unwrap();
        for value in [-1.0, 1.0] {
            let at = posed(&line, "head_roll", value);
            let tilt = (at[1] - at[0]).to_angle().to_degrees();
            let said = f64::from(humanoid.travel_at("head_roll", value).unwrap());
            assert!((tilt.abs() - said.abs()).abs() < 0.5, "{tilt} and {said}");
        }

        // A chest that leans in looks larger.
        let chest = [-40.0, 40.0].map(|x| DVec2::new(x, -10.0));
        let torso = Points::on(&model, "torso", &chest).unwrap();
        let [back, forward] = [1.0, -1.0].map(|value| {
            let at = posed(&torso, "body_pitch", value);
            at[1].x - at[0].x
        });
        assert!(forward > back + 5.0, "{forward} and {back}");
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
        };
        let character = portrait();
        let guides = character.guides(&art).unwrap();
        let rig = character.rig(&guides).unwrap();
        let mut before = rig.model().unwrap();
        finish::visemes(&mut before, &rig).unwrap();
        crate::standard::map_controls(&mut before, &rig).unwrap();
        finish::emotions(&mut before).unwrap();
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
    fn a_sound_made_with_the_tip_of_the_tongue_shows_it_whole_and_no_other_does() {
        use catchlight_core::geometry::EvaluatedGeometry;
        use catchlight_core::{NodeId, Puppet};
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
        };
        let model = portrait().build(&art).unwrap();
        let front = NodeId::new("mouth-tongue-front").unwrap();
        let sounds = model.extension::<Expressions>().unwrap();
        for sound in sounds.names(Group::Viseme) {
            let mut puppet = Puppet::new(&model);
            for (param, value) in evaluate(&model, &[], &[(sound, 1.0)]) {
                puppet.set_param_value(&param, value);
            }
            puppet.tick(&model, 0.0);
            let geometry = EvaluatedGeometry::new(&model, &puppet).unwrap();
            let shown = f32::from(["dd", "ll", "th"].contains(&sound));
            assert_eq!(geometry.opacity(&front), Some(shown), "{sound}");
        }
    }

    #[test]
    fn a_finishing_step_left_out_adds_nothing() {
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
        };
        let base = portrait();
        let guides = base.guides(&art).unwrap();
        // The visemes, the emotions, whether there is tuning and the vertices.
        let built = |left_out: &[Step]| {
            let character = left_out
                .iter()
                .fold(base.clone(), |c, &step| c.without(step));
            let held = character.build_project_with_guides("test", &guides);
            let held = held.unwrap();
            let expressions = held.model.extension::<Expressions>().ok();
            let [visemes, emotions] = [Group::Viseme, Group::Expression]
                .map(|group| expressions.map_or(0, |found| found.count(group)));
            let store = catchlight_project::MemoryStore::new();
            let tuned = catchlight_project::tuning::read(&held, &store).unwrap();
            let nodes = held.model.nodes_in_order().into_iter();
            let vertices = nodes.map(|id| {
                let mesh = held.model.node(&id).unwrap().mesh();
                mesh.map_or(0, |mesh| mesh.verts.len())
            });
            (visemes, emotions, tuned.is_some(), vertices.sum::<usize>())
        };
        let all = built(&[]);
        assert_eq!((all.0, all.1, all.2), (21, 5, true));
        let some = built(&[Step::Visemes, Step::Tuning]);
        assert_eq!(some, (0, 5, false, all.3));
        let some = built(&[Step::Emotions, Step::Thinning]);
        assert!(some.0 == 21 && some.1 == 0 && some.2 && some.3 > all.3);
    }

    #[test]
    fn the_artwork_stays_as_a_step_left_out_would_have_found_it() {
        let mut stack = character();
        let sleeve = Rgba8::new(60, 20, [120, 80, 90, 255]);
        let arm = Layer::new("upper-arm-l", [195.0, 185.0, 20.0, 60.0], sleeve);
        stack.layers.insert(0, arm);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::tests::layers(&stack).drawing();
        let base = Character::from_stack(stack.clone(), reference).unwrap();
        let guides = base.guides(&ExpressionArt::default()).unwrap();
        let rig = |character: Character| character.rig(&guides).unwrap();
        let has = |rig: &Rig, name: &str| rig.pieces().iter().any(|piece| piece.name == name);

        let whole = rig(base.clone());
        let front = crate::rig::arm_front::copies("upper-arm-l")[0].clone();
        assert!(!whole.strands().is_empty() && has(&whole, &front));
        assert!(whole.strands().iter().all(|s| has(&whole, &s.parts()[0])));
        assert!(!has(&rig(base.clone().without(Step::ArmOrder)), &front));

        // The fixture has the ear on its left alone.
        let mut turned = base.clone();
        turned.anchors.facing = -0.4;
        assert!(has(&rig(turned.clone()), "ears-r"));
        assert!(!has(&rig(turned.without(Step::FarEar)), "ears-r"));

        let plain = [Step::HairStrands, Step::BackHair].into_iter();
        let plain = rig(plain.fold(base, Character::without));
        assert!(plain.strands().is_empty());
        let back = plain.pieces().iter().find(|p| p.name == "back hair");
        assert_eq!(back.unwrap().image, stack.get("back hair").unwrap().image);
    }

    #[test]
    fn a_drawn_mouth_line_speaks_without_mouth_art() {
        let mut stack = character();
        let at = stack.position("mouth").unwrap();
        let line = Rgba8::from_fn(9, 101, |y, x| {
            let u = (x as f64 - 50.0) / 48.0;
            let on = u.abs() <= 1.0 && (y as f64 - 4.0 + u * u).abs() < 1.5;
            [70, 30, 30, if on { 255 } else { 0 }]
        });
        stack.layers[at] = Layer::new("mouth", [140.0, 129.0, 20.0, 1.8], line);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::tests::layers(&stack).drawing();
        let character = Character::from_stack(stack, reference).unwrap();
        let guides = character.guides(&ExpressionArt::default()).unwrap();
        let mouth = guides.mouth.as_ref().unwrap();
        assert!(
            mouth[crate::MouthName::Round].width < 0.8
                && mouth[crate::MouthName::Open].width > 0.95
        );
        let open = &mouth[crate::MouthName::Open];
        let gap = open.lower[16] - open.upper[16];
        assert!((0.55..0.75).contains(&gap), "{gap}");
        assert!((0.1..0.4).contains(&open.teeth[0]), "{}", open.teeth[0]);
        let model = character.build_with_guides(&guides).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 21);
        let surprised = expressions.get(Group::Expression, "surprised").unwrap();
        let opens = |s: &catchlight_extension_expressions::Setting| matches!(&s.target, Target::Control(c) if c == "mouth_open");
        assert!(surprised.settings.iter().any(opens));
    }

    #[test]
    fn a_sheet_leaves_the_closed_mouth_as_it_is_drawn() {
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
        };
        let lips = |strength: f64| {
            let tuning = vec![Override::of("mouth_picture", strength).unwrap()];
            let character = portrait().with_tuning(tuning);
            let guides = character.guides(&art).unwrap();
            let rig = character.uncut(&guides).unwrap();
            let lips = rig
                .pieces()
                .iter()
                .filter(|piece| piece.tag == "mouth-lower");
            lips.map(|lip| lip.image.clone()).collect::<Vec<_>>()
        };
        let [drawn, sheet] = [0.0, 1.0].map(lips);
        assert!(!drawn.is_empty() && drawn == sheet);
    }

    #[test]
    fn a_drawn_grin_rests_as_it_is_where_no_picture_shows_it_closed() {
        let mut stack = character();
        let at = stack.position("mouth").unwrap();
        let grin = |line: [u8; 4], inside: [u8; 4]| {
            let image = Rgba8::from_fn(41, 121, |y, x| {
                let u = (x as f64 - 60.0) / 56.0;
                let (below, deep) = (y as f64 - 4.0, 30.0 * (1.0 - u * u));
                match below.abs().min((below - deep).abs()) {
                    _ if u.abs() > 1.0 => [0; 4],
                    ..2.5 => line,
                    _ if (0.0..deep).contains(&below) => inside,
                    _ => [0; 4],
                }
            });
            (image, [138.0, 127.0, 24.0, 8.2])
        };
        let (image, place) = grin([70, 30, 30, 255], [250, 246, 240, 255]);
        stack.layers[at] = Layer::new("mouth", place, image);
        let (image, place) = grin([0; 4], [90, 30, 30, 255]);
        let cavity = Layer::new("mouth-cavity", place, image);
        stack.layers.insert(at, cavity);
        let reference = expressions::tests::layers(&stack).drawing();
        let character = Character::from_stack(stack, reference).unwrap();
        let guides = character.guides(&ExpressionArt::default()).unwrap();
        assert!(guides.mouth.is_some());
        let rig = character.uncut(&guides).unwrap();
        let lower = rig
            .pieces()
            .iter()
            .find(|piece| piece.name == "mouth-lower");
        let lower = lower.unwrap().image.data();
        let [teeth, line] = [200..=255, 0..=90].map(|green| {
            let alike = |p: &&[u8; 4]| p[3] > 200 && green.contains(&p[1]);
            lower.iter().filter(alike).count()
        });
        assert!(teeth > 800 && line > 200, "{teeth} {line}");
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
            let image = Rgba8::new(size.0, size.1, [90, 60, 120, 255]);
            Layer::new(name, place, image)
        };
        // The back hair hangs past the waist; the front hair stays on the head.
        stack
            .layers
            .insert(0, hair("back hair", [85.0, 20.0, 130.0, 310.0]));
        stack
            .layers
            .push(hair("front hair", [100.0, 30.0, 100.0, 40.0]));
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::tests::layers(&stack).drawing();
        let model = Character::from_stack(stack, reference)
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
        assert!(zone("head").contains(&"front-hair".to_owned()));
        assert!(zone("head").contains(&"back-hair".to_owned()));
        let long = |id: &String| id.starts_with("back-hair-strand");
        assert!(!zone("head").iter().any(long));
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
        let image = Rgba8::new(24, 16, [230, 190, 170, 255]);
        let hand = Layer::new("hand-l", [214.0, 250.0, 16.0, 24.0], image);
        stack.layers.push(hand);
        let stack = Stack::new(stack.world, stack.layers);
        let reference = expressions::tests::layers(&stack).drawing();
        let model = Character::from_stack(stack, reference)
            .unwrap()
            .build(&ExpressionArt::default())
            .unwrap();
        let notes = crate::notes(&model);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("`wrist_left_bend`"), "{notes:?}");
    }
}
