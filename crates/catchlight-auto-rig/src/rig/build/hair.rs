//! The hair, the tilts its strands swing with, and the shade and gloss that go
//! with it.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::{BODY_ROLL, Builder, HEAD_ROLL, HEAD_YAW, ROLL_KEYS, Rig};
use crate::ops::math::linspace;
use crate::ops::par;
use crate::rig::body::{Lean, Role};
use crate::rig::drape::Drape;
use crate::rig::frame::SIDES;
use crate::rig::hair::{Side, Strand, Swing};
use crate::rig::hair_ride::{self, Ride, Slide};
use crate::rig::layers::{HairPiece, Layer};
use crate::rig::parts::painted_grid;
use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Part};
use crate::rig::tuck::Tuck;
use crate::rig::{fields, hair, hair_backing, hair_gloss};
use crate::step::Step;
use crate::tags::{self, HAIR_FILL, HAIR_SHADOW};
use crate::{Result, RigError};

/// The cells of a mesh over still hair, in face widths.
const HAIR_CELL: f64 = 0.13;
/// How far gloss slides over the hair as the head nods or turns in full, and
/// as a strand bends in full, in face widths.
const SLIDE: f64 = 0.06;
const SWUNG: f64 = 0.02;
/// The most of a full turn or nod that it slides by.
const FULL: f64 = 1.3;
/// The least share of a sheet that a strand has to carry to let it shine.
const CARRIES: f64 = 0.06;

type Tilts<'a> = [hair::Tilt<'a>; 2];

impl Rig {
    /// Whether `layer` is shade or gloss that goes with the hair beside it.
    fn rides(&self, layer: &Layer) -> bool {
        let left_out = |step| self.left_out.has(step);
        (layer.tag == HAIR_SHADOW && !left_out(Step::HairShadow))
            || (hair_gloss::is(layer) && !left_out(Step::HairGloss))
    }

    /// Whether hair hangs behind the head, or goes behind the clothes.
    pub(super) fn hangs_behind(&self, layer: &Layer) -> bool {
        self.strand_of(layer).map_or_else(
            || !HairPiece::of(layer).is_some_and(HairPiece::front),
            Strand::hangs_behind,
        )
    }

    fn strand_of(&self, layer: &Layer) -> Option<&Strand> {
        let mut strands = self.strands.iter();
        strands.find(|strand| strand.parts.contains(&layer.name))
    }

    fn strand(&self, name: &str) -> Option<&Strand> {
        self.strands.iter().find(|strand| strand.name == name)
    }

    /// Whether all pieces of `strand` were taken out.
    fn is_gone(&self, strand: &Strand) -> bool {
        let mut parts = strand.parts.iter();
        parts.all(|part| self.stack.piece(part).is_none())
    }

    /// The pieces of hair, without the sheets that go with them.
    fn hair(&self) -> impl Iterator<Item = &Layer> {
        let layers = self.stack.layers.iter();
        layers.filter(|layer| HairPiece::of(layer).is_some() && !self.rides(layer))
    }

    /// The strand that a layer of hair is of, and what hair that is.
    fn strand_piece(&self, layer: &Layer) -> (Option<&Strand>, HairPiece) {
        let strand = self.strand_of(layer);
        let piece = strand.map(|strand| strand.piece);
        let piece = piece.or_else(|| HairPiece::of(layer));
        (strand, piece.unwrap_or(HairPiece::Front))
    }

    /// A name for all the hair that turns with the head in the same way.
    fn alike<'a>(&'a self, layer: &'a Layer) -> &'a str {
        let (strand, piece) = self.strand_piece(layer);
        let hangs = strand.is_some_and(|strand| strand.ends != [0.0; 2]);
        if piece.front() && layer.name != HAIR_FILL && !hangs {
            strand.map_or_else(|| layer.source(), Strand::source)
        } else {
            &layer.name
        }
    }

    /// Refuses to hold hair that is not there.
    pub(super) fn check_held(&self) -> Result<()> {
        let whole = |layer: &&Layer| layer.name != HAIR_FILL && self.strand_of(layer).is_none();
        let whole = self.hair().filter(whole).map(|layer| &*layer.name);
        let hair: Vec<_> = self
            .strands
            .iter()
            .map(Strand::source)
            .chain(whole)
            .collect();
        for (name, _) in &self.hair_held {
            if !hair.iter().any(|layer| tags::means(name, layer)) {
                let why = format!("no hair was cut from {name:?}, so none of it can be held");
                return Err(RigError::Rig(why));
            }
        }
        Ok(())
    }

    /// How a caller holds the hair cut from `layer`.
    fn hair_held(&self, layer: &str) -> Option<hair::Share<'static>> {
        let mut held = self.hair_held.iter().rev();
        let (_, held) = held.find(|(name, _)| tags::means(name, layer))?;
        Some(Arc::clone(&held.0))
    }

    pub(super) fn read_tuck(&self) -> Option<Tuck> {
        let behind: Vec<_> = self.hair().filter(|l| self.hangs_behind(l)).collect();
        let mut tuck = Tuck::of(&behind, &self.stack, &self.anchors)?;
        if let Some(touch) = self.touch() {
            let behind = |name: &str| self.strand(name).is_some_and(Strand::hangs_behind);
            let gone = self.strands.iter().filter(|strand| self.is_gone(strand));
            let gone: Vec<_> = gone
                .map(|strand| Side::Strand(strand.name.clone()))
                .collect();
            let seams = touch.seams().iter();
            let seams = seams.filter(|seam| !seam.sides.iter().any(|side| gone.contains(side)));
            tuck.hold_touching(&seams.collect::<Vec<_>>(), behind);
        }
        Some(tuck)
    }

    /// How long hair drapes over the body.
    pub(super) fn drape(&self) -> Option<&Drape> {
        let drape = self.known.drape.get_or_init(|| {
            let hair: Vec<_> = self.hair().collect();
            let strands: Vec<_> = self.strands.iter().map(Strand::parts).collect();
            let joints = SIDES.map(|side| self.body.shoulder(side).y);
            let joint = joints.into_iter().fold(f64::NEG_INFINITY, f64::max);
            Drape::of(&hair, &strands, &self.stack, &self.anchors, joint)
        });
        drape.as_ref()
    }

    pub(super) fn tuck(&self) -> Option<&Tuck> {
        self.known.tuck.get()?.as_ref()
    }

    /// How firmly the clothes hold each place on a layer of hair against a tilt
    /// of the head, if they do.
    fn held(&self, layer: &Layer) -> Option<hair::Share<'_>> {
        if self.hangs_behind(layer) {
            return self.tuck()?.held(None);
        }
        self.strand_held(self.strand_of(layer)?)
    }

    fn strand_held(&self, strand: &Strand) -> Option<hair::Share<'_>> {
        let front = (!strand.hangs_behind()).then_some(&*strand.name);
        self.tuck()?.held(front)
    }

    /// Where a tilt of the head by `share` of the largest takes `p`. What hangs
    /// below the chin tilts less, the lower it is.
    #[must_use]
    pub fn tilted(&self, p: DVec2, share: f64) -> DVec2 {
        self.rolled(share).place(p)
    }

    fn rolled(&self, share: f64) -> fields::HeadRoll {
        let (pivot, reach) = self.tilt();
        fields::HeadRoll {
            pivot,
            chin_y: self.chin().y,
            reach,
            degrees: share * self.tuning.roll_degrees,
            hold: self.tuning.hair_roll_hold / 100.0,
        }
    }

    pub(super) fn tilt(&self) -> (DVec2, f64) {
        *self.known.tilt.get_or_init(|| {
            let rests = hair_backing::rests_on_body(&self.stack, &self.anchors);
            let share = if rests { 0.6 } else { 1.3 };
            (self.neck_bend().0, share * self.anchors.face.h())
        })
    }

    /// The rows from the chin down where hanging hair leaves the tilt of the head,
    /// close enough to bend it smoothly.
    pub(super) fn tilt_rows(&self) -> Vec<f64> {
        let (chin, (_, reach)) = (self.chin().y, self.tilt());
        linspace(chin, chin + reach, 9)
    }

    /// How the head tilts by itself, and `role` with the body.
    pub(super) fn tilts<'a>(&'a self, role: Role<'a>) -> Tilts<'a> {
        let lean = Lean {
            roll: self.tuning.body_roll_degrees,
            ..Lean::default()
        };
        [
            hair::Tilt {
                param: HEAD_ROLL,
                pose: Arc::new(move |p| self.tilted(p, 1.0)),
            },
            hair::Tilt {
                param: BODY_ROLL,
                pose: Arc::new(move |p| self.body.posed(&[p], lean, role)[0]),
            },
        ]
    }

    /// What `swing` does to a part that hangs from the head. Its springs come
    /// in with a [`Spring`](crate::motion::Spring). A strand of hair also goes
    /// with those that touch it, so all that moves one is in
    /// [`motion`](Self::motion).
    #[must_use]
    pub fn swings(&self, swing: &Swing) -> Vec<Deform<'_>> {
        swing.deforms(&self.tilts(Role::Head), None)
    }
}

impl<'a> Builder<'a> {
    /// The hair behind the head, and each other layer of hair. All of it turns
    /// with the head, and the strands also swing.
    pub(super) fn hair(&mut self) -> (Option<Group<'a>>, Vec<Part<'a>>) {
        let rig = self.rig;
        self.claimed.extend(rig.hair().map(|layer| &*layer.name));
        let kinds: BTreeMap<_, _> = rig.hair().map(|layer| (rig.alike(layer), layer)).collect();
        let kinds: Vec<_> = kinds.into_iter().collect();
        let turns = par::map(&kinds, |&(alike, layer)| (alike, self.turn_of(layer)));
        self.turns = turns.into_iter().collect();
        let (behind, front): (Vec<_>, Vec<_>) =
            rig.hair().partition(|layer| rig.hangs_behind(layer));
        let front = self.hair_parts(&front, |layer, points| self.swings_on_head(layer, points));
        (self.hair_behind(&behind), front)
    }

    fn hair_parts(
        &self,
        layers: &[&'a Layer],
        swings: impl Fn(&'a Layer, &[DVec2]) -> Vec<Deform<'a>> + Sync,
    ) -> Vec<Part<'a>> {
        let draped = self.rig.drape().is_some();
        par::map(layers, |&layer| {
            let cells = layer.place[2].max(layer.place[3]) / (HAIR_CELL * self.a.face.w());
            let strand = self.rig.strand_of(layer);
            let mesh = strand.and_then(|strand| strand.mesh(layer, draped));
            let mesh = mesh.unwrap_or_else(|| painted_grid(layer, cells.ceil().max(1.0) as usize));
            let mut deforms = vec![self.turns[self.rig.alike(layer)].clone()];
            deforms.extend(swings(layer, &mesh.verts));
            deforms.extend(self.hair_lifts(layer).into_iter().flatten());
            Part {
                deforms,
                ..Part::new(layer, mesh)
            }
        })
    }

    /// Hair behind the head tilts with it, but for what the body hides.
    fn hair_behind(&self, layers: &[&'a Layer]) -> Option<Group<'a>> {
        if layers.is_empty() {
            return None;
        }
        let rig = self.rig;
        let tuck = rig.tuck().and_then(|tuck| tuck.held(None));
        let parts = self.hair_parts(layers, |layer, points| self.swings_of(layer, points));
        let tilted = Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            let held = tuck.as_ref().map_or(0.0, |tuck| tuck(p));
            rig.tilted(p, v[0] / 30.0).lerp(p, held)
        });
        let parts = parts.into_iter().map(Node::from).collect();
        Some(Group {
            guide_rows: rig.tilt_rows(),
            ..Group::new("Hair Behind", [tilted], (12, 24), parts)
        })
    }

    /// How a layer of hair turns with the head, and all that is `alike`.
    fn turn_of(&self, layer: &'a Layer) -> Deform<'a> {
        let (strand, piece) = self.rig.strand_piece(layer);
        let source = strand.map_or_else(|| layer.source(), Strand::source);
        let fill = layer.name == HAIR_FILL;
        let touch = self.rig.touch();
        let hangs = strand.is_some_and(|strand| strand.ends != [0.0; 2]);
        let behind = move |p| match touch {
            Some(touch) if fill || hangs => touch.rear(strand, p),
            Some(touch) if strand.is_none() && !piece.front() => 1.0 - touch.fore(p),
            _ if strand.is_none() && !piece.front() => 1.0,
            _ => 0.0,
        };
        let depth = self.rig.hair_depth.get(source);
        // Hair in front that hangs behind the head has no skin under it.
        let fore = piece.front() && !fill && strand.is_none_or(|s| s.ends[0] < 1.0);
        let held = self.rig.hair_sway.get(source).filter(|_| fore);
        self.hair_turn(piece, behind, depth, held)
    }

    /// How a strand tilts that is still there.
    fn tilts_of(&self, strand: &str) -> Option<Vec<hair::Tilt<'a>>> {
        let rig = self.rig;
        let strand = rig.strand(strand).filter(|strand| !rig.is_gone(strand))?;
        let [mut tilt, lean] = rig.tilts(Role::Head);
        if let Some(held) = rig.strand_held(strand) {
            tilt.pose = Arc::new(move |p| rig.tilted(p, 1.0).lerp(p, held(p)));
        }
        Some(vec![tilt, lean])
    }

    /// How places on a layer of hair swing in the group of the head, and what
    /// holds them back as that tilts.
    fn swings_on_head(&self, layer: &'a Layer, points: &[DVec2]) -> Vec<Deform<'a>> {
        let mut swings = self.swings_of(layer, points);
        let rig = self.rig;
        let Some(held) = rig.held(layer) else {
            return swings;
        };
        let back = Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            let held = held(p);
            if held == 0.0 {
                return p;
            }
            let roll = rig.rolled(v[0] / 30.0);
            roll.before(roll.place(p).lerp(p, held))
        });
        let hang = |swing: &Deform<'_>| swing.axes[0].param == HEAD_ROLL;
        let back = match swings.iter().position(hang) {
            Some(at) => swings.swap_remove(at).then(back),
            None => back,
        };
        swings.push(back);
        swings
    }

    /// How places on a layer of hair swing.
    fn swings_of(&self, layer: &Layer, points: &[DVec2]) -> Vec<Deform<'a>> {
        let rig = self.rig;
        let sway = |layer: &str| -> Option<hair::Share<'a>> {
            rig.hair_held(layer).or_else(|| {
                let map = rig.hair_sway.get(layer)?;
                Some(Arc::new(|p| map.share(p)))
            })
        };
        let strand = self.rig.strand_of(layer);
        let free = layer.name == HAIR_FILL || strand.is_some_and(|s| s.swing.is_some());
        let touch = self.rig.touch().filter(|_| free);
        let name = strand.map(|strand| strand.name.as_str());
        let tilts = |strand: &str| self.tilts_of(strand);
        touch.map_or_else(Vec::new, |touch| touch.deforms(name, tilts, sway, points))
    }

    /// The shade that hair casts and the gloss on it.
    pub(super) fn hair_light(&mut self) -> Vec<Part<'a>> {
        let sheets = self.stack.layers.iter();
        let sheets: Vec<_> = sheets.filter(|layer| self.rig.rides(layer)).collect();
        self.claimed.extend(sheets.iter().map(|layer| &*layer.name));
        par::map(&sheets, |&sheet| self.riding(sheet))
    }

    /// A sheet that goes with the hair over it, or with what it shines on.
    fn riding(&self, sheet: &'a Layer) -> Part<'a> {
        let gloss = hair_gloss::is(sheet);
        let hair = self.stack.layers.iter().filter_map(|layer| {
            let below = layer.rank < sheet.rank;
            let piece = HairPiece::of(layer).filter(|_| below == gloss && !self.rig.rides(layer));
            Some((layer, piece?.front()))
        });
        let mut hair: Vec<_> = hair.collect();
        if let Some(&(_, front)) = hair.last().filter(|_| gloss) {
            // Past the edge of the front hair, its gloss does not go with what
            // hangs behind the head.
            hair.retain(|hair| hair.1 == front);
        }
        let hair: Vec<_> = hair.into_iter().map(|hair| hair.0).collect();
        let face = self.a.face.w();
        let ride = Arc::new(Ride::of(&hair, sheet, face));
        let mesh = hair_ride::mesh(sheet, face);
        let moves = |layer, points: &[DVec2]| {
            let mut moves = self.swings_on_head(layer, points);
            moves.extend(self.hair_lifts(layer).into_iter().flatten());
            moves
        };
        let turn = |layer| {
            let alike = self.rig.alike(layer);
            (alike, self.turns[alike].clone())
        };
        let slide = if gloss {
            self.slide()
        } else {
            Arc::new(|_: &[Axis], _: &[f64], _| DVec2::ZERO)
        };
        Part {
            deforms: ride.deforms(&mesh.verts, turn, moves, &slide),
            fades: if gloss {
                self.shine(sheet, &ride, &mesh.verts)
            } else {
                Vec::new()
            },
            ..Part::new(sheet, mesh)
        }
    }

    /// Gloss stays where the light falls: it slides up the hair as the head
    /// nods, up the side that turns away, and along a strand that bends.
    fn slide(&self) -> Slide<'a> {
        let (rig, a) = (self.rig, self.a);
        let face = a.face.w();
        let crown = a.roll.to_canvas(dvec2(a.axis, a.crown_y - 0.25 * face));
        let strands = rig
            .strands
            .iter()
            .filter_map(|strand| strand.swing.as_ref());
        let bends = strands.flat_map(|swing| {
            let share = 1.0 / swing.joints() as f64;
            (0..swing.joints()).map(move |joint| (swing.bend_param(joint).id, share))
        });
        let bends: BTreeMap<_, _> = bends.collect();
        Arc::new(move |axes, v, p| {
            let up = if let [axis] = axes {
                let share = bends.get(&axis.param.id).copied().unwrap_or(0.0);
                SWUNG * share * v[0] / axis.param.max
            } else {
                let look = rig.look(v);
                let across = (a.roll.to_aligned(p).x - a.axis) / face;
                let [nod, turn] =
                    [rig.nodded(look), rig.turned(look)].map(|share| share.clamp(-FULL, FULL));
                SLIDE * (across * turn - nod)
            };
            up * face * (crown - p).normalize_or_zero()
        })
    }

    /// Gloss is brighter on the side of the head that turns to the viewer, and
    /// glints where a strand swings.
    fn shine(&self, sheet: &Layer, ride: &Ride<'a>, points: &[DVec2]) -> Vec<Fade<'a>> {
        // One sheet for all of the hair has no near side.
        let rig = self.rig;
        let most = 1.0 / sheet.opacity;
        let side = self.side(sheet);
        let ends = [HEAD_YAW.min, 0.0, HEAD_YAW.max];
        let mut fades = vec![Fade::new([Axis::new(&HEAD_YAW, ends)], move |v| {
            let turn = rig.turned(rig.look(&[v[0], 0.0])).clamp(-1.0, 1.0);
            let near = -side * turn;
            let end = if near > 0.0 {
                hair_gloss::NEAR.min(most)
            } else {
                hair_gloss::FAR
            };
            1.0 + near.abs() * (end - 1.0)
        })];
        let mut strands = BTreeMap::<&str, (&Strand, f64)>::new();
        for (layer, share) in ride.shares(points) {
            if let Some(strand) = rig.strand_of(layer) {
                strands.entry(&strand.name).or_insert((strand, 0.0)).1 += share;
            }
        }
        for (strand, share) in strands.into_values().filter(|&(_, share)| share > CARRIES) {
            let bend = strand.swing.as_ref().map(|swing| swing.bend_param(0));
            fades.extend(bend.map(|bend| {
                let ends = [bend.min, 0.0, bend.max];
                let glint = (1.0 + share * (hair_gloss::GLINT - 1.0)).min(most) - 1.0;
                Fade::new([Axis::new(&bend, ends)], move |v| {
                    1.0 + glint * (v[0] / bend.max).abs()
                })
            }));
        }
        fades
    }

    /// Which half of the head `gloss` lies on, from -1 on the viewer's left to
    /// 1. It is close to 0 for a sheet over both.
    fn side(&self, gloss: &Layer) -> f64 {
        let (mut sum, mut all) = (0.0, 0.0);
        for (y, x, &alpha) in gloss.alpha.cells() {
            let across = self.a.roll.to_aligned(gloss.centre(y, x)).x - self.a.axis;
            sum += f64::from(alpha) * across;
            all += f64::from(alpha);
        }
        (sum / all.max(1e-6) / (0.2 * self.a.face.w())).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::super::tests::{Posed, character, solid};
    use super::super::{Given, Tuning, document};
    use super::*;
    use crate::grid::{Grid, Rgb8, Rgba8, Window};
    use crate::layers::Blend;
    use crate::ops::color::srgb_u8;
    use crate::rig::frame::measure;
    use crate::rig::layers::Stack;
    use crate::rig::rest_view::RestView;

    /// The fixture with a fringe of three locks down to the brows and gloss
    /// across them.
    fn glossy() -> Stack {
        let mut layers = character().layers;
        layers.retain(|layer| layer.tag != "front hair");
        layers.insert(0, solid("ears-r", [94.0, 90.0, 10.0, 20.0]));
        let fringe = Rgba8::from_fn(65, 120, |y, x| {
            let edge = [40, 80].iter().any(|&gap| x.abs_diff(gap) < 1 + y / 16);
            // The gloss comes to a point on each strand.
            let aside = (x % 8).abs_diff(4);
            let glossy = (22 + aside..38 - 2 * aside).contains(&y);
            match y {
                46.. if edge => [0; 4],
                _ if edge || aside == 4 => [70, 45, 35, 255],
                _ if glossy => [215, 180, 160, 255],
                _ => [120, 80, 60, 255],
            }
        });
        layers.push(Layer::new("front hair", [90.0, 20.0, 120.0, 65.0], fringe));
        Stack::new(character().world, layers)
    }

    /// `stack` at rest, with `left` of its light at each pixel.
    fn drawn(stack: &Stack, left: impl Fn(usize, usize) -> f64) -> Rgb8 {
        let [w, h] = stack.world.to_array().map(|side| side as usize);
        let all = Grid::new(h, w, [255; 3]);
        let whole = Window {
            y0: 0,
            y1: h,
            x0: 0,
            x1: w,
        };
        let laid = RestView::of(stack, &all, whole).laid;
        laid.like(|(y, x)| laid[(y, x)].map(|v| srgb_u8(f64::from(v) * left(y, x))))
    }

    /// The shade of the fringe, a line that leaves it and the shade of a nose.
    fn shades(y: usize, x: usize) -> f64 {
        match (y, x) {
            (85..91, 112..188) => 0.7,
            (91..125, 180..182) => 0.2,
            (100..118, 140..147) => 0.7,
            _ => 1.0,
        }
    }

    fn rigged(stack: &Stack, left_out: &[Step]) -> Rig {
        let picture = drawn(stack, shades);
        let mut given = Given {
            picture: Some(&picture),
            ..Given::default()
        };
        left_out.iter().for_each(|&step| given.left_out.add(step));
        let anchors = measure(stack).unwrap();
        Rig::measured(stack, anchors, Tuning::default(), &given).unwrap()
    }

    fn sheets(rig: &Rig) -> Vec<&str> {
        let sheets = rig.pieces().iter();
        let sheets = sheets.filter(|piece| piece.tag == HAIR_SHADOW || hair_gloss::is(piece));
        sheets.map(|piece| piece.name.as_str()).collect()
    }

    /// The middle lock, which shows at `(150, y)`.
    fn lock(rig: &Rig, y: f64) -> &Layer {
        let shows =
            |piece: &&Layer| piece.tag == "front hair" && piece.sample(dvec2(150.0, y)) > 0.5;
        rig.pieces().iter().rfind(shows).unwrap()
    }

    /// How far `param` takes the pixel at `(150, y)` of each part.
    fn moved<const N: usize>(
        rig: &Posed,
        parts: [(&str, f64); N],
        param: &str,
        value: f64,
    ) -> [DVec2; N] {
        parts.map(|(part, y)| {
            let at = dvec2(150.0, y);
            rig.place(&[(param, value)], part, at) - at
        })
    }

    #[test]
    fn sheets_put_back_the_shade_and_the_gloss_and_nothing_else() {
        let stack = glossy();
        // The lash of the shut eye does not show at rest.
        let rig = rigged(&stack, &[Step::ShutLash]);
        let names = [
            "hair-shadow-face",
            "front-hair-gloss-l",
            "front-hair-gloss-r",
        ];
        assert_eq!(sheets(&rig), names);
        let at_rest = drawn(&rig.stack, |_, _| 1.0);
        let [plain, shaded] = [drawn(&stack, |_, _| 1.0), drawn(&stack, shades)];
        let off = |of: &Rgb8, [y0, y1, x0, x1]: [usize; 4]| {
            let mut most = 0;
            for at in (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y, x))) {
                let levels = at_rest[at].iter().zip(of[at]);
                most = levels.map(|(a, b)| a.abs_diff(b)).fold(most, u8::max);
            }
            most
        };
        let shade = off(&shaded, [86, 90, 140, 160]);
        let [line, nose] = [[94, 124, 178, 184], [99, 119, 138, 149]].map(|at| off(&plain, at));
        let gloss = off(&plain, [30, 60, 95, 205]);
        assert!(
            shade <= 3 && line <= 1 && nose <= 1 && gloss <= 2,
            "{shade} {line} {nose} {gloss}"
        );
        // Without its sheets the hair has less gloss.
        let mut stack = rig.stack;
        stack.layers.retain(|layer| !hair_gloss::is(layer));
        let dull = drawn(&stack, |_, _| 1.0)[(49, 150)][0];
        assert!(dull < plain[(49, 150)][0] - 60, "{dull}");

        let rig = rigged(&glossy(), &[Step::HairShadow, Step::HairGloss]);
        assert!(sheets(&rig).is_empty());
        assert_eq!(drawn(&rig.stack, |_, _| 1.0)[(49, 150)], plain[(49, 150)]);
    }

    #[test]
    fn gloss_goes_right_up_to_a_gap_but_light_stays_at_the_outline_of_the_head() {
        // What a row of the hair loses with its gloss, beside a gap that shows
        // the face and at the side of the fringe.
        let lost = |stack: Stack| {
            let mut stack = Stack::new(stack.world, stack.layers);
            let fringe = stack.position("front hair").unwrap();
            let mut image = stack.layers[fringe].image.clone();
            for at in (26..46).flat_map(|y| (78..83).map(move |x| (y, x))) {
                image[at] = [0; 4];
            }
            stack.layers[fringe].repaint(image);
            let mut rig = rigged(&stack, &[Step::HairShadow]);
            rig.stack.layers.retain(|layer| !hair_gloss::is(layer));
            let [whole, dull] = [&stack, &rig.stack].map(|stack| drawn(stack, |_, _| 1.0));
            [174, 92].map(|x| whole[(49, x)][0] - dull[(49, x)][0])
        };
        let mut wide = glossy();
        let behind = wide.position("back hair").unwrap();
        wide.layers[behind] = solid("back hair", [60.0, 20.0, 180.0, 160.0]);
        let mut bare = glossy();
        bare.layers.remove(behind);
        let ([gap, side], [_, outline]) = (lost(wide), lost(bare));
        assert!(
            gap > 60 && side > 60 && outline < 6,
            "{gap} {side} {outline}"
        );
    }

    #[test]
    fn shade_goes_with_the_lock_that_casts_it() {
        let rig = rigged(&glossy(), &[]);
        let lock = lock(&rig, 83.5);
        let swing = rig.strand_of(lock).unwrap().swing.as_ref();
        let bend = swing.unwrap().bend_param(0);
        let posed = Posed::of(&rig);
        for (param, value) in [
            ("head_yaw", 30.0),
            ("head_yaw", -30.0),
            (&bend.id, bend.max),
        ] {
            let spots = [
                ("hair-shadow-face", 87.5),
                (&lock.name, 83.5),
                ("face", 87.5),
            ];
            let [shade, hair, face] = moved(&posed, spots, param, value);
            let (off, slid) = (shade.distance(hair), shade.distance(face));
            assert!(
                off < 0.3 * slid && slid > 1.0,
                "{param} {value} {off} {slid}"
            );
        }
    }

    #[test]
    fn hair_that_a_caller_holds_keeps_its_shade_with_it() {
        let mut rig = rigged(&glossy(), &[]);
        let (lock, bend) = {
            let lock = lock(&rig, 83.5);
            let swing = rig.strand_of(lock).unwrap().swing.as_ref();
            (lock.name.clone(), swing.unwrap().bend_param(0))
        };
        let swung = |rig: &Rig| {
            let spots = [("hair-shadow-face", 87.5), (&*lock, 83.5)];
            moved(&Posed::of(rig), spots, &bend.id, bend.max)
        };
        let free = swung(&rig);
        rig.hold_hair("front hair", |_| 0.5);
        for (held, free) in swung(&rig).into_iter().zip(free) {
            assert!(free.length() > 1.0, "{free}");
            assert!(held.distance(0.5 * free) < 0.05, "{held} {free}");
        }
    }

    #[test]
    fn gloss_slides_against_a_nod_and_shines_on_the_near_side() {
        let rig = rigged(&glossy(), &[]);
        let posed = Posed::of(&rig);
        for (nod, down) in [(-30.0, -1.0), (30.0, 1.0)] {
            let spots = [("front-hair-gloss-l", 49.0), (&lock(&rig, 49.0).name, 49.0)];
            let [gloss, hair] = moved(&posed, spots, "head_pitch", nod);
            let slid = down * (gloss - hair).y;
            assert!((3.0..9.0).contains(&slid), "{nod} {slid}");
        }
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let mut puppet = Puppet::new(&model);
        let mut shines = |turn: f32| {
            puppet.set_param_value(&ParamId::new("head_yaw").unwrap(), turn);
            puppet.tick(&model, 1.0 / 60.0);
            ["r", "l"].map(|side| {
                let gloss = NodeId::new(format!("front-hair-gloss-{side}")).unwrap();
                puppet.opacity(puppet.node_idx(&gloss).unwrap()).unwrap()
            })
        };
        let (left, front, right) = (shines(-30.0), shines(0.0), shines(30.0));
        assert!(
            left[0] < front[0] && front[0] < right[0],
            "{left:?} {right:?}"
        );
        assert!(
            left[1] > front[1] && front[1] > right[1],
            "{left:?} {right:?}"
        );
    }

    #[test]
    fn given_sheets_stand_in_for_what_would_be_found() {
        let mut stack = glossy();
        let at = stack.position("nose").unwrap();
        let mut shade = solid("hair-shadow", [95.0, 60.0, 110.0, 32.0]);
        (shade.blend, shade.masks) = (Blend::Multiply, vec!["face".to_owned()]);
        stack.layers.insert(at, shade);
        let gloss = [110.0, 46.0, 80.0, 6.0];
        stack.layers.push(solid("front-hair-gloss", gloss));
        let stack = Stack::new(stack.world, stack.layers);
        let rig = rigged(&stack, &[]);
        assert_eq!(sheets(&rig), ["hair-shadow", "front-hair-gloss"]);
        let posed = Posed::of(&rig);
        let spots = [("hair-shadow", 87.5), (&lock(&rig, 83.5).name, 83.5)];
        let [shade, hair] = moved(&posed, spots, "head_yaw", 30.0);
        assert!(shade.distance(hair) < 1.0, "{shade} {hair}");
        let spots = [("front-hair-gloss", 49.0), (&lock(&rig, 49.0).name, 49.0)];
        let [gloss, hair] = moved(&posed, spots, "head_pitch", -30.0);
        assert!((gloss - hair).y < -3.0, "{gloss} {hair}");
    }

    #[test]
    fn hair_behind_the_clothes_stays_there_as_the_head_tilts() {
        // The clothes begin at 180. Short hair can end just past their edge.
        for end in [183.0, 250.0] {
            let mut layers = character().layers;
            layers.retain(|layer| layer.tag != "back hair");
            layers.insert(0, solid("back hair", [85.0, 20.0, 130.0, end - 20.0]));
            layers.push(solid("headwear", [130.0, 15.0, 40.0, 20.0]));
            let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
            let posed = Posed::of(&rig);
            for tilt in [-30.0, 30.0] {
                let pose = [("head_roll", tilt)];
                let nose = dvec2(150.0, 100.0);
                let most = 0.35 * posed.place(&pose, "face", nose).distance(nose);
                let hair = |at| {
                    let shows = |piece: &&Layer| piece.tag == "back hair" && piece.sample(at) > 0.5;
                    let piece = rig.pieces().iter().rfind(shows).unwrap();
                    posed.place(&pose, &piece.name, at)
                };
                for (x, y) in [(110.0, 181.0), (150.0, 215.0), (190.0, 240.0)] {
                    let at = dvec2(x, f64::min(y, end - 2.0));
                    assert!(hair(at).distance(at) < most, "{end} {tilt} {at}");
                }
                for (x, y) in [(110.0, 60.0), (150.0, 75.0), (190.0, 90.0)] {
                    let at = dvec2(x, y);
                    let head = posed.place(&pose, "face", at);
                    assert!(hair(at).distance(head) < 0.1, "{end} {tilt} {at}");
                }
            }
        }
    }

    #[test]
    fn hanging_hair_bends_smoothly_as_the_head_tilts() {
        // Beside the body, which would hold it back.
        let locks = Rgba8::from_fn(600, 176, |y, x| match (y, x) {
            (..40, _) | (_, ..18 | 158..) => [120, 80, 60, 255],
            _ => [0; 4],
        });
        for tag in ["front hair", "back hair"] {
            let mut layers = character().layers;
            layers.retain(|layer| HairPiece::of(layer).is_none());
            let at = if tag == "back hair" { 0 } else { layers.len() };
            let place = [62.0, 20.0, 176.0, 600.0];
            layers.insert(at, Layer::new(tag, place, locks.clone()));
            let stack = Stack::new(dvec2(300.0, 650.0), layers);
            let rig = rigged(&stack, &[Step::HairStrands]);
            let posed = Posed::of(&rig);
            let hair = rig.pieces().iter().filter(|piece| piece.tag == tag);
            let hair: Vec<_> = hair.map(|piece| &*piece.name).collect();
            assert!(!hair.is_empty());
            for (part, tilt) in hair.iter().flat_map(|part| [(part, -30.0), (part, 30.0)]) {
                let pose = [("head_roll", tilt)];
                let [rest, tilted] = [&[][..], &pose].map(|pose| posed.shape(part, pose).1);
                let off = |(&p, q): (&DVec2, DVec2)| q.distance(rig.tilted(p, tilt / 30.0));
                let most = rest.iter().zip(tilted).map(off).fold(0.0, f64::max);
                assert!(most < 0.004 * rig.anchors.face.h(), "{part} {tilt} {most}");
            }
        }
    }

    #[test]
    fn a_shrug_takes_along_only_the_hair_that_lies_on_the_body() {
        let lying = dvec2(93.0, 215.0);
        let shows = |piece: &&Layer| piece.tag == "front hair" && piece.sample(lying) > 0.5;
        for (rig, long) in [
            (tucked(), true),
            (Rig::new(&character(), None).unwrap(), false),
        ] {
            let posed = Posed::of(&rig);
            let lock = rig.pieces().iter().rfind(shows).map(|piece| &piece.name);
            assert_eq!(lock.is_some(), long);
            let hair = rig.pieces().iter().filter(|_| !long);
            let hair = hair.filter(|piece| HairPiece::of(piece).is_some());
            let still: Vec<_> = ["face", "nose", "mouth-contact-stroke"]
                .into_iter()
                .chain(hair.map(|piece| &*piece.name))
                .collect();
            assert!(long || still.len() > 3);
            for (lift, up) in [(1.0, 6.0), (-1.0, -3.0)] {
                let pose = [("shoulder_left_lift", lift), ("shoulder_right_lift", lift)];
                for part in &still {
                    let [rest, lifted] = [&[][..], &pose].map(|pose| posed.shape(part, pose).1);
                    let most = rest.iter().zip(lifted).map(|(p, q)| p.distance(q));
                    let most = most.fold(0.0, f64::max);
                    assert!(most < 1e-3, "{part} moves by {most} at {lift}");
                }
                if let Some(lock) = lock {
                    let rose = |part: &str, at: DVec2| (at.y - posed.place(&pose, part, at).y) / up;
                    assert!(rose(lock, dvec2(93.0, 85.0)).abs() < 0.01);
                    let along = |at| rose(lock, at) / rose("torso", at);
                    // It slides on the body, more so farther down.
                    let [edge, low] = [dvec2(93.0, 184.0), lying].map(along);
                    assert!((0.6..1.0).contains(&edge), "{lift}: {edge}");
                    assert!((0.3..edge).contains(&low), "{lift}: {low}");
                    // Hair may be painted no farther than to the edge of the
                    // clothes that hide it, so it must not stay behind a drop.
                    let hidden = dvec2(183.0, 200.0);
                    let hides =
                        |piece: &&Layer| piece.tag == "back hair" && piece.sample(hidden) > 0.5;
                    let behind = &rig.pieces().iter().find(hides).unwrap().name;
                    let along = rose(behind, hidden) / rose("torso", hidden);
                    let range = if lift < 0.0 { 0.8..1.05 } else { -0.01..0.01 };
                    assert!(range.contains(&along), "{lift}: {along}");
                    let aside = posed.place(&pose, behind, hidden).x - hidden.x;
                    let body = posed.place(&pose, "torso", hidden).x - hidden.x;
                    assert!(aside.abs() < body.abs() + 0.1, "{lift}: {aside}");
                }
            }
        }
    }

    #[test]
    fn the_body_slides_up_under_hair_that_hangs_far_down() {
        let rig = tucked_to(330.0);
        let posed = Posed::of(&rig);
        let lock = {
            let shows = |piece: &&Layer| {
                piece.tag == "front hair" && piece.sample(dvec2(93.0, 300.0)) > 0.5
            };
            &*rig.pieces().iter().rfind(shows).unwrap().name
        };
        for lift in [1.0, -1.0] {
            let pose = [("shoulder_left_lift", lift), ("shoulder_right_lift", lift)];
            let moved = |part: &str, at: DVec2| posed.place(&pose, part, at) - at;
            let body = moved("torso", dvec2(93.0, 184.0));
            assert!(body.y.abs() > 3.0, "{body}");
            for y in [85.0, 120.0, 184.0, 250.0, 320.0] {
                let strays = moved(lock, dvec2(93.0, y)).y;
                assert!(strays.abs() < 0.2, "{lift} {y}: {strays}");
            }
            // It still covers what it covered of clothes that lean in.
            let aside = moved(lock, dvec2(93.0, 184.0)).x;
            assert!(
                (aside - body.x).abs() < 0.4 * body.x.abs() + 0.05,
                "{aside}"
            );
        }
    }

    fn tucked() -> Rig {
        tucked_to(230.0)
    }

    /// A lock hangs before the clothes down to `end`, with no line between it and
    /// the hair that goes behind them.
    fn tucked_to(end: f64) -> Rig {
        let lock = Rgba8::from_fn(end as usize - 20, 130, |y, x| match (y, x) {
            (..40, _) | (_, ..16) => [120, 80, 60, 255],
            _ => [0; 4],
        });
        let hair = Rgba8::new(210, 130, [120, 80, 60, 255]);
        let mut layers = character().layers;
        layers.retain(|layer| layer.tag != "back hair" && layer.tag != "front hair");
        layers.insert(0, Layer::new("back hair", [85.0, 20.0, 130.0, 210.0], hair));
        layers.insert(1, solid("back-hair-gloss", [180.0, 160.0, 30.0, 12.0]));
        let place = [85.0, 20.0, 130.0, end - 20.0];
        layers.push(Layer::new("front hair", place, lock));
        Rig::new(&Stack::new(character().world, layers), None).unwrap()
    }

    #[test]
    fn hair_that_is_gone_holds_no_other_hair() {
        let rig = tucked();
        let lock_without = |gone: fn(&Layer) -> bool| {
            let mut rig = rig.clone();
            rig.edit_pieces(|pieces| pieces.retain(|piece| !gone(piece)));
            let at = dvec2(100.0, 170.0);
            Posed::of(&rig).place(&[("head_roll", 30.0)], "front hair strand 1", at)
        };
        let held = lock_without(|_| false);
        let alone = lock_without(|piece| piece.tag == "back hair");
        let parted = lock_without(|piece| piece.name == "back hair strand 1");
        let far = [held, parted].map(|at| at.distance(alone));
        assert!(far[0] > 5.0 && far[1] < 0.5, "{far:?}");
    }

    #[test]
    fn what_touches_or_lies_on_held_hair_is_held_with_it() {
        let rig = tucked();
        let posed = Posed::of(&rig);
        let piece = |tag: &str, at| {
            let shows = |piece: &&Layer| piece.tag == tag && piece.sample(at) > 0.5;
            &*rig.pieces().iter().rfind(shows).unwrap().name
        };
        for tilt in [-30.0, 30.0] {
            let pose = [("head_roll", tilt)];
            let moved = |tag, at| posed.place(&pose, piece(tag, at), at) - at;
            for (tag, x, y) in [
                ("front hair", 100.0, 150.0),
                ("front hair", 100.0, 170.0),
                ("back-hair-gloss", 195.0, 166.0),
            ] {
                let at = dvec2(x, y);
                let (own, behind) = (moved(tag, at), moved("back hair", at));
                let free = (rig.tilted(at, tilt / 30.0) - at).length();
                let (apart, held) = (own.distance(behind), behind.length());
                assert!(
                    apart < 0.23 * free && held < 0.7 * free,
                    "{tag} {tilt} {at} {apart} {held} {free}"
                );
            }
        }
    }
}
