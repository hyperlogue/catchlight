//! The hair, and the tilts its strands swing with.

use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::turn::mixed;
use super::{BODY_ROLL, Builder, HEAD_ROLL};
use crate::ops::math::smoothstep;
use crate::ops::par;
use crate::rig::body::{Lean, Role};
use crate::rig::frame::Anchors;
use crate::rig::layers::{HairPiece, Layer};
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
        let has = |piece| layers.iter().any(|(_, own)| *own == piece);
        let rear = if !has(HairPiece::Back) && has(HairPiece::Ponytail) {
            HairPiece::Ponytail
        } else {
            HairPiece::Back
        };
        let front = layers
            .iter()
            .filter(|(layer, piece)| *piece == HairPiece::Front && !layer.tag.contains("shadow"));
        let front: Vec<_> = front.map(|(layer, _)| *layer).collect();
        let gap = cheek_locks(&front, self.a);
        let tilts = self.tilts(Role::Head);
        par::map(&layers, |&(layer, piece)| {
            let strands = &mut self.rig.strands.iter();
            let strand = strands.find(|strand| strand.parts.contains(&layer.name));
            let fill = layer.name == hair::FILL;
            let touch = self.rig.touch.as_ref();
            let follow = |piece| {
                let gap = gap.filter(|_| piece == HairPiece::Front);
                self.hair_follow(piece, move |p| {
                    gap.map_or(0.0, |(from, to)| smoothstep((p.y - from) / (to - from)))
                })
            };
            let (fore, rear) = if piece.front() {
                (piece, rear)
            } else {
                (HairPiece::Front, piece)
            };
            let behind = fill || strand.is_some_and(|strand| strand.ends != [0.0; 2]);
            let uncut = strand.is_none() && !fill && !piece.front();
            let mut turn = match touch.filter(|_| behind || uncut) {
                Some(touch) => {
                    let (touch, strand) = (Arc::clone(touch), strand.cloned());
                    mixed(follow(fore), follow(rear), move |p| {
                        if uncut {
                            1.0 - touch.fore(p)
                        } else {
                            touch.rear(strand.as_ref(), p)
                        }
                    })
                }
                None => follow(if strand.is_some() { fore } else { piece }),
            };
            if let Some(map) = self.rig.hair_depth.get(layer.source()) {
                turn = self.at_depth(map, turn);
            }
            let hangs_behind = strand.is_some_and(|strand| strand.ends[0] == 1.0);
            if piece.front() && !fill && !hangs_behind {
                turn = self.on_cheek(turn);
                if let Some(map) = self.rig.hair_sway.get(layer.source()) {
                    turn = self.on_scalp(map, turn);
                }
            }
            let cells = layer.place[2].max(layer.place[3]) / (HAIR_CELL * self.a.face.w());
            let mesh = strand.and_then(|strand| strand.mesh(layer));
            let mesh = mesh.unwrap_or_else(|| painted_grid(layer, cells.ceil().max(1.0) as usize));
            let sway = |layer: &str| {
                let held = self.rig.hair_sway.get(layer);
                held.map(|map| Arc::new(|p| map.share(p)) as hair::Share<'a>)
            };
            let hangs = fill || strand.is_some_and(|strand| strand.swing.is_some());
            let swings = touch.filter(|_| hangs).map_or_else(Vec::new, |touch| {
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

// Some front hair sheets include isolated sideburns under the ears.
// Look for a clear gap across all of the front hair.
fn cheek_locks(layers: &[&Layer], a: &Anchors) -> Option<(f64, f64)> {
    let rows = |layer: &Layer| {
        let painted = layer.alpha.map(|&alpha| alpha >= 0.5).any_row();
        let rows = (0..painted.len()).filter(|&y| painted[y]);
        let height = |y: usize| layer.to_canvas(dvec2(0.0, y as f64 + 0.5)).y;
        rows.map(height).collect::<Vec<_>>()
    };
    let mut rows: Vec<f64> = layers.iter().flat_map(|layer| rows(layer)).collect();
    rows.sort_by(f64::total_cmp);
    let wide = (0.06 * a.ry).max(1.0);
    let end = rows.windows(2).rposition(|row| row[1] - row[0] > wide)?;
    let (from, to) = (rows[end], rows[end + 1]);
    let on_cheek = |p: DVec2| {
        let p = a.roll.to_aligned(p);
        let side = (p.x - a.axis).abs() / a.rx;
        (a.eye_y..a.chin_y).contains(&p.y) && (0.4..1.2).contains(&side)
    };
    let below = layers.iter().flat_map(|layer| layer.solid_points(0.5));
    below
        .filter(|p| p.y > f64::midpoint(from, to))
        .all(on_cheek)
        .then_some((from, to))
}
