use std::collections::BTreeMap;

use super::frame::SIDES;
use super::layers::{Layer, Rect, SOLID, Stack, cut_layer};
use crate::garmentshadow;
use crate::grid::Grid;
use crate::layers::Place;
use crate::ops::math::{convolve_valid, interp, linspace, median, quantile, smoothstep};
use crate::tags;

pub(super) fn swing_distance(y: f64, root: Rect) -> f64 {
    let reach = (y - root.y0).max(0.0);
    0.075 * reach * smoothstep(reach / (0.2 * root.h()).max(1.0))
}

#[derive(Clone, Copy)]
pub(super) struct Stance {
    travel: [f64; 2],
    clearance: f64,
}

impl Stance {
    pub(super) fn measure(stack: &Stack, roots: [Rect; 2]) -> Option<Self> {
        let (kind, [left, right]) =
            ["footwear", "trouser", "legwear"]
                .into_iter()
                .find_map(|kind| {
                    let [l, r] = SIDES.map(|side| stack.get(&format!("{kind}-{side}")));
                    Some((kind, [l?, r?]))
                })?;
        let (l, r) = (left.bbox(SOLID)?, right.bbox(SOLID)?);
        let (top, bottom) = (l.y0.max(r.y0), l.y1.min(r.y1));
        let height = bottom - top;
        if height <= 0.0 || l.cx() <= r.cx() {
            return None;
        }
        let foot = if kind == "footwear" { 0.1 } else { 0.65 };
        let rows = linspace(top + foot * height, bottom - 0.02 * height, 49);
        let mut limits = Vec::new();
        let mut travel = [Vec::new(), Vec::new()];
        for y in rows {
            let (Some([li, lo]), Some([ro, ri])) = (ink_span(left, y), ink_span(right, y)) else {
                continue;
            };
            let stride = roots.map(|root| swing_distance(y, root));
            let gap = li - ri;
            let width = ((lo - li) + (ri - ro)) * 0.5;
            let margin = (0.18 * gap.max(0.0)).min(0.12 * width);
            let both = stride[0] + stride[1];
            if both > 0.0 {
                limits.push((gap - margin) / both);
                for (travel, d) in travel.iter_mut().zip(stride) {
                    travel.push(d);
                }
            }
        }
        if limits.len() < 5 {
            return None;
        }
        let limit = quantile(&limits, 0.05);
        if !(0.0..1.0).contains(&limit) {
            return None;
        }
        let travel = travel.each_ref().map(|rows| median(rows));
        Some(Self {
            travel,
            clearance: limit * (travel[0] + travel[1]),
        })
    }

    pub(super) fn keys(self) -> [f64; 5] {
        let close = (self.clearance / (self.travel[0] + self.travel[1])).clamp(0.02, 0.8);
        [-1.0, -close, 0.0, close, 1.0]
    }

    pub(super) fn swing(self, values: [f64; 2]) -> [f64; 2] {
        let [l, r] = [values[0] * self.travel[0], values[1] * self.travel[1]];
        let approach = r - l;
        if approach <= 0.0 {
            return values;
        }
        // Two feet can translate together. Only their relative approach
        // spends the clearance between the painted inner edges.
        let common = l.min(r).max(0.0) + l.max(r).min(0.0);
        let allowed = self.clearance * (approach / self.clearance.max(f64::EPSILON)).tanh();
        [0, 1].map(|i| {
            if self.travel[i] == 0.0 {
                return values[i];
            }
            (common + ([l, r][i] - common) * (allowed / approach)) / self.travel[i]
        })
    }
}

fn ink_span(layer: &Layer, y: f64) -> Option<[f64; 2]> {
    let [x0, y0, _, _] = layer.place;
    let scale = layer.texels_per_unit();
    let row = ((y - y0) * scale.y).floor();
    if !(0.0..layer.image.h() as f64).contains(&row) {
        return None;
    }
    let pixels = layer.image.row(row as usize);
    let solid = |p: &[u8; 4]| p[3] >= 155;
    let (left, right) = (
        pixels.iter().position(solid)?,
        pixels.iter().rposition(solid)?,
    );
    Some([
        x0 + left as f64 / scale.x,
        x0 + (right + 1) as f64 / scale.x,
    ])
}

fn cut(layer: &Layer) -> Vec<Layer> {
    let Some(divider) = divide(layer) else {
        return vec![layer.clone()];
    };
    let (h, w) = layer.alpha.shape();
    let tag = &layer.tag;
    let start = if tag == "legwear" { divider.start } else { 0 };
    // The hip is drawn under the legs and keeps paint past the cut, so a
    // small or minified render samples cloth under the legs' soft top edge
    // rather than a row neither part covers.
    let under = if start == 0 { 0 } else { (h / 64).max(8) };
    let piece = |name: &str, belongs: &dyn Fn(usize, bool) -> bool| {
        let keep = Grid::from_fn(h, w, |y, x| {
            belongs(y, x as f64 >= divider.columns[y]) && layer.alpha[(y, x)] > 0.0
        });
        cut_layer(layer, &keep, name)
    };
    [
        piece(tag, &|y, _| y < start + under),
        piece(&format!("{tag}-r"), &|y, left| y >= start && !left),
        piece(&format!("{tag}-l"), &|y, left| y >= start && left),
    ]
    .into_iter()
    .flatten()
    .collect()
}

struct Divider {
    start: usize,
    columns: Vec<f64>,
}

fn divide(layer: &Layer) -> Option<Divider> {
    let solid = layer.alpha.map(|&alpha| alpha >= SOLID as f32);
    let window = solid.bounds()?;
    let column = |share: f64| (window.x0 as f64 + share * (window.w() - 1) as f64) as usize;
    let (low, high) = (column(0.36), column(0.64));
    if low >= high {
        return None;
    }
    let gap: Vec<bool> = (0..solid.h())
        .map(|y| {
            let row = solid.row(y);
            row[low..high].contains(&false)
                && row[..low].contains(&true)
                && row[high..].contains(&true)
        })
        .collect();
    let height = window.h() as f64;
    let span = (0.06 * height).round_ties_even().max(3.0) as usize;
    let lower = &gap[window.y0 + (0.3 * height) as usize..window.y1];
    let open = lower.iter().filter(|&&gap| gap).count();
    if gap.len() < span || (open as f64) < 0.6 * lower.len() as f64 {
        return None;
    }
    let held: Vec<f64> = gap.iter().map(|&gap| f64::from(u8::from(gap))).collect();
    let start = convolve_valid(&held, &vec![1.0; span])
        .iter()
        .position(|&count| count >= 0.94 * span as f64)?;
    let rows: Vec<usize> = (0..gap.len()).filter(|&y| gap[y]).collect();
    let middles: Vec<f64> = rows
        .iter()
        .map(|&y| {
            let empty = (low..high).filter(|&x| !solid[(y, x)]);
            median(&empty.map(|x| x as f64).collect::<Vec<_>>())
        })
        .collect();
    let rows: Vec<f64> = rows.into_iter().map(|y| y as f64).collect();
    let columns = (0..gap.len()).map(|y| interp(y as f64, &rows, &middles));
    Some(Divider {
        start,
        columns: columns.collect(),
    })
}

#[must_use]
pub fn separate(stack: &Stack) -> Stack {
    let named = |name: &str| stack.layers.iter().any(|layer| layer.name == name);
    let whole = |tag: &str| {
        ["-r", "-l"]
            .iter()
            .all(|side| !named(&format!("{tag}{side}")))
    };
    let cuts: BTreeMap<&str, Vec<Layer>> = stack
        .layers
        .iter()
        .filter(|layer| matches!(&*layer.tag, "legwear" | "footwear") && whole(&layer.tag))
        .map(|layer| (&*layer.name, cut(layer)))
        .collect();
    let mut parts = Vec::with_capacity(stack.layers.len());
    for layer in &stack.layers {
        let blocker = tags::garment_shadow(&layer.tag);
        let pieces = blocker.and_then(|blocker| {
            let pieces = cuts.get(blocker)?;
            pieces.iter().any(|p| p.name != blocker).then_some(pieces)
        });
        if let Some(pieces) = pieces {
            parts.extend(shadows(stack, layer, pieces));
        } else if let Some(pieces) = cuts.get(&*layer.name) {
            parts.extend(pieces.iter().cloned());
        } else {
            parts.push(layer.clone());
        }
    }
    for layer in &mut parts {
        let names = |mask: &String| match cuts.get(&**mask) {
            Some(pieces) => pieces.iter().map(|piece| piece.name.clone()).collect(),
            None => vec![mask.clone()],
        };
        layer.masks = layer.masks.iter().flat_map(names).collect();
    }
    Stack::new(stack.world, parts)
}

fn shadows(stack: &Stack, shadow: &Layer, pieces: &[Layer]) -> Vec<Layer> {
    let face = stack.get("face").map(|face| face.place);
    let length = garmentshadow::throw_distance(face, stack.world.y);
    let clips: Vec<(Grid<u8>, Place)> = stack
        .layers
        .iter()
        .filter(|host| pieces[0].masks.contains(&host.name))
        .map(|host| {
            let stencil = host.alpha.map(|&a| (255.0 * a).round_ties_even() as u8);
            (stencil, host.place)
        })
        .collect();
    let cast = |piece: &Layer| {
        let name = format!("{}-cast-shadow", piece.name);
        let alpha = piece.image.alpha();
        let (image, place) = garmentshadow::texture(&alpha, piece.place, length, &clips);
        Layer {
            opacity: shadow.opacity,
            blend: shadow.blend,
            masks: shadow.masks.clone(),
            ..Layer::new(name, place, image)
        }
    };
    pieces.iter().map(cast).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::layers::Blend;
    use glam::dvec2;

    fn legwear(waist: usize) -> Layer {
        let image = Rgba8::from_fn(100, 60, |y, x| {
            let on = y < waist || !(25 + y / 20..35 + y / 20).contains(&x);
            [30, 30, 60, if on { 255 } else { 0 }]
        });
        Layer::new("legwear", [100.0, 200.0, 60.0, 100.0], image)
    }

    fn names(stack: &Stack) -> Vec<&str> {
        stack.layers.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn only_relative_inward_swing_spends_the_gap_between_two_shoes() {
        let world = dvec2(200.0, 200.0);
        let shoe = |side, x| {
            let image = Rgba8::from_fn(22, 25, |_, col| {
                [22, 28, 35, if (2..23).contains(&col) { 255 } else { 0 }]
            });
            Layer::new(format!("footwear-{side}"), [x, 160.0, 25.0, 22.0], image)
        };
        let roots = [Rect::new(56.0, 45.0, 142.0, 180.0); 2];
        let pair = |l, r| Stack::new(world, vec![shoe("l", l), shoe("r", r)]);
        let stance = Stance::measure(&pair(102.0, 76.0), roots).unwrap();
        assert!(stance.keys().windows(2).all(|p| p[0] < p[1]));
        for v in [[0.0, 0.0], [1.0, -1.0], [0.4, 0.4], [-0.8, -0.8]] {
            assert_eq!(stance.swing(v), v);
        }
        for v in [[-1.0, 1.0], [-1.0, 0.0], [0.0, 1.0]] {
            let [l, r] = stance.swing(v);
            assert!(r * stance.travel[1] - l * stance.travel[0] <= stance.clearance);
            assert_eq!(l.signum(), v[0].signum());
            assert_eq!(r.signum(), v[1].signum());
        }
        assert!(Stance::measure(&pair(145.0, 35.0), roots).is_none());
        assert!(Stance::measure(&pair(76.0, 102.0), roots).is_none());
        assert!(Stance::measure(&Stack::new(world, vec![shoe("l", 102.0)]), roots).is_none());
    }

    #[test]
    fn a_pair_of_legs_is_cut_where_they_part() {
        let mut shadow = legwear(0);
        shadow.name = "legwear-cast-shadow".to_owned();
        shadow.tag.clone_from(&shadow.name);
        shadow.blend = Blend::Multiply;
        shadow.masks = vec!["footwear".to_owned(), "legwear".to_owned()];
        let stack = Stack::new(dvec2(300.0, 400.0), vec![shadow, legwear(20)]);
        let cut = separate(&stack);
        assert_eq!(
            names(&cut),
            [
                "legwear-cast-shadow",
                "legwear-r-cast-shadow",
                "legwear-l-cast-shadow",
                "legwear",
                "legwear-r",
                "legwear-l"
            ]
        );
        assert_eq!(
            cut.layers[1].masks,
            ["footwear", "legwear", "legwear-r", "legwear-l"]
        );
        assert_eq!(cut.layers[1].blend, Blend::Multiply);
        assert_eq!(cut.layers[3].place, [100.0, 200.0, 60.0, 28.0]);
        let hip = &cut.layers[3];
        assert_eq!(
            hip.image[(27, 10)][3],
            255,
            "the hip runs on under the legs"
        );
        assert_eq!(cut.layers[4].place, [100.0, 220.0, 29.0, 80.0]);
        assert_eq!(cut.layers[5].place[0] + cut.layers[5].place[2], 160.0);
        assert!(cut.layers[4].place[1] < cut.layers[1].place[1] + 3.0);
        assert!(cut.layers.iter().enumerate().all(|(i, l)| l.rank == i));
    }

    #[test]
    fn a_skirt_and_drawn_sides_stay_whole() {
        let world = dvec2(300.0, 400.0);
        assert_eq!(
            names(&separate(&Stack::new(world, vec![legwear(90)]))),
            ["legwear"]
        );
        let mut side = legwear(0);
        side.name = "legwear-r".to_owned();
        side.tag.clone_from(&side.name);
        let drawn = Stack::new(world, vec![legwear(20), side]);
        assert_eq!(names(&separate(&drawn)), ["legwear", "legwear-r"]);
    }
}
