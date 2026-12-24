//! The hair, the tilts its strands swing with, and the shade that goes with it.

use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::{BODY_ROLL, Builder, HEAD_ROLL, Rig};
use crate::ops::par;
use crate::rig::body::{Lean, Role};
use crate::rig::hair::Strand;
use crate::rig::hair_ride::{self, Ride};
use crate::rig::layers::{HairPiece, Layer};
use crate::rig::parts::painted_grid;
use crate::rig::tree::{Deform, Part};
use crate::rig::{fields, hair, hair_backing, hair_shadow};
use crate::step::Step;

/// The cells of a mesh over still hair, in face widths.
const HAIR_CELL: f64 = 0.13;

type Tilts<'a> = [hair::Tilt<'a>; 2];

impl Rig {
    /// Whether `layer` is shade that goes with the hair beside it.
    fn rides(&self, layer: &Layer) -> bool {
        layer.tag == hair_shadow::TAG && !self.left_out.has(Step::HairShadow)
    }

    fn strand_of(&self, layer: &Layer) -> Option<&Strand> {
        let mut strands = self.strands.iter();
        strands.find(|strand| strand.parts.contains(&layer.name))
    }
}

impl<'a> Builder<'a> {
    /// Each layer of hair, which turns with the head, and the strands, which
    /// also swing.
    pub(super) fn hair(&mut self) -> Vec<Part<'a>> {
        let layers = self.stack.layers.iter();
        let layers = layers.filter(|layer| HairPiece::of(layer).is_some());
        let layers: Vec<_> = layers.filter(|layer| !self.rig.rides(layer)).collect();
        self.claimed.extend(layers.iter().map(|layer| &*layer.name));
        let tilts = self.tilts(Role::Head);
        par::map(&layers, |&layer| {
            let cells = layer.place[2].max(layer.place[3]) / (HAIR_CELL * self.a.face.w());
            let strand = self.rig.strand_of(layer);
            let mesh = strand.and_then(|strand| strand.mesh(layer));
            let mesh = mesh.unwrap_or_else(|| painted_grid(layer, cells.ceil().max(1.0) as usize));
            let mut deforms = vec![self.turn_of(layer).1];
            deforms.extend(self.swings_of(layer, &tilts, &mesh.verts));
            Part {
                deforms,
                ..Part::new(layer, mesh)
            }
        })
    }

    /// How a layer of hair turns with the head, and a name for all the hair that
    /// turns the same way.
    fn turn_of(&self, layer: &'a Layer) -> (&'a str, Deform<'a>) {
        let piece = HairPiece::of(layer).unwrap_or(HairPiece::Front);
        let strand = self.rig.strand_of(layer);
        let fill = layer.name == hair::FILL;
        let touch = self.rig.touch.as_ref();
        let hangs = strand.is_some_and(|strand| strand.ends != [0.0; 2]);
        let behind = move |p| match touch {
            Some(touch) if fill || hangs => touch.rear(strand, p),
            Some(touch) if strand.is_none() && !piece.front() => 1.0 - touch.fore(p),
            _ if strand.is_none() && !piece.front() => 1.0,
            _ => 0.0,
        };
        let depth = self.rig.hair_depth.get(layer.source());
        // Hair in front that hangs behind the head has no skin under it.
        let fore = piece.front() && !fill && strand.is_none_or(|s| s.ends[0] < 1.0);
        let held = self.rig.hair_sway.get(layer.source()).filter(|_| fore);
        let alike = if piece.front() && !fill && !hangs {
            layer.source()
        } else {
            &layer.name
        };
        (alike, self.hair_turn(piece, behind, depth, held))
    }

    /// How places on a layer of hair swing.
    fn swings_of(&self, layer: &Layer, tilts: &Tilts<'a>, points: &[DVec2]) -> Vec<Deform<'a>> {
        let sway = |layer: &str| {
            let held = self.rig.hair_sway.get(layer);
            held.map(|map| Arc::new(|p| map.share(p)) as hair::Share<'a>)
        };
        let strand = self.rig.strand_of(layer);
        let free = layer.name == hair::FILL || strand.is_some_and(|s| s.swing.is_some());
        let touch = self.rig.touch.as_ref().filter(|_| free);
        let name = strand.map(|strand| strand.name.as_str());
        touch.map_or_else(Vec::new, |touch| touch.deforms(name, tilts, sway, points))
    }

    /// The shade that hair casts.
    pub(super) fn hair_light(&mut self) -> Vec<Part<'a>> {
        let sheets = self.stack.layers.iter();
        let sheets: Vec<_> = sheets.filter(|layer| self.rig.rides(layer)).collect();
        self.claimed.extend(sheets.iter().map(|layer| &*layer.name));
        let tilts = self.tilts(Role::Head);
        par::map(&sheets, |&sheet| self.riding(sheet, &tilts))
    }

    /// A sheet that goes with the hair over it.
    fn riding(&self, sheet: &'a Layer, tilts: &Tilts<'a>) -> Part<'a> {
        let over = |layer: &&Layer| layer.rank > sheet.rank && !self.rig.rides(layer);
        let hair = self.stack.layers.iter().filter(over);
        let hair: Vec<_> = hair
            .filter(|layer| HairPiece::of(layer).is_some())
            .collect();
        let face = self.a.face.w();
        let ride = Arc::new(Ride::of(&hair, sheet, face));
        let mesh = hair_ride::mesh(sheet, face);
        let swings = |layer, points: &[DVec2]| self.swings_of(layer, tilts, points);
        Part {
            deforms: ride.deforms(&mesh.verts, |layer| self.turn_of(layer), swings),
            ..Part::new(sheet, mesh)
        }
    }

    /// How the head tilts by itself, and `role` with the body.
    pub(super) fn tilts(&self, role: Role<'a>) -> Tilts<'a> {
        let (rig, tuning) = (self.rig, self.tuning);
        let head = self.head_roll();
        let lean = Lean {
            roll: tuning.body_roll_degrees,
            ..Lean::default()
        };
        [
            hair::Tilt {
                param: HEAD_ROLL,
                pose: Arc::new(move |p| head(p, 1.0)),
            },
            hair::Tilt {
                param: BODY_ROLL,
                pose: Arc::new(move |p| rig.body.posed(&[p], lean, role)[0]),
            },
        ]
    }

    /// Where a tilt by `share` of the largest takes each place of the head
    /// and the hair that hangs from it.
    pub(super) fn head_roll(&self) -> impl Fn(DVec2, f64) -> DVec2 + Send + Sync + 'a + use<'a> {
        let (a, tuning, chin) = (self.a, self.tuning, self.rig.chin());
        let pivot = self
            .rig
            .neck_bend()
            .map_or(chin, |(top, root)| dvec2(chin.x, f64::midpoint(top, root)));
        let rests = hair_backing::rests_on_body(self.stack, a);
        let reach = if rests { 0.6 } else { 1.3 } * a.face.h();
        let hold = tuning.hair_roll_hold / 100.0;
        move |p, share| {
            let degrees = share * tuning.roll_degrees;
            fields::head_roll(p, pivot, chin.y, reach, degrees, hold)
        }
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId};

    use super::super::tests::{character, solid};
    use super::super::{Given, Tuning, document};
    use super::*;
    use crate::grid::{Grid, Rgb8, Rgba8, Window};
    use crate::layers::Blend;
    use crate::ops::color::srgb_u8;
    use crate::rig::frame::measure;
    use crate::rig::layers::Stack;
    use crate::rig::material::bind;
    use crate::rig::rest_view::RestView;
    use crate::rigmeasure::{geometry, mesh};

    /// The fixture with a fringe of three locks down to the brows.
    fn fringed() -> Stack {
        let mut layers = character().layers;
        layers.retain(|layer| layer.tag != "front hair");
        layers.insert(0, solid("ears-r", [94.0, 90.0, 10.0, 20.0]));
        let fringe = Rgba8::from_fn(65, 120, |y, x| {
            let edge = [40, 80].iter().any(|&gap| x.abs_diff(gap) < 1 + y / 16);
            match y {
                46.. if edge => [0; 4],
                _ if edge || x % 8 == 0 => [70, 45, 35, 255],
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
        let sheets = sheets.filter(|piece| piece.tag == "hair-shadow");
        sheets.map(|piece| piece.name.as_str()).collect()
    }

    /// The middle lock, which shows at `(150, y)`.
    fn lock(rig: &Rig, y: f64) -> &Layer {
        let shows =
            |piece: &&Layer| piece.tag == "front hair" && piece.sample(dvec2(150.0, y)) > 0.5;
        rig.pieces().iter().rfind(shows).unwrap()
    }

    /// How far `param` takes the pixel at `(150, y)` of each part, with y up.
    fn moved<const N: usize>(
        rig: &Rig,
        parts: [(&str, f64); N],
        param: &str,
        value: f64,
    ) -> [DVec2; N] {
        let model = Loaded::from_clm_file(&document(rig).unwrap()).unwrap();
        let param = ParamId::new(param).unwrap();
        parts.map(|(part, y)| {
            let id = NodeId::new(part.replace(' ', "-")).unwrap();
            let shape = |pose: &[_]| geometry(&model, pose, [&id]).unwrap().remove(&id).unwrap();
            let (rest, posed) = (shape(&[]), shape(&[(&param, value)]));
            let track = bind(
                &rest,
                &mesh(&model, &id).unwrap().tris,
                &[dvec2(0.0, 200.0 - y)],
            );
            track.evaluate(&posed)[0].unwrap() - track.evaluate(&rest)[0].unwrap()
        })
    }

    #[test]
    fn a_sheet_puts_back_the_shade_of_the_hair_and_nothing_else() {
        let stack = fringed();
        let rig = rigged(&stack, &[]);
        assert_eq!(sheets(&rig), ["hair-shadow-face"]);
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
        assert!(
            shade <= 3 && line <= 1 && nose <= 1,
            "{shade} {line} {nose}"
        );
        assert!(sheets(&rigged(&fringed(), &[Step::HairShadow])).is_empty());
    }

    #[test]
    fn shade_goes_with_the_lock_that_casts_it() {
        let rig = rigged(&fringed(), &[]);
        let lock = lock(&rig, 83.5);
        let swing = rig.strand_of(lock).unwrap().swing.as_ref();
        let bend = swing.unwrap().bend_param(0);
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
            let [shade, hair, face] = moved(&rig, spots, param, value);
            let (off, slid) = (shade.distance(hair), shade.distance(face));
            assert!(
                off < 0.3 * slid && slid > 1.0,
                "{param} {value} {off} {slid}"
            );
        }
    }

    #[test]
    fn a_given_sheet_stands_in_for_what_would_be_found() {
        let mut stack = fringed();
        let at = stack.position("nose").unwrap();
        let mut shade = solid("hair-shadow", [95.0, 60.0, 110.0, 32.0]);
        (shade.blend, shade.masks) = (Blend::Multiply, vec!["face".to_owned()]);
        stack.layers.insert(at, shade);
        let stack = Stack::new(stack.world, stack.layers);
        let rig = rigged(&stack, &[]);
        assert_eq!(sheets(&rig), ["hair-shadow"]);
        let spots = [("hair-shadow", 87.5), (&lock(&rig, 83.5).name, 83.5)];
        let [shade, hair] = moved(&rig, spots, "head_yaw", 30.0);
        assert!(shade.distance(hair) < 1.0, "{shade} {hair}");
    }
}
