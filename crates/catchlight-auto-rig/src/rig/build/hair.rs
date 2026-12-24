//! The hair, and the tilts its strands swing with.

use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::{BODY_ROLL, Builder, HEAD_ROLL};
use crate::ops::par;
use crate::rig::body::{Lean, Role};
use crate::rig::layers::HairPiece;
use crate::rig::parts::painted_grid;
use crate::rig::tree::Part;
use crate::rig::{fields, hair, hair_backing};

/// The cells of a mesh over still hair, in face widths.
const HAIR_CELL: f64 = 0.13;

impl<'a> Builder<'a> {
    /// Each layer of hair, which turns with the head, and the strands, which
    /// also swing.
    pub(super) fn hair(&mut self) -> Vec<Part<'a>> {
        let layers = self.stack.layers.iter();
        let layers: Vec<_> = layers
            .filter_map(|layer| Some((layer, HairPiece::of(layer)?)))
            .collect();
        for (layer, _) in &layers {
            self.claimed.insert(&layer.name);
        }
        let tilts = self.tilts(Role::Head);
        par::map(&layers, |&(layer, piece)| {
            let strands = &mut self.rig.strands.iter();
            let strand = strands.find(|strand| strand.parts.contains(&layer.name));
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
            let turn = self.hair_turn(piece, behind, depth, held);
            let cells = layer.place[2].max(layer.place[3]) / (HAIR_CELL * self.a.face.w());
            let mesh = strand.and_then(|strand| strand.mesh(layer));
            let mesh = mesh.unwrap_or_else(|| painted_grid(layer, cells.ceil().max(1.0) as usize));
            let sway = |layer: &str| {
                let held = self.rig.hair_sway.get(layer);
                held.map(|map| Arc::new(|p| map.share(p)) as hair::Share<'a>)
            };
            let free = fill || strand.is_some_and(|strand| strand.swing.is_some());
            let swings = touch.filter(|_| free).map_or_else(Vec::new, |touch| {
                let name = strand.map(|strand| strand.name.as_str());
                touch.deforms(name, &tilts, sway, &mesh.verts)
            });
            let mut part = Part::new(layer, mesh);
            part.deforms.push(turn);
            part.deforms.extend(swings);
            part
        })
    }

    /// How the head tilts by itself, and `role` with the body.
    pub(super) fn tilts(&self, role: Role<'a>) -> [hair::Tilt<'a>; 2] {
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
