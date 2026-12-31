//! The rig of a character, and the model it becomes.

mod body;
mod eyes;
mod face;
mod hair;
pub mod masks;
mod turn;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use catchlight_core::Model;
use glam::{DVec2, dvec2};

pub use self::body::{BODY_MOVE_X, BODY_MOVE_Y, BODY_YAW, SHOULDER_LEFT_LIFT, SHOULDER_RIGHT_LIFT};
use self::turn::Travel;
use super::body::Body;
use super::cloth::{Cloth, Maps};
use super::drape::Drape;
use super::expression_guides::{Contour, ExpressionGuides};
use super::fields::{Override, Tuning};
use super::frame::Anchors;
use super::hair::{Held, Strand, Touch, linked, touching};
use super::hair_gloss::{self, Ring};
use super::hair_shadow::{self, Shade};
use super::layers::{HairPiece, Layer, Stack};
use super::mouth::Mouth;
use super::parts::{Detail, PartMesh, mesh, painted_grid};
pub use super::pitch::CONTROL as BODY_PITCH;
use super::posture::{self, Posture};
use super::skull::Skull;
use super::tree::{Axis, Deform, Group, Node, Param, Part};
use super::tuck::Tuck;
use super::{arm_front, expression_art, limbs, mouth_draw};
use crate::error::{Result, RigError};
use crate::grid::{Rgb8, Rgba8};
use crate::motion::{Motion, Spring};
use crate::ops::par;
use crate::repair::Clothing;
use crate::step::{LeftOut, Step};

/// Turns the head, to the viewer's right as it grows.
pub const HEAD_YAW: Param = Param::new("head_yaw", -30.0, 30.0, 0.0);
/// Nods it, up as it grows.
pub const HEAD_PITCH: Param = Param::new("head_pitch", -30.0, 30.0, 0.0);
/// Tilts it, to the viewer's left as it grows.
pub const HEAD_ROLL: Param = Param::new("head_roll", -30.0, 30.0, 0.0);
/// Leans the body, to the viewer's left as it grows.
pub const BODY_ROLL: Param = Param::new("body_roll", -10.0, 10.0, 0.0);
pub(super) const ROLL_KEYS: [f64; 3] = [-30.0, 0.0, 30.0];
const UNIT: [f64; 2] = [0.0, 1.0];
const ENDS: [f64; 3] = [-1.0, 0.0, 1.0];

/// A character in pieces, and what moves each of them.
/// [`Character::uncut`](crate::Character::uncut) paints it whole, and the steps
/// in [`cut`](crate::cut) take it apart.
#[derive(Debug, Clone)]
pub struct Rig {
    pub(crate) stack: Stack,
    pub(crate) anchors: Anchors,
    pub(crate) body: Body,
    pub(crate) mouth: Option<Mouth>,
    closed_eyes: BTreeMap<&'static str, Contour>,
    pub(crate) tuning: Tuning,
    pub(super) skull: Skull,
    travel: Travel,
    pub(crate) hair_depth: BTreeMap<String, super::hair_depth::Guide>,
    pub(crate) hair_sway: BTreeMap<String, super::hair_sway::Map>,
    /// The last one for a layer counts.
    hair_held: Vec<(String, Held)>,
    /// Colours the locks of hair that must not be cut apart.
    pub(crate) hair_strands: Option<Rgba8>,
    pub(crate) strands: Vec<Strand>,
    pub(crate) touch: Option<Arc<Touch>>,
    pub(crate) arms: arm_front::Split,
    pub(crate) posture: Option<Posture>,
    pub(crate) cloth_sway: Maps,
    pub(crate) cloth: Cloth,
    /// The light on the hair and off it, as they were found before it is cut.
    pub(crate) ring: Option<Ring>,
    pub(crate) shades: Vec<Shade>,
    pub(crate) clothing: Clothing,
    left_out: LeftOut,
    known: Known,
}

/// What is read off the pieces once it is asked for, until they change.
#[derive(Debug, Clone, Default)]
struct Known {
    /// What the head tilts about, and how far below the chin hair stops
    /// tilting with it.
    tilt: OnceLock<(DVec2, f64)>,
    /// How strands that a caller cut take each other along.
    touch: OnceLock<Option<Arc<Touch>>>,
    /// What the clothes hold of the hair.
    tuck: OnceLock<Option<Tuck>>,
    /// How long hair drapes over the body.
    drape: OnceLock<Option<Drape>>,
}

/// What a caller gives beside the artwork.
#[derive(Debug, Clone, Copy, Default)]
pub struct Given<'a> {
    /// The drawing that the layers were cut from.
    pub picture: Option<&'a Rgb8>,
    pub guides: Option<&'a ExpressionGuides>,
    pub tuning: &'a [Override],
    pub body_parts: Option<&'a Layer>,
    pub left_out: LeftOut,
}

impl Rig {
    /// The pieces the model draws, from back to front.
    #[must_use]
    pub fn pieces(&self) -> &[Layer] {
        &self.stack.layers
    }

    /// Changes, adds, removes or reorders the pieces. Paint on one with
    /// [`Layer::repaint`]. [`motion`](Self::motion) refuses one that has no
    /// picture or no place in the drawing.
    pub fn edit_pieces(&mut self, edit: impl FnOnce(&mut Vec<Layer>)) {
        self.stack.edit(edit);
        self.known = Known::default();
    }

    /// Lets `cut` change the pieces, unless [`motion`](Self::motion) refuses one
    /// of them. The rig it gets is without them.
    pub(crate) fn recut<T: Default>(&mut self, cut: impl FnOnce(&mut Stack, &Self) -> T) -> T {
        if self.stack.check().is_err() {
            return T::default();
        }
        let none = Stack::new(self.stack.world, Vec::new());
        let mut stack = std::mem::replace(&mut self.stack, none);
        let made = cut(&mut stack, self);
        self.stack = stack;
        self.known = Known::default();
        made
    }

    /// Where the figure's features lie in the drawing.
    #[must_use]
    pub const fn anchors(&self) -> &Anchors {
        &self.anchors
    }

    /// The hair that was cut into strands.
    #[must_use]
    pub fn strands(&self) -> &[Strand] {
        &self.strands
    }

    /// Hair that a caller cut on its own, in the place of what
    /// [`cut::hair`](crate::cut::hair) finds. What holds a strand comes before
    /// it. Its pieces go in with [`edit_pieces`](Self::edit_pieces), before
    /// this or after it. [`motion`](Self::motion) refuses a strand without them.
    /// To change how the strands of the default cut swing, give them back.
    pub fn set_strands(&mut self, strands: Vec<Strand>) {
        let strands = linked(strands);
        let touch = self.touch.take();
        self.touch = touch.and_then(|touch| touch.with_swings(&self.strands, &strands));
        self.strands = strands;
        self.known = Known::default();
    }

    /// Lets each place of the hair cut from `layer` take only a share of its
    /// swing, from 0 where it stays with the head to 1 where it swings freely.
    /// What goes with that hair, such as its shade and its gloss, is held as
    /// well, and hair that swings beside it does not take it along. This goes
    /// before a map from
    /// [`with_hair_sway`](crate::Character::with_hair_sway).
    /// [`motion`](Self::motion) refuses a `layer` that no hair was cut from.
    pub fn hold_hair(&mut self, layer: &str, share: impl Fn(DVec2) -> f64 + Send + Sync + 'static) {
        let share = Held(Arc::new(move |p| share(p).clamp(0.0, 1.0)));
        self.hair_held.push((layer.to_owned(), share));
    }

    /// How the strands take each other along, as their cut found it or else by
    /// what shows of a caller's pieces.
    fn touch(&self) -> Option<&Arc<Touch>> {
        let own = || self.known.touch.get()?.as_ref();
        self.touch.as_ref().or_else(own)
    }

    /// The garments as they were drawn and as they were cleaned.
    #[must_use]
    pub const fn clothing(&self) -> &Clothing {
        &self.clothing
    }

    /// What moves the pieces. Change it, and go on with [`Motion::model`].
    pub fn motion(&self) -> Result<Motion<'_>> {
        let mut timing = crate::Timings::start();
        self.stack.check()?;
        self.strands.iter().try_for_each(Strand::check)?;
        self.check_held()?;
        if self.touch.is_none() && self.known.touch.get().is_none() {
            let touch = touching(&self.strands, &self.stack, self.anchors.face.w())?;
            self.known.touch.get_or_init(|| touch);
        }
        if self.known.tuck.get().is_none() {
            let tuck = self.read_tuck();
            self.known.tuck.get_or_init(|| tuck);
        }
        let builder = Builder::new(self);
        let (root, welds) = builder.body()?;
        timing.stage("motion");
        Ok(Motion::new(self, root, welds, self.springs()))
    }

    /// The model that draws the pieces and moves them by the default
    /// [`motion`](Self::motion). [`crate::finish`] adds what it still lacks,
    /// such as the standard controls.
    pub fn model(&self) -> Result<Model> {
        self.motion()?.model()
    }

    /// Those of the hair and of loose cloth, as far as their pieces are there.
    fn springs(&self) -> Vec<Spring> {
        let strands = self.strands.iter();
        let strands = strands.filter_map(|s| Some((s.swing.as_ref()?, &s.parts)));
        let cloth = self.cloth.pieces.iter();
        let cloth = cloth.map(|piece| (&piece.swing, &piece.parts));
        let springs = strands.chain(cloth).map(|(swing, parts)| Spring {
            parts: parts
                .iter()
                .filter(|part| self.stack.piece(part).is_some())
                .cloned()
                .collect(),
            swing: Arc::clone(swing),
        });
        springs.filter(|spring| !spring.parts.is_empty()).collect()
    }

    /// Every piece whole, down to the paint that a cut or a pose brings out.
    pub(crate) fn uncut(
        stack: &Stack,
        anchors: Anchors,
        mut tuning: Tuning,
        given: &Given<'_>,
    ) -> Result<Self> {
        let guides = given.guides;
        let guide = guides.and_then(|guides| guides.mouth.as_ref());
        let eyes = guides.and_then(|guides| guides.closed_eyes.as_ref());
        if let Some(guides) = guides {
            guides.check()?;
        }
        let with = |step| !given.left_out.has(step);
        let picture = given.picture.filter(|_| with(Step::HairShadow));
        let shades = picture.map(|picture| hair_shadow::find(stack, picture, &anchors));
        let ring = with(Step::HairGloss).then(|| hair_gloss::find(stack, &anchors));
        let lips = stack.get("mouth").cloned();
        let (stack, outline) = mouth_draw::draw(stack, &anchors, guide)?;
        let refused = |message: &str| Err(RigError::Expression(message.to_owned()));
        if guide.is_some() && outline.is_none() {
            return refused("mouth guidance requires a measured mouth aperture");
        }
        if eyes.is_some_and(|eyes| !eyes.keys().eq(anchors.eyes.keys())) {
            return refused("closed-eye guidance must cover each measured eye and no other");
        }
        let stack = with_eye_art(stack, &anchors, guides)?;
        let chin = anchors.roll.to_canvas(dvec2(anchors.cx, anchors.chin_y));
        let stack = super::collar::with_facing(stack, chin.x);
        tuning.apply(given.tuning);
        let roll = anchors.roll;
        if stack.get("face").or_else(|| stack.get("head")).is_none() {
            return Err(RigError::Rig("the rig needs a face layer".to_owned()));
        }
        let skull = Skull::of(&stack, &anchors).with_features(&stack, lips.as_ref(), &anchors);
        let travel = Travel::of(anchors.facing, &tuning);
        let mut stack = super::legs::underpaint(super::legs::parted(stack));
        let posture = given
            .body_parts
            .zip(stack.piece("torso"))
            .filter(|_| limbs::arm_pieces().all(|(_, name)| stack.piece(&name).is_none()))
            .map(|(map, torso)| Posture::read(torso, &posture::over(torso, map), &anchors));
        let spine = posture.as_ref().map(|posture| posture.spine);
        let body = Body::posed_as(&anchors, &stack, &tuning, spine);
        let shoulder = |side: &str| body.arms.get(side).map(|arm| arm.root);
        let sizes = [anchors.face.h(), anchors.waist_y];
        arm_front::tuck(&mut stack, shoulder, sizes);
        Ok(Self {
            body,
            mouth: outline.map(|hole| Mouth::new(roll, hole, guide.cloned())),
            closed_eyes: eyes
                .into_iter()
                .flatten()
                .map(|(&side, eye)| (side, eye.samples))
                .collect(),
            stack,
            anchors,
            tuning,
            skull,
            travel,
            hair_depth: BTreeMap::new(),
            hair_sway: BTreeMap::new(),
            hair_held: Vec::new(),
            hair_strands: None,
            strands: Vec::new(),
            touch: None,
            arms: arm_front::Split::default(),
            posture,
            cloth_sway: Maps::new(),
            cloth: Cloth::default(),
            ring: ring.flatten(),
            shades: shades.unwrap_or_default(),
            clothing: Clothing::new(),
            left_out: given.left_out,
            known: Known::default(),
        })
    }

    pub(super) fn chin(&self) -> DVec2 {
        let a = &self.anchors;
        a.roll.to_canvas(dvec2(a.cx, a.chin_y))
    }
}

fn with_eye_art(
    stack: Stack,
    anchors: &Anchors,
    guides: Option<&ExpressionGuides>,
) -> Result<Stack> {
    match guides.and_then(|guides| guides.closed_eyes.as_ref()) {
        Some(closed) => expression_art::eyes(stack, anchors, closed),
        None => Ok(stack),
    }
}

struct Builder<'a> {
    rig: &'a Rig,
    a: &'a Anchors,
    tuning: &'a Tuning,
    stack: &'a Stack,
    claimed: BTreeSet<&'a str>,
    /// How hair turns with the head, by the name of all that turns the same way.
    turns: BTreeMap<&'a str, Deform<'a>>,
}

impl<'a> Builder<'a> {
    const fn new(rig: &'a Rig) -> Self {
        Self {
            rig,
            a: &rig.anchors,
            tuning: &rig.tuning,
            stack: &rig.stack,
            claimed: BTreeSet::new(),
            turns: BTreeMap::new(),
        }
    }

    fn part(&mut self, layer: &'a Layer, detail: Detail) -> Part<'a> {
        self.claimed.insert(&layer.name);
        Part::new(layer, Self::part_mesh(layer, detail, self.a.face.h()))
    }

    fn part_mesh(layer: &Layer, detail: Detail, face_height: f64) -> PartMesh {
        if matches!(layer.tag.as_str(), "eyebrow-l" | "eyebrow-r")
            && let Some(mesh) = super::parts::brow_mesh(layer)
        {
            return mesh;
        }
        // Match cell size across the face and its ink. A contour triangulation
        // can fold thin slivers of paint even when the skin turns smoothly.
        if detail == Detail::Skin {
            let [_, _, w, h] = layer.place;
            let cells = (24.0 * w.max(h) / face_height).ceil().clamp(8.0, 24.0);
            return painted_grid(layer, cells as usize);
        }
        mesh(layer, detail)
    }

    fn take_where(&mut self, detail: Detail, wanted: impl Fn(&Layer) -> bool) -> Vec<Part<'a>> {
        let layers = self.stack.layers.iter();
        let layers: Vec<_> = layers
            .filter(|layer| !self.claimed.contains(&*layer.name) && wanted(layer))
            .collect();
        self.claimed.extend(layers.iter().map(|layer| &*layer.name));
        let height = self.a.face.h();
        let meshes = par::map(&layers, |layer| Self::part_mesh(layer, detail, height));
        let parts = layers.into_iter().zip(meshes);
        parts.map(|(layer, mesh)| Part::new(layer, mesh)).collect()
    }

    fn take(&mut self, detail: Detail, tags: &[&str]) -> Vec<Part<'a>> {
        self.take_where(detail, |layer| tags.contains(&layer.motion_tag()))
    }

    fn take_side(&mut self, detail: Detail, kinds: &[&str], side: &str) -> Vec<Part<'a>> {
        let tags: Vec<String> = kinds.iter().map(|kind| format!("{kind}-{side}")).collect();
        self.take_where(detail, |layer| tags.iter().any(|t| t == layer.motion_tag()))
    }

    /// The head with its hair, and the hair that hangs behind the body.
    fn head(&mut self) -> Result<Vec<Node<'a>>> {
        let mut children: Vec<Node<'a>> = Vec::new();
        children.extend(self.headback().map(Node::from));
        let (behind, hair) = self.hair();
        let mut hair = nodes(hair);
        hair.extend(self.hair_light().into_iter().map(Node::from));
        if let Some(lifts) = self.hair_lifts(false).filter(|_| !hair.is_empty()) {
            let hair = Group {
                guide_rows: self.rig.body.hanging_rows(),
                ..Group::new("Hair", lifts, (12, 36), hair)
            };
            children.push(hair.into());
        } else {
            children.append(&mut hair);
        }
        children.extend(self.jaw_shadow().map(Node::from));
        let mut face = self.face();
        let features = self.features(&mut face.children)?;
        children.push(face.into());
        children.extend(self.ears().into_iter().map(Node::from));
        children.extend(features.into_iter().map(Node::from));
        let headwear = self.take(Detail::Hair, &["headwear"]);
        if !headwear.is_empty() {
            let turn = |mut part: Part<'a>| {
                let depth = self.rig.hair_depth.get(&part.layer.name);
                part.deforms
                    .push(self.hair_turn(HairPiece::Front, |_| 0.0, depth, None));
                part.into()
            };
            let group = Group::new(
                "Headwear",
                Vec::new(),
                (8, 10),
                headwear.into_iter().map(turn).collect(),
            );
            children.push(group.into());
        }
        let rig = self.rig;
        let tilted = Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            rig.tilted(p, v[0] / 30.0)
        });
        // No mesh cell above the jaw should interpolate the hanging
        // hair's resistance to rotation into the face, and those below it
        // have to follow how that grows.
        let (chin, (_, reach)) = (rig.chin().y, rig.tilt());
        let rows = [0.0, 0.25, 0.5, 0.75, 1.0].map(|down| chin + down * reach);
        let head = Group {
            guide_rows: rows.to_vec(),
            ..Group::new("Head", [tilted], (6, 10), children)
        };
        Ok([Some(head), behind]
            .into_iter()
            .flatten()
            .map(Node::from)
            .collect())
    }
}

fn nodes(parts: Vec<Part<'_>>) -> Vec<Node<'_>> {
    parts.into_iter().map(Node::from).collect()
}

#[cfg(test)]
pub fn document(rig: &Rig) -> Result<catchlight_core::formats::clm::ClmFile> {
    rig.motion()?.file()
}

#[cfg(test)]
pub mod tests {
    use catchlight_core::formats::clm::ClmNodeKind;
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::*;
    use crate::cut;
    use crate::grid::Grid;
    use crate::layers::Place;
    use crate::ops::mesh::Triangle;
    use crate::rig::expression_guides::ClosedEye;
    use crate::rig::frame::tests::portrait;
    use crate::rig::frame::{SIDES, measure};
    use crate::rig::material::bind;
    use crate::rigmeasure::{geometry, mesh};

    pub fn ellipse(name: &str, place: Place, colour: [u8; 3]) -> Layer {
        let (h, w) = (place[3] as usize, place[2] as usize);
        let image = Grid::from_fn(h, w, |y, x| {
            let u = (x as f64 + 0.5) / w as f64 * 2.0 - 1.0;
            let v = (y as f64 + 0.5) / h as f64 * 2.0 - 1.0;
            let [r, g, b] = colour;
            [r, g, b, if u * u + v * v < 1.0 { 255 } else { 0 }]
        });
        Layer::new(name, place, image)
    }

    pub fn solid(name: &str, place: Place) -> Layer {
        let image = Rgba8::new(place[3] as usize, place[2] as usize, [60, 50, 50, 255]);
        Layer::new(name, place, image)
    }

    pub fn character() -> Stack {
        let mut layers = portrait().layers;
        layers.retain(|layer| layer.tag != "mouth");
        layers.extend([
            ellipse("mouth-cavity", [138.0, 124.0, 24.0, 12.0], [70, 20, 20]),
            ellipse("mouth", [136.0, 122.0, 28.0, 16.0], [90, 30, 30]),
            ellipse("eye-aperture-r", [112.0, 90.0, 24.0, 12.0], [255; 3]),
            ellipse("eye-aperture-l", [164.0, 90.0, 24.0, 12.0], [255; 3]),
            solid("eyelash-r", [110.0, 88.0, 28.0, 3.0]),
            solid("eyelash-l", [162.0, 88.0, 28.0, 3.0]),
            solid("eyebrow-r", [112.0, 78.0, 24.0, 3.0]),
            solid("eyebrow-l", [164.0, 78.0, 24.0, 3.0]),
            solid("front hair", [95.0, 25.0, 110.0, 45.0]),
            solid("neck", [138.0, 150.0, 24.0, 40.0]),
            solid("thigh-l", [150.0, 320.0, 40.0, 70.0]),
            solid("thigh-r", [110.0, 320.0, 40.0, 70.0]),
        ]);
        Stack::new(portrait().world, layers)
    }

    /// The model of a rig, to follow places of the drawing through poses.
    pub struct Posed {
        model: Loaded,
        middle: DVec2,
    }

    impl Posed {
        pub fn of(rig: &Rig) -> Self {
            Self {
                model: Loaded::from_clm_file(&document(rig).unwrap()).unwrap(),
                middle: 0.5 * rig.stack.world,
            }
        }

        pub fn shape(&self, part: &str, pose: &[(&str, f64)]) -> (Vec<Triangle>, Vec<DVec2>) {
            let id = NodeId::new(part.replace(' ', "-")).unwrap();
            let pose: Vec<_> = pose
                .iter()
                .map(|&(name, value)| (ParamId::new(name).unwrap(), value))
                .collect();
            let pose: Vec<_> = pose.iter().map(|(name, value)| (name, *value)).collect();
            let mut shapes = geometry(&self.model, &pose, [&id]).unwrap();
            let verts = shapes.remove(&id).unwrap().into_iter();
            let verts = verts.map(|p| self.middle + dvec2(p.x, -p.y));
            (mesh(&self.model, &id).unwrap().tris, verts.collect())
        }

        /// Where `pose` takes the place `at` of a part.
        pub fn place(&self, pose: &[(&str, f64)], part: &str, at: DVec2) -> DVec2 {
            let (tris, rest) = self.shape(part, &[]);
            bind(&rest, &tris, &[at]).evaluate(&self.shape(part, pose).1)[0].unwrap()
        }

        /// Which place of a part `pose` takes `to`, if it covers that.
        pub fn under(&self, pose: &[(&str, f64)], part: &str, to: DVec2) -> Option<DVec2> {
            let (tris, posed) = self.shape(part, pose);
            bind(&posed, &tris, &[to]).evaluate(&self.shape(part, &[]).1)[0]
        }
    }

    impl Rig {
        pub fn new(stack: &Stack, guides: Option<&ExpressionGuides>) -> Result<Self> {
            Self::tuned(stack, guides, &[])
        }

        pub fn tuned(
            stack: &Stack,
            guides: Option<&ExpressionGuides>,
            tuning: &[Override],
        ) -> Result<Self> {
            let anchors = measure(stack)?;
            let given = Given {
                guides,
                tuning,
                ..Given::default()
            };
            Self::measured(stack, anchors, Tuning::default(), &given)
        }

        /// Taken through every step that was not left out.
        pub fn measured(
            stack: &Stack,
            anchors: Anchors,
            tuning: Tuning,
            given: &Given<'_>,
        ) -> Result<Self> {
            let mut rig = Self::uncut(stack, anchors, tuning, given)?;
            cut::all(&mut rig, given.left_out);
            Ok(rig)
        }
    }

    fn lash_height(model: &Loaded, puppet: &mut Puppet, open: f32) -> f32 {
        puppet.set_param_value(&ParamId::new("eye_right_open").unwrap(), open);
        puppet.tick(model, 1.0 / 60.0);
        let lash = puppet.node_idx(&NodeId::new("eyelash-r").unwrap()).unwrap();
        let offsets = puppet.combined_deform(lash).unwrap();
        offsets.iter().map(|offset| offset.y).sum::<f32>() / offsets.len() as f32
    }

    #[test]
    fn a_drawn_character_becomes_a_model_that_loads_and_blinks() {
        let rig = Rig::new(&character(), None).unwrap();
        assert!(rig.mouth.is_some());
        let file = document(&rig).unwrap();
        for layer in &rig.stack.layers {
            assert!(file.doc.nodes.iter().any(|node| node.name == layer.name));
        }
        let responses = file.doc.nodes.iter();
        let responses = responses.filter(|n| matches!(n.kind, ClmNodeKind::MotionResponse(_)));
        assert!(responses.count() > 2);

        for side in SIDES {
            let iris = NodeId::new(format!("irides-{side}")).unwrap();
            let node = file.doc.nodes.iter().find(|n| n.id == iris).unwrap();
            let ClmNodeKind::Part(part) = &node.kind else {
                unreachable!()
            };
            let masks: Vec<_> = part.masks.iter().map(|mask| mask.source.as_str()).collect();
            assert_eq!(masks, [format!("eye-aperture-{side}")]);
        }

        let model = Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        assert!(lash_height(&model, &mut puppet, 1.0).abs() < 1e-3);
        assert!(lash_height(&model, &mut puppet, 0.0) < -5.0);
        for id in ["head_yaw", "body_roll", "mouth_open", "leg_left_swing"] {
            assert!(
                puppet.param_limits(&ParamId::new(id).unwrap()).is_some(),
                "{id}"
            );
        }
    }

    #[test]
    fn at_rest_no_frame_moves_its_art() {
        let file = document(&Rig::new(&character(), None).unwrap()).unwrap();
        let model = Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        puppet.tick(&model, 1.0 / 60.0);
        let frames = file
            .doc
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, ClmNodeKind::MeshGroup(_)));
        let mut seen = 0;
        for node in frames {
            let offsets = puppet
                .combined_deform(puppet.node_idx(&node.id).unwrap())
                .unwrap();
            assert!(
                offsets
                    .iter()
                    .all(|&offset| offset == catchlight_core::Vec2::ZERO),
                "{}",
                node.name
            );
            seen += 1;
        }
        assert!(seen > 5);
    }

    #[test]
    fn sparse_characters_still_load() {
        for missing in [
            &["eye", "irides"][..],
            &["hair", "mouth"],
            &["wear", "neck"],
        ] {
            let mut layers = character().layers;
            layers.retain(|layer| !missing.iter().any(|part| layer.tag.contains(part)));
            let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
            let file = document(&rig).unwrap();
            Loaded::from_clm_bytes(&file.encode().unwrap()).unwrap();
        }
        assert!(Rig::new(&Stack::new(dvec2(64.0, 64.0), Vec::new()), None).is_err());
    }

    #[test]
    fn closed_eye_guidance_covers_the_measured_eyes() {
        let mut stack = character();
        stack.layers.retain(|layer| !layer.tag.ends_with("-l"));
        let eye = ClosedEye {
            samples: [0.0; 33],
            lash_image: Rgba8::new(1, 1, [0; 4]),
            fold_image: None,
            corners: [DVec2::ZERO, DVec2::X],
            reference_height: 1.0,
        };
        for sides in [&["l", "r"][..], &["l"]] {
            let guides = ExpressionGuides {
                mouth: None,
                closed_eyes: Some(sides.iter().map(|&side| (side, eye.clone())).collect()),
            };
            let error = Rig::new(&stack, Some(&guides)).unwrap_err().to_string();
            assert!(error.contains("each measured eye"), "{error}");
        }
    }
}
