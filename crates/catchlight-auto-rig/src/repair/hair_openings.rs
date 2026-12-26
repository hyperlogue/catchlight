use glam::Vec3;

use super::hair_outline::{coverage, head_tile};
use crate::figure::cut;
use crate::grid::{Gray, Mask, Rgba8};
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::filter::{Edge, maximum};
use crate::ops::label::runs;
use crate::ops::math::smoothstep_f32;
use crate::ops::pil::alpha_composite;
use crate::ops::resample::gaussian_axes;

pub(super) struct Openings {
    rear: Part,
    weight: Gray,
}

impl Openings {
    pub(super) fn read(layers: &Layers) -> Option<Self> {
        let back = layers.get("back hair")?;
        let front = layers.get("front hair")?;
        if [back, front]
            .iter()
            .any(|p| p.opacity != 1.0 || p.blend != Blend::Normal || !p.masks.is_empty())
        {
            return None;
        }
        let face = layers.get("face")?.place;
        let (_, rear) = head_tile(back, face)?;
        let weight = openings(&rear, face)?;
        Some(Self { rear, weight })
    }

    pub(super) fn restore(self, layers: &mut Layers) {
        let (Some(back), Some(face), Some(front)) = (
            layers.position("back hair"),
            layers.get("face"),
            layers.get("front hair"),
        ) else {
            return;
        };
        let Some((window, mut tile)) = head_tile(&layers.parts[back], face.place) else {
            return;
        };
        let shape = tile.image.shape();
        let original = cut(&self.rear.image, self.rear.place, tile.place, shape);
        let weight = tile.sample_grid(self.rear.place, &self.weight, Edge::Constant);
        if !weight.cells().any(|(y, x, &w)| {
            w > 0.05 && tile.image[(y, x)][3].saturating_sub(original[(y, x)][3]) > 8
        }) {
            return;
        }
        let blocked = coverage(layers, &tile, |tag| {
            matches!(tag, "back hair" | "front hair" | "side hair" | "hair")
        });
        let (dx, dy) = tile.texels_per_unit();
        let margin = (0.020 * face.place[2] * dx.min(dy)).round() as usize | 1;
        let blocked = maximum(&blocked, (margin, margin));
        let front_cover = tile.sample_alpha(front);
        let mut patch = Rgba8::new(shape.0, shape.1, [0; 4]);
        let mut changed = false;
        for (y, x, &w) in weight.cells() {
            let at = (y, x);
            let free = 1.0 - smoothstep_f32((blocked[at] - 0.03) / 0.45);
            let (rear, under) = separate(tile.image[at], original[at], w * free);
            if rear != tile.image[at] {
                changed = true;
                tile.image[at] = rear;
                if f32::from(under[3]) * (1.0 - front_cover[at]) > 0.5 {
                    patch[at] = under;
                }
            }
        }
        if !changed {
            return;
        }
        layers.parts[back]
            .image
            .paste(window.y0, window.x0, &tile.image);
        if let Some(bounds) = patch.bounds_where(|p| p[3] > 0) {
            let rect = [
                tile.place[0] + bounds.x0 as f64 / dx,
                tile.place[1] + bounds.y0 as f64 / dy,
                bounds.w() as f64 / dx,
                bounds.h() as f64 / dy,
            ];
            let Some(front) = layers.get_mut("front hair") else {
                return;
            };
            front.widen(rect);
            let mut backing = cut(&patch, tile.place, front.place, front.image.shape());
            let painted = backing.map(|p| p[3] > 0);
            alpha_composite(&mut backing, &front.image, (0, 0));
            for (y, x, &on) in painted.cells() {
                if on {
                    front.image[(y, x)] = backing[(y, x)];
                }
            }
        }
    }
}

/// A run of clear space between a drawn outlying lock and the main mass
/// describes an opening on the rear sheet even when the bangs cover it.
fn openings(rear: &Part, [fx, fy, fw, fh]: Place) -> Option<Gray> {
    let (dx, dy) = rear.texels_per_unit();
    let centre = (fx + 0.5 * fw - rear.place[0]) * dx;
    let width = fw * dx;
    let height = fh * dy;
    let shape = rear.image.shape();
    let mut sides = [
        Mask::new(shape.0, shape.1, false),
        Mask::new(shape.0, shape.1, false),
    ];
    let mut rows = [0usize; 2];
    for y in 0..shape.0 {
        if rear.texel_y(y) > fy + 1.2 * fh {
            break;
        }
        let line: Vec<_> = rear.image.row(y).iter().map(|p| p[3] > 153).collect();
        let locks = runs(&line);
        let span = |r: &std::ops::Range<usize>| {
            let near =
                (r.start as f64 - 0.06 * width..r.end as f64 + 0.06 * width).contains(&centre);
            r.len() as f64 * if near { 1.35 } else { 1.0 }
        };
        let Some(main) = locks.iter().max_by(|a, b| span(a).total_cmp(&span(b))) else {
            continue;
        };
        if (main.len() as f64) < 0.34 * width {
            continue;
        }
        let gap = (0.026 * width).max(2.0);
        let locks = locks
            .iter()
            .filter(|r| r.len() as f64 >= (0.008 * width).max(1.0));
        let outer_left = locks
            .clone()
            .find(|r| r.end as f64 + gap < main.start as f64);
        let outer_right = locks.rev().find(|r| r.start as f64 > main.end as f64 + gap);
        let permitted = [
            outer_left.map(|r| {
                (
                    r.start as f64 - 0.10 * width,
                    main.start as f64 + 0.035 * width,
                )
            }),
            outer_right.map(|r| (main.end as f64 - 0.035 * width, r.end as f64 + 0.10 * width)),
        ];
        for (i, bounds) in permitted.into_iter().enumerate() {
            if let Some((l, r)) = bounds {
                let clamp = |x: f64| x.round().clamp(0.0, shape.1 as f64) as usize;
                sides[i].row_mut(y)[clamp(l)..clamp(r)].fill(true);
                rows[i] += 1;
            }
        }
    }
    let mut keep = Mask::new(shape.0, shape.1, false);
    for (side, rows) in sides.iter().zip(rows) {
        if rows as f64 >= 0.15 * height {
            keep.zip_apply(side, |v, on| *v |= *on);
        }
    }
    keep.any().then(|| {
        gaussian_axes(
            &keep.to_gray(),
            (0.026 * height).max(0.8),
            (0.026 * width).max(0.8),
        )
    })
}

/// Factor the repaired paint into a rear lock and an underlap behind the
/// front hair. With either layer alone the opening can now appear on a turn.
fn separate(old: [u8; 4], original: [u8; 4], w: f32) -> ([u8; 4], [u8; 4]) {
    let alpha = |p: [u8; 4]| f32::from(p[3]) / 255.0;
    let premul =
        |p: [u8; 4]| Vec3::new(f32::from(p[0]), f32::from(p[1]), f32::from(p[2])) * alpha(p);
    let a = alpha(old);
    let raw = alpha(original);
    let weight = w * smoothstep_f32((a - raw - 0.015) / 0.245);
    let rear = a + (raw - a) * weight;
    if a - rear < 1.0 / 510.0 {
        return (old, [0; 4]);
    }
    let rear_paint = premul(old).lerp(premul(original), weight);
    let lifted = (a - rear) / (1.0 - rear);
    let stroke = premul(old) - rear_paint * (1.0 - lifted);
    let straight = |p: Vec3, a: f32| {
        let [r, g, b] = (p / a.max(1e-7)).to_array().map(|v| v.round() as u8);
        [r, g, b, (255.0 * a).round() as u8]
    };
    (straight(rear_paint, rear), straight(stroke, lifted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::drawn::layers;

    #[test]
    fn a_drawn_opening_can_reappear_without_losing_the_neutral_paint() {
        let place = [0., 0., 160., 160.];
        let pigment = [56, 47, 69, 255];
        let original = Rgba8::from_fn(160, 160, |y, x| {
            if (10..142).contains(&y) && ((48..53).contains(&x) || (77..130).contains(&x)) {
                pigment
            } else {
                [0; 4]
            }
        });
        let mut model = layers([
            ("back hair", place, original),
            (
                "face",
                [30., 30., 96., 100.],
                Rgba8::from_fn(
                    100,
                    96,
                    |y, _| if y > 70 { [208, 180, 155, 255] } else { [0; 4] },
                ),
            ),
            ("front hair", place, Rgba8::new(160, 160, [0; 4])),
        ]);
        let saved = Openings::read(&model).unwrap();
        let repaired = [72, 63, 85, 200];
        for y in 12..137 {
            for x in 54..75 {
                model.get_mut("back hair").unwrap().image[(y, x)] = repaired;
            }
        }
        saved.restore(&mut model);
        let back = &model.get("back hair").unwrap().image;
        let front = &model.get("front hair").unwrap().image;
        assert!(back[(55, 64)][3] < 8);
        assert!(front[(55, 64)][3] > 190);
        let mut merged = back.clone();
        alpha_composite(&mut merged, front, (0, 0));
        assert!(
            merged[(55, 64)]
                .iter()
                .zip(repaired)
                .all(|(v, w)| v.abs_diff(w) <= 1)
        );
        assert_eq!(back[(120, 64)], repaired);
        assert_eq!(front[(120, 64)][3], 0);
        assert_eq!(back[(55, 50)], pigment);
    }

    #[test]
    fn a_few_specks_beside_the_hair_do_not_define_a_loose_lock() {
        let image = Rgba8::from_fn(120, 140, |y, x| {
            let main = (45..108).contains(&x);
            let speck = (24..27).contains(&x) && (44..49).contains(&y);
            if main || speck {
                [50, 41, 65, 255]
            } else {
                [0; 4]
            }
        });
        let rear = Part::new("back hair", [0., 0., 140., 120.], image);
        assert!(openings(&rear, [29., 32., 82., 80.]).is_none());
    }
}
