use std::collections::BTreeMap;

use catchlight_core::NodeId;
use catchlight_core::formats::clm::{ClmFile, ClmNodeKind};
use glam::{DVec2, dvec2};

use super::build::Rig;
use super::hair_behind::Behind;
use super::layers::{HairPiece, Layer};
use super::tree::to_world;
use crate::grid::{Grid, Rgba8};
use crate::layers::Place;
use crate::ops::{filter, sample};

/// A hair sway map registered in drawing pixels. Each cell holds the
/// trust and the grey times the trust, so unpainted cells carry no grey.
#[derive(Debug, Clone)]
pub struct Map {
    field: Grid<[f64; 2]>,
    origin: DVec2,
    scale: DVec2,
}

impl Map {
    #[must_use]
    pub fn new(layer: &Layer, rgba: &Rgba8, radius: f64) -> Self {
        let [x, y, w, h] = layer.place;
        let cells = |span: f64| (span / radius * 32.).ceil().clamp(1., 512.) as usize;
        let (rows, cols) = (cells(h).min(rgba.h()), cells(w).min(rgba.w()));
        let mut sums = Grid::new(rows, cols, [0.; 3]);
        for (j, i, &[grey, _, _, alpha]) in rgba.cells() {
            let trust = f64::from(alpha) / 255.;
            let cell = &mut sums[(j * rows / rgba.h(), i * cols / rgba.w())];
            cell[0] += trust;
            cell[1] += f64::from(grey) / 255. * trust;
            cell[2] += 1.;
        }
        Self {
            field: sums.map(|v| [v[0] / v[2], v[1] / v[2]]),
            origin: dvec2(x, y),
            scale: dvec2(cols as f64 / w, rows as f64 / h),
        }
    }

    fn at(&self, p: DVec2) -> [f64; 2] {
        let cell = (p - self.origin) * self.scale;
        let size = dvec2(self.field.w() as f64, self.field.h() as f64);
        if cell.cmplt(DVec2::ZERO).any() || cell.cmpgt(size).any() {
            return [0.; 2];
        }
        let cell = cell - 0.5;
        sample::at_rgb(&self.field, cell.y, cell.x, filter::Edge::Nearest)
    }

    /// Trust and premultiplied grey over `place`, in the texture frame of
    /// a part drawn from that place: uv 0..1 spans the first to last texel.
    fn texture(&self, place: Place) -> Texture {
        let [x, y, w, h] = place;
        let cells = |span: f64, scale: f64| ((span * scale).ceil() as usize).clamp(2, 512);
        let (rows, cols) = (cells(h, self.scale.y), cells(w, self.scale.x));
        let last = dvec2(cols as f64 - 1., rows as f64 - 1.);
        let samples = Grid::from_fn(rows, cols, |j, i| {
            let uv = dvec2(i as f64, j as f64) / last;
            self.at(dvec2(x, y) + uv * dvec2(w, h))
        });
        let byte = |v: f64| (v.clamp(0., 1.) * 255.).round() as u8;
        Texture {
            trust: samples.map(|v| byte(v[0])),
            value: samples.map(|v| byte(v[1])),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub trust: Grid<u8>,
    /// The grey premultiplied by `trust`.
    pub value: Grid<u8>,
}

/// The hair sway maps a fit reads, keyed by model part.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Maps {
    parts: BTreeMap<NodeId, Texture>,
    /// The world height below which the back hair lies against the body.
    pub lies_below: Option<f64>,
    /// The front hair that hangs behind the head, on a canvas of this size.
    cut: (Vec<(HairPiece, Behind)>, DVec2),
}

impl Maps {
    /// Resample each map over its layer's final place for every part the
    /// export drew from that layer.
    #[must_use]
    pub fn resolve(maps: &BTreeMap<String, Map>, rig: &Rig, file: &ClmFile) -> Self {
        let (stack, a) = (&rig.stack, &rig.anchors);
        let world = |y| to_world(a.roll.to_canvas(dvec2(a.axis, y)), stack.world);
        let mut out = Self {
            lies_below: rig.hair_rest.map(|y| world(y).y),
            cut: (
                rig.cut_hair()
                    .into_iter()
                    .map(|(piece, cut)| (piece, cut.clone()))
                    .collect(),
                stack.world,
            ),
            ..Self::default()
        };
        for (name, map) in maps {
            let Some(layer) = stack.layers.iter().find(|layer| &layer.name == name) else {
                continue;
            };
            let texture = map.texture(layer.place);
            for node in &file.doc.nodes {
                if node.name == *name && matches!(node.kind, ClmNodeKind::Part(_)) {
                    out.parts.insert(node.id.clone(), texture.clone());
                }
            }
        }
        out
    }

    /// How much of its swing a piece's hair at a world point loses where the
    /// head cut it.
    #[must_use]
    pub fn still(&self, piece: HairPiece, p: DVec2) -> f64 {
        let (cut, canvas) = &self.cut;
        let p = dvec2(p.x + canvas.x / 2., canvas.y / 2. - p.y);
        let own = cut.iter().filter(|(own, _)| *own == piece);
        own.map(|(_, cut)| cut.still(p)).fold(0., f64::max)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    #[must_use]
    pub fn get(&self, part: &NodeId) -> Option<&Texture> {
        self.parts.get(part)
    }

    pub fn insert(&mut self, part: NodeId, texture: Texture) {
        self.parts.insert(part, texture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_follows_its_drawing_place_onto_a_recropped_layer() {
        let layer = Layer::new(
            "back hair",
            [100., 50., 40., 80.],
            Rgba8::new(80, 40, [0; 4]),
        );
        let ramp = Rgba8::from_fn(80, 40, |y, _| {
            let grey = (y * 255 / 79) as u8;
            [grey, grey, grey, if y < 70 { 255 } else { 0 }]
        });
        let map = Map::new(&layer, &ramp, 40.);
        let Texture { trust, value } = map.texture([100., 90., 40., 40.]);
        let (rows, cols) = trust.shape();
        assert_eq!(value.shape(), (rows, cols));
        assert_eq!(trust[(0, cols / 2)], 255);
        let middle = f64::from(value[(0, cols / 2)]);
        assert!((middle - 0.5 * 255.).abs() < 12., "{middle}");
        assert_eq!(trust[(rows - 1, cols / 2)], 0);
        let outside = map.texture([60., 0., 20., 20.]);
        assert!(outside.trust.data().iter().all(|&t| t == 0));
    }
}
