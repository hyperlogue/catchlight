//! A drawing split into parts can leave some of an ear with the face or the
//! neck, where it would stay behind as the ear moves.

use glam::{DVec2, dvec2};

use super::layers::{Layer, Rect, SOLID, Stack, onto};
use crate::grid::{Grid, Mask, Rgba8};
use crate::layers::Blend;
use crate::ops::label::label;
use crate::ops::morph::{dilate, square};

/// Moves the pieces of each ear found in the face and the neck to its own
/// layer, and leaves the neck out of it.
pub fn gather(stack: &mut Stack) {
    // The tip of an ear left with the face also widens its bounds.
    for (source, over) in [("face", true), ("neck", false)] {
        let Some(face) = stack.get("face").and_then(|face| face.bbox(SOLID)) else {
            return;
        };
        let radius = 0.5 * face.w();
        for tag in ["ears-r", "ears-l"] {
            let Some((at, from)) = plain(stack, tag).zip(plain(stack, source)) else {
                continue;
            };
            let (ear, held) = (&stack.layers[at], &stack.layers[from]);
            let Some(bounds) = ear.bbox(SOLID) else {
                continue;
            };
            let mut stray = detached(held, &bounds, radius);
            let throat = (source == "neck")
                .then(|| Throat::find(held, &bounds, &face))
                .flatten();
            if let Some(throat) = &throat {
                stray = stray.or(&throat.copy(held, ear, &bounds, radius));
            }
            if stray.any() {
                let mut piece = held.clone();
                clear(&mut piece, &stray.not());
                clear(&mut stack.layers[from], &stray);
                absorb(&mut stack.layers[at], &piece, over);
            }
            if let Some(throat) = throat {
                let repeated = throat.repeated(stack, at, from);
                clear(&mut stack.layers[at], &repeated);
            }
        }
    }
    for tag in ["ears-r", "ears-l"] {
        if let Some(at) = plain(stack, tag) {
            let chips = chips(stack, at);
            clear(&mut stack.layers[at], &chips);
        }
    }
}

fn plain(stack: &Stack, tag: &str) -> Option<usize> {
    stack
        .position(tag)
        .filter(|&at| is_plain(&stack.layers[at]))
}

fn is_plain(layer: &Layer) -> bool {
    layer.opacity == 1.0 && layer.blend == Blend::Normal && layer.masks.is_empty()
}

/// Small pieces of an ear's layer that hang on to nothing and that the
/// drawing hides. They were cut from what lies beside the ear.
fn chips(stack: &Stack, at: usize) -> Mask {
    let ear = &stack.layers[at];
    let labels = label(&ear.alpha.map(|&alpha| alpha > 0.0), true);
    let areas = labels.areas();
    let largest = areas.iter().copied().max().unwrap_or(0);
    let small = |k: usize| 10 * areas[k - 1] < largest;
    let covers = stack.layers[at + 1..]
        .iter()
        .filter(|layer| is_plain(layer));
    let covers: Vec<_> = covers.collect();
    let shown = Mask::from_fn(ear.image.h(), ear.image.w(), |y, x| {
        let k = labels.map[(y, x)] as usize;
        let p = ear.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        k > 0 && small(k) && covers.iter().all(|cover| cover.sample(p) < 0.9)
    });
    let shown = labels.counts(&shown);
    labels.mask_where(|k| small(k) && 20 * shown[k - 1] < areas[k - 1])
}

fn clear(layer: &mut Layer, mask: &Mask) {
    layer.image.fill_where(mask, [0; 4]);
    layer.alpha.fill_where(mask, 0.0);
}

/// Pieces beside the ear that hang on to nothing else in the layer.
fn detached(layer: &Layer, ear: &Rect, radius: f64) -> Mask {
    let labels = label(&layer.alpha.map(|&alpha| alpha > 0.0), true);
    let areas = labels.areas();
    let largest = areas.iter().copied().max().unwrap_or(0);
    let near = 0.12 * radius;
    let windows = labels.windows();
    labels.mask_where(|k| {
        let window = windows[k - 1];
        let from = layer.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
        let to = layer.to_canvas(dvec2(window.x1 as f64, window.y1 as f64));
        2 * areas[k - 1] < largest
            && from.x < ear.x1 + near
            && to.x > ear.x0 - near
            && from.y < ear.y1 + near
            && to.y > ear.y0 - near
    })
}

/// The narrowest row of the neck beside an ear, in the neck's texels.
struct Throat {
    row: usize,
    centre: f64,
    /// How far the neck reaches from its centre towards the ear there.
    reach: f64,
    right: bool,
}

impl Throat {
    fn find(neck: &Layer, ear: &Rect, face: &Rect) -> Option<Self> {
        let (h, w) = neck.image.shape();
        let right = ear.cx() > face.cx();
        let row = |y: f64| neck.to_texel(dvec2(0.0, y)).y.clamp(0.0, h as f64) as usize;
        let centre = neck.to_texel(dvec2(face.cx(), 0.0)).x;
        if !(0.0..w as f64).contains(&centre) {
            return None;
        }
        let from = centre as usize;
        let reach = |y: usize| {
            let solid = |x: usize| neck.alpha[(y, x)] > 0.5;
            solid(from).then(|| {
                if right {
                    (from..w).take_while(|&x| solid(x)).count()
                } else {
                    (0..=from).rev().take_while(|&x| solid(x)).count()
                }
            })
        };
        let (row, reach) = (row(ear.cy())..row(face.y1))
            .filter_map(|y| Some((y, reach(y)?)))
            .min_by_key(|&(_, reach)| reach)?;
        Some(Self {
            row,
            centre,
            reach: reach as f64,
            right,
        })
    }

    /// A copy of the ear drawn on to the neck: paint within the ear that
    /// stands out from the throat below it.
    fn copy(&self, neck: &Layer, ear: &Layer, bounds: &Rect, radius: f64) -> Mask {
        let slack = 0.03 * radius;
        let within = |p: DVec2| {
            (bounds.x0 - 4.0 * slack..bounds.x1 + 4.0 * slack).contains(&p.x)
                && (bounds.y0 - slack..bounds.y1 + slack).contains(&p.y)
        };
        let limit = self.reach + slack * neck.texels_per_unit().x;
        let copy = Mask::from_fn(neck.image.h(), neck.image.w(), |y, x| {
            let out = x as f64 - self.centre;
            y <= self.row
                && (if self.right { out } else { -out }) > limit
                && neck.image[(y, x)][3] > 0
                && within(neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)))
        });
        let points = copy.points();
        let shared = points.iter().filter(|&&(y, x)| {
            ear.sample(neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5))) > 0.5
        });
        if 4 * shared.count() > points.len() {
            copy
        } else {
            Mask::new(neck.image.h(), neck.image.w(), false)
        }
    }

    /// The part of the ear's layer that only repeats the neck below the ear.
    fn repeated(&self, stack: &Stack, ear: usize, neck: usize) -> Mask {
        let (layer, neck) = (&stack.layers[ear], &stack.layers[neck]);
        let (h, w) = layer.image.shape();
        let below = Mask::from_fn(h, w, |y, x| {
            let p = layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            layer.image[(y, x)][3] > 0
                && neck.to_texel(p).y > self.row as f64
                && neck.sample(p) > 0.5
        });
        let under = beneath(stack, ear);
        let points = below.points();
        let alike = points.iter().filter(|&&at| {
            let (over, under) = (layer.image[at], under[at]);
            (0..3).all(|c| (f32::from(over[c]) - under[c]).abs() < 32.0)
        });
        if 4 * alike.count() > 3 * points.len() {
            below
        } else {
            Mask::new(h, w, false)
        }
    }
}

/// The colour, out of 255, and coverage of the drawing under layer `at`, on
/// its texels.
fn beneath(stack: &Stack, at: usize) -> Grid<[f32; 4]> {
    let above = &stack.layers[at];
    let (h, w) = above.image.shape();
    let mut out = Grid::new(h, w, [0.0f32; 4]);
    for layer in &stack.layers[..at] {
        let Some((window, place)) = layer.window(above.place) else {
            continue;
        };
        let masks: Vec<_> = layer
            .masks
            .iter()
            .filter_map(|name| stack.piece(name))
            .collect();
        let paint = premultiplied(&layer.image.crop(window));
        let paint = onto(&paint, place, above.place, (h, w));
        for (y, x, &[r, g, b, alpha]) in paint.cells() {
            if alpha == 0.0 {
                continue;
            }
            let p = above.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            let clip = if masks.is_empty() {
                1.0
            } else {
                masks.iter().map(|mask| mask.sample(p)).fold(0.0, f64::max)
            };
            let share = (clip * layer.opacity) as f32;
            let below = &mut out[(y, x)];
            for (below, own) in below.iter_mut().zip([r, g, b]) {
                let kept = 1.0 - alpha * share;
                *below = if layer.blend == Blend::Multiply {
                    *below * (kept + own * share / 255.0)
                } else {
                    *below * kept + own * share
                };
            }
            if layer.blend != Blend::Multiply {
                below[3] += alpha * share * (1.0 - below[3]);
            }
        }
    }
    out
}

fn premultiplied(image: &Rgba8) -> Grid<[f32; 4]> {
    image.map(|&[r, g, b, alpha]| {
        let alpha = f32::from(alpha) / 255.0;
        [
            f32::from(r) * alpha,
            f32::from(g) * alpha,
            f32::from(b) * alpha,
            alpha,
        ]
    })
}

/// Lays `piece` over or under the paint of `layer`.
fn absorb(layer: &mut Layer, piece: &Layer, over: bool) {
    let Some(window) = piece.image.bounds_where(|pixel| pixel[3] > 0) else {
        return;
    };
    let from = piece.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
    let to = piece.to_canvas(dvec2(window.x1 as f64, window.y1 as f64));
    let scale = layer.texels_per_unit();
    let [x, y, w, h] = layer.place;
    let more = |missing: f64, scale: f64| (missing.max(0.0) * scale).ceil() as usize;
    let (left, top) = (more(x - from.x, scale.x), more(y - from.y, scale.y));
    let (right, bottom) = (more(to.x - x - w, scale.x), more(to.y - y - h, scale.y));
    layer.image = layer.image.pad(top, bottom, left, right, [0; 4]);
    layer.place = [
        x - left as f64 / scale.x,
        y - top as f64 / scale.y,
        layer.image.w() as f64 / scale.x,
        layer.image.h() as f64 / scale.y,
    ];
    let paint = onto(
        &premultiplied(&piece.image),
        piece.place,
        layer.place,
        layer.image.shape(),
    );
    let gap = (scale / piece.texels_per_unit()).max_element().ceil() as usize;
    let around = |paint: Mask| dilate(&paint, &square(3), gap);
    let join = around(layer.image.map(|pixel| pixel[3] > 0))
        .and(&around(paint.map(|paint| paint[3] >= 1.0 / 510.0)));
    layer.image = Rgba8::from_fn(layer.image.h(), layer.image.w(), |y, x| {
        let ([r, g, b, alpha], own) = (paint[(y, x)], layer.image[(y, x)]);
        if alpha < 1.0 / 510.0 {
            return own;
        }
        let share = f32::from(own[3]) / 255.0;
        let (added, kept) = if over {
            (1.0, share * (1.0 - alpha))
        } else {
            (1.0 - share, share)
        };
        let total = kept + added * alpha;
        let mix = |own: u8, new: f32| ((f32::from(own) * kept + new * added) / total).round() as u8;
        [
            mix(own[0], r),
            mix(own[1], g),
            mix(own[2], b),
            (total * 255.0).round() as u8,
        ]
    });
    close(&mut layer.image, &join, gap);
    layer.alpha = layer.image.alpha_unit();
}

/// Fills the dips in coverage no wider than `gap`, along rows and columns.
/// The edges of coarser pieces fade in past the cut they should meet at.
fn close(image: &mut Rgba8, within: &Mask, gap: usize) {
    let (h, w) = image.shape();
    for (down, right) in [(0, 1), (1, 0)] {
        let alpha = image.map(|pixel| pixel[3]);
        let ahead = |(y, x): (usize, usize), steps: usize| {
            let at = (y + down * steps, x + right * steps);
            let at = (
                at.0.checked_sub(down * gap)?,
                at.1.checked_sub(right * gap)?,
            );
            (at.0 < h && at.1 < w).then(|| alpha[at])
        };
        for at in within.points() {
            if alpha[at] == 0 {
                continue;
            }
            let most = |run: usize| (run..=run + gap).filter_map(|k| ahead(at, k)).max();
            image[at][3] = (0..=gap).filter_map(most).min().unwrap_or(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIN: [u8; 4] = [240, 200, 180, 255];
    const SHADE: [u8; 4] = [200, 150, 130, 255];
    const PINK: [u8; 4] = [250, 170, 170, 255];

    #[test]
    fn a_piece_joins_its_ear_without_a_line_or_a_bump() {
        let band = |rows: std::ops::Range<usize>, columns: std::ops::Range<usize>| {
            move |y: usize, x: usize| {
                if rows.contains(&y) && columns.contains(&x) {
                    PINK
                } else {
                    [0; 4]
                }
            }
        };
        // Cut off at a column, and twice as fine as the face and the neck.
        let mut ear = Layer::new(
            "ears-l",
            [0.0, 0.0, 12.0, 12.0],
            Rgba8::from_fn(24, 24, band(6..18, 8..24)),
        );
        for (name, rows) in [("face", 3..6), ("neck", 6..9)] {
            let tip = Rgba8::from_fn(12, 24, band(rows, 12..20));
            let tip = Layer::new(name, [0.0, 0.0, 24.0, 12.0], tip);
            absorb(&mut ear, &tip, name == "face");
        }
        for x in 9..38 {
            for y in 7..17 {
                assert_eq!(ear.image[(y, x)], PINK, "{x} {y}");
            }
            for y in [4, 19] {
                assert_eq!(ear.image[(y, x)][3], 0, "{x} {y}");
            }
        }
    }

    fn stack(neck_has_ear: bool) -> Stack {
        let face = Rgba8::from_fn(100, 160, |y, x| match (y, x) {
            (_, 0..80) => SKIN,
            // The tip of the ear, cut off with the face.
            (40..50, 100..130) => PINK,
            _ => [0; 4],
        });
        let neck = Rgba8::from_fn(80, 60, |y, x| match (y, x) {
            (_, 10..40) => SHADE,
            (0..20, 40..55) if neck_has_ear => PINK,
            _ => [0; 4],
        });
        // The ear's layer also holds a strip of the neck below it.
        let ear = Rgba8::from_fn(60, 40, |y, x| match (y, x) {
            (0..40, 10..40) => PINK,
            (45..60, 0..5) => SHADE,
            _ => [0; 4],
        });
        Stack::new(
            dvec2(400.0, 400.0),
            vec![
                Layer::new("neck", [125.0, 160.0, 60.0, 80.0], neck),
                Layer::new("ears-l", [160.0, 130.0, 40.0, 60.0], ear),
                Layer::new("face", [100.0, 100.0, 160.0, 100.0], face),
            ],
        )
    }

    fn shown(stack: &Stack, x: f64, y: f64) -> [f32; 3] {
        let mut out = [0.0; 3];
        for layer in &stack.layers {
            let at = layer.to_texel(dvec2(x, y)).floor();
            let (h, w) = layer.image.shape();
            if at.min_element() < 0.0 || at.x >= w as f64 || at.y >= h as f64 {
                continue;
            }
            let [r, g, b, alpha] = layer.image[(at.y as usize, at.x as usize)].map(f32::from);
            let alpha = alpha / 255.0;
            for (out, new) in out.iter_mut().zip([r, g, b]) {
                *out = *out * (1.0 - alpha) + new * alpha;
            }
        }
        out
    }

    #[test]
    fn a_chip_beside_an_ear_goes_only_if_the_drawing_hides_it() {
        let ear = Rgba8::from_fn(60, 40, |y, x| match (y, x) {
            (20..60, 10..40) => PINK,
            (0..8, 0..8) => SHADE,
            _ => [0; 4],
        });
        let lock = |alpha| Rgba8::new(10, 10, [90, 50, 40, alpha]);
        let kept = |alpha| {
            let mut stack = Stack::new(
                dvec2(400.0, 400.0),
                vec![
                    Layer::new("ears-l", [160.0, 130.0, 40.0, 60.0], ear.clone()),
                    Layer::new("front hair", [159.0, 129.0, 10.0, 10.0], lock(alpha)),
                ],
            );
            let chips = chips(&stack, 0);
            clear(&mut stack.layers[0], &chips);
            [(4, 4), (30, 20)].map(|at| stack.layers[0].image[at][3] > 0)
        };
        assert_eq!(kept(255), [false, true]);
        assert_eq!(kept(0), [true, true]);
    }

    #[test]
    fn an_ear_takes_its_tip_back_from_the_face_and_its_copy_from_the_neck() {
        let before = stack(true);
        let mut after = before.clone();
        gather(&mut after);
        for y in 90..260 {
            for x in 90..270 {
                let at = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let [old, new] = [&before, &after].map(|stack| shown(stack, at.0, at.1));
                assert!(
                    old.iter().zip(new).all(|(a, b)| (a - b).abs() < 2.0),
                    "{at:?}"
                );
            }
        }
        let has = |tag: &str, x: f64, y: f64| after.get(tag).unwrap().sample(dvec2(x, y)) > 0.5;
        assert!(has("ears-l", 220.0, 145.0) && !has("face", 220.0, 145.0));
        assert!(has("ears-l", 175.0, 165.0) && !has("neck", 175.0, 165.0));
        assert!(!has("ears-l", 162.0, 180.0) && has("neck", 162.0, 180.0));
        assert!(has("neck", 150.0, 165.0) && has("face", 150.0, 150.0));
    }

    #[test]
    fn a_neck_alone_beside_the_ear_keeps_its_paint() {
        let mut stack = stack(false);
        let before = stack.get("neck").unwrap().clone();
        gather(&mut stack);
        assert_eq!(stack.get("neck"), Some(&before));
    }
}
