//! Repairs an eye whose opening was cut out too small. The rest of such an eye
//! lies in the wrong layers: white in the lids, and the outline of the iris in
//! the lashes. As drawn that does not show, but it stays behind when the iris
//! and the lids move. The lashes tell how far the eye is open, and what the
//! drawing shows there is sorted anew.

mod opening;
mod paint;

use glam::{DVec2, dvec2};

use self::opening::{Eye, Ink, Lash, Opening};
use self::paint::Repainted;
use super::ear_pieces::Paint;
use super::frame::{Anchors, SIDES};
use super::layers::{Layer, Rect, Stack, premultiplied};
use crate::grid::{Gray, Grid, Mask, Rgb8, Rgba8, Window};
use crate::layers::Place;
use crate::ops::cv::{self, Border};
use crate::ops::par;
use crate::ops::sample::Cubic;

/// The share of the open eye in view that the given opening has to lack.
const LACKING: f64 = 0.04;

/// How many cells of a grid go across an eye at least, and how much room there is
/// around that, in widths of the eye.
const ACROSS: f64 = 360.0;
const ROOM: f64 = 0.12;
/// How many texels a new layer has at least to a pixel of the drawing, where there
/// are as many cells, and over how many cells its paint is smoothed.
const TEXELS: f64 = 3.0;
const SMOOTH: f64 = 0.8;

/// Repairs the eyes of `stack` that need it. `picture` is the drawing it was
/// cut from. Returns whether any did.
pub fn repair(stack: &mut Stack, picture: &Rgb8, anchors: &Anchors) -> bool {
    let lashes = par::map(&SIDES, |side| Lash::of(stack, side, anchors.roll.angle));
    let [left, right] = [0, 1].map(|at| lashes[at].as_ref());
    let repaired = par::map(&[(left, right), (right, left)], |&(lash, other)| {
        let lash = lash?;
        // The lash of a shut eye is thinner.
        let other = other.filter(|other| {
            let shows = |kind| stack.bbox(&[&other.tag(kind)]).is_some();
            shows("eyewhite") && shows("irides")
        });
        let layers = repaired(stack, picture, lash, other)?;
        Some((lash.tag("eyelash-shadow"), layers))
    });
    let mut any = false;
    for (shadow, layers) in repaired.into_iter().flatten() {
        // Its shade is in the paint of the iris and the white now.
        stack.layers.retain(|layer| layer.tag != shadow);
        for new in layers {
            if let Some(at) = stack.position(&new.tag) {
                stack.layers[at] = new;
            }
        }
        any = true;
    }
    if any {
        *stack = Stack::new(stack.world, std::mem::take(&mut stack.layers));
    }
    any
}

/// The new layers of the eye with this `lash`, if it needs them.
fn repaired(
    stack: &Stack,
    picture: &Rgb8,
    lash: &Lash,
    other: Option<&Lash>,
) -> Option<Vec<Layer>> {
    let eye = Eye::of(stack, lash, other)?;
    let opening = Opening::of(&eye)?;
    let ink = Ink::of(&eye, &opening);
    if ink.lacking(&eye, &opening) < LACKING {
        return None;
    }
    let new = Repainted::of(stack, picture, &eye, &opening, ink);
    let cells = &lash.cells;
    let texels = lash.layer.texels_per_unit().max_element();
    let (place, shape) = cells.sheet(texels.max(TEXELS.min(cells.fine)));
    let painted = |kind: &str, paint: &Paint| {
        let layer = stack.get(&lash.tag(kind))?;
        Some(layer.showing(place, cells.texture(paint, place, shape)))
    };
    let parted = |kind: &str| {
        let mut lid = stack.get(&lash.tag(kind))?.clone();
        lid.repaint(lid.image.par_like(|(y, x)| {
            let [r, g, b, alpha] = lid.image[(y, x)];
            let cell = cells.to_cell(lid.centre(y, x));
            let open = cv::bilinear(&new.parted, cell.x, cell.y);
            [r, g, b, (f32::from(alpha) * (1.0 - open)).round() as u8]
        }));
        Some(lid)
    };
    let opening = stack.get(&lash.tag("eye-aperture"));
    let layers = [
        opening.map(|layer| opened(layer, cells, &new.opening)),
        painted("eyewhite", &new.white),
        painted("irides", &new.iris),
        parted("eyelid-top"),
        parted("eyelid-bottom"),
        painted("eyelash-bottom", &new.lower),
        painted("eyelash", &new.lash),
    ];
    Some(layers.into_iter().flatten().collect())
}

/// `layer` with a new opening. The picture of a closed eye takes its scale from
/// the rows of this one. So it keeps its texels, and gets more of them only where
/// the new opening goes past them.
fn opened(layer: &Layer, cells: &Cells, opening: &Gray) -> Layer {
    let open = opening.cells().filter(|cell| *cell.2 > 0.0);
    let open: Vec<DVec2> = open.map(|(y, x, _)| cells.to_canvas((y, x))).collect();
    let reach = Rect::of(&open);
    let layer = layer.covering([reach.x0, reach.y0, reach.w(), reach.h()]);
    let paint = opening.map(|&open| [open; 4]);
    let image = cells.texture(&paint, layer.place, layer.image.shape());
    layer.showing(layer.place, image)
}

/// A grid over one eye, upright on the head.
struct Cells {
    /// The part of the drawing that it covers.
    around: Rect,
    shape: (usize, usize),
    /// The way along a row.
    along: DVec2,
    /// How many cells there are to a pixel of the drawing.
    fine: f64,
}

impl Cells {
    /// At least as fine as a layer with so many `texels` to a pixel.
    fn over(eye: &Rect, roll: f64, texels: f64) -> Self {
        let around = eye.pad(0.0, ROOM * eye.w());
        let along = DVec2::from_angle(roll);
        let fine = (ACROSS / eye.w()).max(texels);
        let DVec2 { x: cos, y: sin } = along.abs();
        let (w, h) = (around.w() * fine, around.h() * fine);
        Self {
            around,
            shape: (
                (w * sin + h * cos).ceil() as usize,
                (w * cos + h * sin).ceil() as usize,
            ),
            along,
            fine,
        }
    }

    fn half(&self) -> DVec2 {
        0.5 * dvec2(self.shape.1 as f64, self.shape.0 as f64)
    }

    fn to_canvas(&self, (y, x): (usize, usize)) -> DVec2 {
        let from = dvec2(x as f64, y as f64) + 0.5 - self.half();
        dvec2(self.around.cx(), self.around.cy()) + self.along.rotate(from) / self.fine
    }

    fn to_cell(&self, p: DVec2) -> DVec2 {
        let from = p - dvec2(self.around.cx(), self.around.cy());
        let back = dvec2(self.along.x, -self.along.y);
        back.rotate(from) * self.fine + self.half() - 0.5
    }

    /// What of the drawing the turned grid reaches.
    fn reach(&self) -> Rect {
        let (y, x) = (self.shape.0 - 1, self.shape.1 - 1);
        Rect::of(&[(0, 0), (0, x), (y, 0), (y, x)].map(|at| self.to_canvas(at)))
    }

    /// The paint of `layer` in a cell, times its alpha.
    fn reader(&self, layer: &Layer) -> impl Fn((usize, usize)) -> [f32; 4] + Send + Sync {
        let reach = self.reach();
        let texels = layer.window([reach.x0, reach.y0, reach.w(), reach.h()]);
        let near = texels.map(|(texels, place)| {
            let near = layer.showing(place, layer.image.crop(texels));
            (premultiplied(&near.image), near)
        });
        move |at| {
            near.as_ref().map_or([0.0; 4], |(paint, near)| {
                let at = near.to_texel(self.to_canvas(at)) - 0.5;
                cv::bilinear(paint, at.x, at.y)
            })
        }
    }

    fn read(&self, layer: Option<&Layer>) -> Paint {
        let (h, w) = self.shape;
        layer.map_or_else(
            || Paint::new(h, w, [0.0; 4]),
            |layer| {
                let read = self.reader(layer);
                Grid::par_from_fn(h, w, |y, x| read((y, x)))
            },
        )
    }

    /// The colour of `picture` in a cell.
    fn drawn(&self, picture: &Rgb8) -> impl Fn((usize, usize)) -> [f32; 3] + Send + Sync {
        let reach = self.reach();
        let pixel = |v: f64, count: usize| (v.max(0.0) as usize).min(count - 1);
        let near = Window {
            y0: pixel(reach.y0, picture.h()),
            y1: pixel(reach.y1, picture.h()) + 1,
            x0: pixel(reach.x0, picture.w()),
            x1: pixel(reach.x1, picture.w()) + 1,
        };
        let near = near.grown(2, picture.shape());
        let first = dvec2(near.x0 as f64, near.y0 as f64) + 0.5;
        let near = picture.crop(near);
        let planes = [0, 1, 2].map(|c| Cubic::new(&near.map(|p| f64::from(p[c]) / 255.0)));
        move |at| {
            let at = self.to_canvas(at) - first;
            let light = |plane: &Cubic| plane.at(at.y, at.x).clamp(0.0, 1.0) as f32;
            planes.each_ref().map(light)
        }
    }

    /// Where a layer goes that covers all of it with so many `texels` to a pixel,
    /// and how many rows and columns that has.
    fn sheet(&self, texels: f64) -> (Place, (usize, usize)) {
        let size = (dvec2(self.around.w(), self.around.h()) * texels).floor();
        let place = [
            self.around.x0,
            self.around.y0,
            size.x / texels,
            size.y / texels,
        ];
        (place, (size.y as usize, size.x as usize))
    }

    /// The picture of a layer at `place` that shows `paint`, which is times its
    /// alpha.
    fn texture(&self, paint: &Paint, place: Place, (h, w): (usize, usize)) -> Rgba8 {
        let paint = cv::gaussian_blur(paint, SMOOTH, Border::Reflect101);
        let step = dvec2(place[2] / w as f64, place[3] / h as f64);
        Grid::par_from_fn(h, w, |y, x| {
            let texel = dvec2(x as f64, y as f64) + 0.5;
            let at = self.to_cell(dvec2(place[0], place[1]) + texel * step);
            let [r, g, b, alpha] = cv::bilinear(&paint, at.x, at.y);
            let full = alpha.max(1e-3);
            [r / full, g / full, b / full, alpha].map(|v| (255.0 * v).round() as u8)
        })
    }
}

/// `mask` with a soft edge: blurred over so many cells, and then made `gain` times
/// as steep.
fn softened(mask: &Mask, blur: f64, gain: f32) -> Gray {
    let soft = cv::gaussian_blur(&mask.to_gray(), blur, Border::Reflect101);
    soft.map(|v| ((v - 0.5) * gain + 0.5).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::frame::{measure, tests::portrait};
    use crate::rig::layers::SOLID;
    use crate::rig::rest_view::RestView;

    type Colour = [f64; 3];

    const SKIN: Colour = [240.0, 205.0, 185.0];
    const WHITE: Colour = [250.0, 246.0, 242.0];
    const IRIS: Colour = [70.0, 120.0, 190.0];
    const LINE: Colour = [45.0, 30.0, 50.0];
    const LASH: Colour = [70.0, 35.0, 35.0];

    /// The middles of the right and of the left eye, and half of their width.
    const MIDDLES: [DVec2; 2] = [dvec2(50.0, 50.0), dvec2(130.0, 50.0)];
    const HALF: f64 = 30.0;

    // Points of an eye count from its middle, upright on the head.

    /// The rows of the upper and of the lower lid.
    fn lids(x: f64) -> [f64; 2] {
        [-18.0, 10.0].map(|most| most * (1.0 - (x / HALF).powi(2)))
    }

    fn open(p: DVec2) -> bool {
        let [top, bottom] = lids(p.x);
        (top..bottom).contains(&p.y)
    }

    fn lash(p: DVec2) -> bool {
        let top = lids(p.x)[0];
        p.x.abs() < HALF && (top - 5.0..top).contains(&p.y)
    }

    fn lower_lash(p: DVec2) -> bool {
        let bottom = lids(p.x)[1];
        p.x.abs() < 20.0 && (bottom..bottom + 1.5).contains(&p.y)
    }

    /// The iris with its outline.
    fn iris(p: DVec2) -> Option<Colour> {
        match p.distance(dvec2(0.0, -6.0)) {
            ..13.0 => Some(IRIS),
            ..15.0 => Some(LINE),
            _ => None,
        }
    }

    fn drawn(p: DVec2) -> Colour {
        if lash(p) || lower_lash(p) {
            LASH
        } else if open(p) {
            iris(p).unwrap_or(WHITE)
        } else {
            SKIN
        }
    }

    /// The mean of what `paint` gives across a square, and how much of that it
    /// covers.
    fn square(middle: DVec2, side: f64, paint: impl Fn(DVec2) -> Option<Colour>) -> [u8; 4] {
        let at = |i: usize| (i as f64 - 1.0) / 3.0;
        let points = (0..9).map(|i| middle + side * dvec2(at(i % 3), at(i / 3)));
        let found: Vec<Colour> = points.filter_map(paint).collect();
        let mean = |c: usize| {
            let sum: f64 = found.iter().map(|colour| colour[c]).sum();
            sum / found.len().max(1) as f64
        };
        let cover = 255.0 * found.len() as f64 / 9.0;
        [mean(0), mean(1), mean(2), cover].map(|v| v.round() as u8)
    }

    /// Two eyes on a head that is tilted by `roll`, and the drawing of them. The
    /// opening of the left one can be `cut` to its middle, so that the paint beside
    /// it lies in the lid and in the lash.
    fn figure(roll: f64, cut: bool) -> (Stack, Rgb8, Anchors) {
        let mut layers = vec![Layer::new(
            "face",
            [0.0, 0.0, 180.0, 100.0],
            Rgba8::new(100, 180, [240, 205, 185, 255]),
        )];
        let upright = |p: DVec2, eye: usize| DVec2::from_angle(-roll).rotate(p - MIDDLES[eye]);
        for (eye, side) in ["r", "l"].into_iter().enumerate() {
            let cut = cut && side == "l";
            let held = |p: DVec2| open(p) && !(cut && p.x.abs() > 11.0);
            let line = |p: DVec2| iris(p) == Some(LINE);
            let mut add = |kind: &str, paint: &dyn Fn(DVec2) -> Option<Colour>| {
                let corner = MIDDLES[eye] - 40.0;
                let image = Rgba8::from_fn(160, 160, |y, x| {
                    let middle = corner + 0.5 * dvec2(x as f64 + 0.5, y as f64 + 0.5);
                    square(middle, 0.5, |p| paint(upright(p, eye)))
                });
                let place = [corner.x, corner.y, 80.0, 80.0];
                let mut layer = Layer::new(format!("{kind}-{side}"), place, image);
                match kind {
                    "eye-aperture" => layer.opacity = 0.0,
                    "eyewhite" | "irides" => layer.masks.push(format!("eye-aperture-{side}")),
                    _ => {}
                }
                layers.push(layer);
            };
            add("eye-aperture", &|p| held(p).then_some(WHITE));
            add("eyewhite", &|_| Some(WHITE));
            add("irides", &|p| {
                iris(p).filter(|_| held(p) || !cut || !line(p))
            });
            add("eyelid-top", &|p| {
                (open(p) && !held(p) && !line(p)).then(|| drawn(p))
            });
            add("eyelash-bottom", &|p| lower_lash(p).then_some(LASH));
            add("eyelash", &|p| {
                let hangs = open(p) && !held(p) && line(p);
                (lash(p) || hangs).then(|| drawn(p))
            });
        }
        let picture = Rgb8::from_fn(100, 180, |y, x| {
            let middle = dvec2(x as f64, y as f64) + 0.5;
            let eye = usize::from(middle.x > 90.0);
            let [r, g, b, _] = square(middle, 1.0, |p| Some(drawn(upright(p, eye))));
            [r, g, b]
        });
        let mut anchors = measure(&portrait()).unwrap();
        anchors.roll.angle = roll;
        (Stack::new(dvec2(180.0, 100.0), layers), picture, anchors)
    }

    /// Takes the paint off the left eye in these columns.
    fn hide(stack: &mut Stack, columns: std::ops::Range<f64>) {
        for layer in &mut stack.layers {
            if layer.tag.ends_with("-l") {
                layer.repaint(layer.image.like(|(y, x)| {
                    let [r, g, b, alpha] = layer.image[(y, x)];
                    let hidden = columns.contains(&(layer.centre(y, x).x - MIDDLES[1].x));
                    [r, g, b, if hidden { 0 } else { alpha }]
                }));
            }
        }
    }

    /// The colour of a layer of the left eye at `p`, and how opaque it is.
    fn colour(stack: &Stack, kind: &str, p: DVec2) -> [f64; 4] {
        let layer = stack.get(&format!("{kind}-l")).unwrap();
        let at = layer.to_texel(p + MIDDLES[1]);
        layer.image[(at.y as usize, at.x as usize)].map(f64::from)
    }

    fn near([r, g, b, _]: [f64; 4], colour: Colour, by: f64) -> bool {
        let off = [r, g, b].into_iter().zip(colour);
        off.map(|(a, b)| (a - b).abs()).fold(0.0, f64::max) < by
    }

    /// How far a stack at rest is from its drawing on average, of 1 in linear light.
    fn off(stack: &Stack, picture: &Rgb8) -> f32 {
        let (y1, x1) = picture.shape();
        let (y0, x0) = (0, 90);
        let view = RestView::of(stack, picture, Window { y0, y1, x0, x1 });
        let off = view.laid.zip(&view.drawn, |laid, drawn| {
            let off = laid.iter().zip(drawn).map(|(a, b)| (a - b).abs());
            off.fold(0.0, f32::max)
        });
        off.data().iter().sum::<f32>() / off.data().len() as f32
    }

    #[test]
    fn a_cut_eye_opens_to_its_corners_and_leaves_nothing_in_its_lids() {
        let roll = -0.2;
        let (mut stack, picture, anchors) = figure(roll, true);
        let given = stack.clone();
        assert!(repair(&mut stack, &picture, &anchors));
        let sample = |stack: &Stack, kind: &str, p: DVec2| {
            let p = DVec2::from_angle(roll).rotate(p) + MIDDLES[1];
            stack.get(&format!("{kind}-l")).unwrap().sample(p)
        };

        // Lashes and lids leave the inside of the eye, and the opening is there.
        for (x, y) in (-28..=28).flat_map(|x| (-16..10).map(move |y| (x, y))) {
            let p = dvec2(f64::from(x), f64::from(y));
            let [top, bottom] = lids(p.x);
            if (top + 2.0..bottom - 2.0).contains(&p.y) {
                assert!(sample(&stack, "eye-aperture", p) > 0.95, "{p}");
                for kind in ["eyelid-top", "eyelash", "eyelash-bottom"] {
                    assert!(sample(&stack, kind, p) < 0.05, "{kind} at {p}");
                }
            }
        }
        // It reaches the ends of the lash, and does not go past them.
        for (x, open) in [(-29.0, true), (29.0, true), (-31.0, false), (31.0, false)] {
            let [top, bottom] = lids(x);
            let p = dvec2(x, f64::midpoint(top, bottom));
            assert_eq!(sample(&stack, "eye-aperture", p) > SOLID, open, "{x}");
        }
        // The outline of the iris is on the iris.
        for x in [-14.0, 14.0] {
            assert!(sample(&given, "irides", dvec2(x, -6.0)) < 0.05);
            assert!(sample(&stack, "irides", dvec2(x, -6.0)) > 0.95);
        }

        assert!(off(&given, &picture) < 0.01);
        assert!(off(&stack, &picture) < 0.015);
        let texels = |stack: &Stack| stack.get("eye-aperture-l").unwrap().image.shape();
        assert_eq!(texels(&stack), texels(&given));
        for (new, old) in stack.layers.iter().zip(&given.layers) {
            assert!(new.name == old.name && new.masks == old.masks && new.rank == old.rank);
            assert!(new.name.ends_with("-l") || new == old, "{}", new.name);
        }
    }

    #[test]
    fn what_a_strand_parts_from_the_rest_of_an_eye_stays() {
        let (mut stack, picture, anchors) = figure(0.0, true);
        let at = stack.position("eye-aperture-l").unwrap();
        let opening = &mut stack.layers[at];
        opening.repaint(opening.image.like(|(y, x)| {
            let p = opening.centre(y, x) - MIDDLES[1];
            let given = p.x.abs() < 11.0 || p.x > 24.0;
            [0, 0, 0, if open(p) && given { 255 } else { 0 }]
        }));
        hide(&mut stack, 22.0..24.0);
        assert!(repair(&mut stack, &picture, &anchors));
        for x in [-20.0, 0.0, 26.0] {
            assert!(
                colour(&stack, "eye-aperture", dvec2(x, -1.0))[3] > 240.0,
                "{x}"
            );
        }
    }

    #[test]
    fn a_shut_eye_does_not_tell_how_thick_the_lash_of_an_open_one_is() {
        let repaired = |shut: bool| {
            let (mut stack, picture, anchors) = figure(0.0, true);
            stack
                .layers
                .retain(|layer| !layer.tag.ends_with("-r") || shut && layer.tag == "eyelash-r");
            if let Some(at) = stack.position("eyelash-r") {
                let lash = &mut stack.layers[at];
                lash.repaint(lash.image.like(|(y, x)| {
                    let p = lash.centre(y, x) - MIDDLES[0];
                    let line = p.x.abs() < HALF && (6.0..7.0).contains(&p.y);
                    [70, 35, 35, if line { 255 } else { 0 }]
                }));
            }
            assert!(repair(&mut Stack::clone(&stack), &picture, &anchors));
            repair(&mut stack, &picture, &anchors);
            stack.get("eyelash-l").unwrap().image.clone()
        };
        assert!(repaired(true) == repaired(false));
    }

    #[test]
    fn what_lies_over_an_eye_is_not_painted_into_it() {
        let (mut stack, mut picture, anchors) = figure(0.0, true);
        let tint = Rgba8::new(60, 80, [40, 60, 200, 80]);
        let glass = Layer::new("eyewear", [90.0, 20.0, 80.0, 60.0], tint);
        stack.layers.push(glass);
        picture = picture.like(|(y, x)| {
            let [r, g, b] = picture[(y, x)];
            let tinted = |own: u8, tint: f64| (f64::from(own) * 0.69 + tint * 0.31) as u8;
            let under = (20..80).contains(&y) && x >= 90;
            if under {
                [tinted(r, 40.0), tinted(g, 60.0), tinted(b, 200.0)]
            } else {
                [r, g, b]
            }
        });
        assert!(repair(&mut stack, &picture, &anchors));
        let white = colour(&stack, "eyewhite", dvec2(20.0, -2.0));
        assert!(near(white, WHITE, 12.0), "{white:?}");
        let iris = colour(&stack, "irides", dvec2(8.0, -6.0));
        assert!(near(iris, IRIS, 12.0), "{iris:?}");
    }

    #[test]
    fn a_repaired_iris_lets_through_what_the_given_one_did() {
        let inside = [[-9.0, -6.0], [0.0, 2.0], [9.0, -6.0], [5.0, -12.0]].map(DVec2::from);
        let (mut stack, picture, anchors) = figure(0.0, true);
        let at = stack.position("irides-l").unwrap();
        let iris = &mut stack.layers[at];
        iris.repaint(
            iris.image
                .map(|&[r, g, b, a]| [r, g, b, (f64::from(a) * 0.9) as u8]),
        );
        assert!(repair(&mut stack, &picture, &anchors));
        for p in inside {
            let iris = colour(&stack, "irides", p);
            assert!(
                near(iris, IRIS, 6.0) && (iris[3] - 229.0).abs() < 3.0,
                "{p} {iris:?}"
            );
        }

        // A faint shadow over it, and one that it hides.
        let shaded = |opacity: f64, over: bool| {
            let (mut stack, picture, anchors) = figure(0.0, true);
            let shade = Rgba8::new(80, 80, [128, 128, 128, 255]);
            let mut shade = Layer::new("eyelash-shadow-l", [90.0, 10.0, 80.0, 80.0], shade);
            shade.opacity = opacity;
            shade.blend = crate::layers::Blend::Multiply;
            shade.masks.push("eye-aperture-l".into());
            let at = stack.position("irides-l").unwrap();
            stack.layers.insert(at + usize::from(over), shade);
            let mut stack = Stack::new(stack.world, stack.layers);
            assert!(repair(&mut stack, &picture, &anchors));
            colour(&stack, "irides", inside[0])[2]
        };
        assert!((shaded(1.0, false) - IRIS[2]).abs() < 6.0);
        let [faint, full] = [0.25, 1.0].map(|opacity| shaded(opacity, true));
        assert!(full < 110.0 && faint > 165.0, "{faint} {full}");
    }

    #[test]
    fn a_large_eye_keeps_its_texels() {
        let cells = Cells::over(&Rect::new(0.0, 0.0, 800.0, 400.0), 0.0, 2.0);
        assert!(cells.fine == 2.0);
        assert!(Cells::over(&Rect::new(0.0, 0.0, 80.0, 40.0), 0.0, 2.0).fine > 4.0);
    }

    #[test]
    fn a_whole_eye_and_one_that_lacks_a_part_stay_as_they_are() {
        let stays = |mut stack: Stack, picture: &Rgb8, anchors: &Anchors| {
            let given = stack.clone();
            !repair(&mut stack, picture, anchors) && stack == given
        };
        let (whole, picture, anchors) = figure(0.0, false);
        assert!(stays(whole, &picture, &anchors));

        let (cut, picture, anchors) = figure(0.0, true);
        for tag in ["eyelash-l", "eye-aperture-l", "eyewhite-l", "irides-l"] {
            let mut stack = cut.clone();
            stack.layers.retain(|layer| layer.tag != tag);
            assert!(stays(stack, &picture, &anchors), "without {tag}");
        }
        // A strand that is not on the eye's own layers breaks its lash.
        let mut parted = cut.clone();
        hide(&mut parted, -10.0..-7.0);
        assert!(stays(parted, &picture, &anchors));
        // Nothing would hide the white behind the lids.
        let mut bare = cut;
        for layer in &mut bare.layers {
            layer.masks.clear();
        }
        assert!(stays(bare, &picture, &anchors));
    }
}
