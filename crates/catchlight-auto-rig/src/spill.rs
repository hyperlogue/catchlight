//! Takes off the back hair what the drawing does not show. It is often
//! supplied as a whole view from behind, and sticks out here and there around
//! the hair before it.

use glam::{DVec2, dvec2};

use crate::grid::{Gray, Grid, Mask, Rgb8};
use crate::ops::cv::{self, Border};
use crate::ops::label::label;
use crate::ops::morph::{dilate, erode, square};
use crate::ops::{par, sample};
use crate::rig::layers::{Layer, SOLID, onto, premultiplied};

/// Pixels by which the layers and the drawing may lie apart.
const APART: isize = 3;
/// How far a color has to differ to tell hair from what lies around it, for
/// each pixel by itself and with that much room to look for it.
const RIM: f32 = 0.06;
const CONTRAST: f32 = 0.12;
/// The share of that contrast by which the drawing has to miss the hair.
const MISS: f32 = 0.6;
/// The share of the hair in view that has to be missing to tell that the
/// layer was made up. Hair that is drawn may still lie a little apart.
const MADE_UP: f64 = 0.3;
/// How far under other hair it goes along with what shows, in face widths. It
/// would come out there as the head turns.
const BENEATH: f64 = 0.07;
/// The least pixels of a loose piece, and the share that settles it.
const LEAST: usize = 6;
const MOST: f64 = 0.6;

fn differ(a: [f32; 3], b: [f32; 3]) -> f32 {
    let steps = a.iter().zip(b).map(|(a, b)| (a - b).abs());
    steps.fold(0.0, f32::max)
}

fn grown(mask: &Mask, by: usize) -> Mask {
    dilate(mask, &square(3), by)
}

/// How a pixel of hair compares with the drawing.
#[derive(Clone, Copy, Default, PartialEq)]
struct Fit {
    /// The hair from the background, the drawing from the hair and from the
    /// background, and the hair from the closest color drawn near it.
    contrast: f32,
    own: f32,
    around: f32,
    near: f32,
}

impl Fit {
    fn missing(self) -> bool {
        let clear = self.contrast > CONTRAST && self.near > MISS * self.contrast;
        let like_around = self.own > 0.05 && self.own > 1.5 * self.around;
        clear || like_around && self.near > 0.02 && self.contrast > 0.04
    }

    fn missing_here(self) -> bool {
        self.contrast > RIM && self.own > (MISS * self.contrast).max(self.around)
    }

    fn drawn(self) -> bool {
        self.near <= (0.4 * self.contrast).max(0.03) && self.own <= self.around + 0.02
    }
}

/// `layers` go from back to front.
pub fn trim(layers: &mut [Layer], drawing: &Rgb8) {
    let Some(at) = layers
        .iter()
        .position(|l| l.tag == "back hair" && l.plain())
    else {
        return;
    };
    let (height, width) = drawing.shape();
    let [x, y, w, h] = layers[at].place;
    let reach = 4.0 * APART as f64;
    let end = |v: f64, n: usize| v.clamp(0.0, n as f64) as usize;
    let (x0, x1) = (end(x - reach, width), end((x + w + reach).ceil(), width));
    let (y0, y1) = (end(y - reach, height), end((y + h + reach).ceil(), height));
    let (rows, columns) = (y1.saturating_sub(y0), x1.saturating_sub(x0));
    if rows == 0 || columns == 0 {
        return;
    }
    let place = [x0 as f64, y0 as f64, columns as f64, rows as f64];
    let size = (rows, columns);
    let mut covers: Vec<&Layer> = layers[at + 1..].iter().filter(|l| l.plain()).collect();
    covers.retain(|layer| {
        let [left, top, w, h] = layer.place;
        left < x1 as f64 && left + w > x0 as f64 && top < y1 as f64 && top + h > y0 as f64
    });
    let alphas = par::map(&covers, |layer| {
        onto(&layer.alpha, layer.place, place, size)
    });
    let most = |hair: bool| {
        let layers = covers.iter().zip(&alphas);
        let layers: Vec<_> = layers
            .filter(|(layer, _)| layer.tag.contains("hair") == hair)
            .collect();
        Grid::par_from_fn(rows, columns, |y, x| {
            let alphas = layers.iter().map(|(_, alpha)| alpha[(y, x)]);
            alphas.fold(0.0, f32::max)
        })
    };
    let (locks, other) = par::join(|| most(true), || most(false));
    let cover = locks.zip(&other, |a, b| a.max(*b));
    if !shown_in(drawing, &covers, &alphas, (y0, x0)) {
        return;
    }
    let hair = onto(
        &premultiplied(&layers[at].image),
        layers[at].place,
        place,
        size,
    );
    let shown = hair.zip(&cover, |hair, &cover| hair[3] > 0.1 && cover < 0.5);
    let free = hair.zip(&cover, |hair, cover| hair[3].max(*cover) < 0.02);
    let free = erode(&free, &square(3), 1);
    if !shown.any() || !free.any() {
        return;
    }
    // Between hair and skin it closes the cracks of the cut.
    let bits = label(&shown, true);
    let open = bits.counts(&grown(&free, APART as usize));
    let beside = bits.counts(&grown(&other.map(|&a| a > 0.5), 1));
    let loose = bits.mask_where(|bit| open[bit - 1] > 0 || beside[bit - 1] == 0);

    let fits = compared(&hair, &loose, &free, |y, x| {
        drawing[(y0 + y, x0 + x)].map(|v| f32::from(v) / 255.0)
    });
    // Along other hair the drawing shows hair in any case.
    let clear = sample::distance(&cover.map(|&cover| cover < 0.5));
    let clear = loose.zip(&clear, |&loose, &clear| loose && clear > APART as f64);
    let pieces = label(&clear, true);
    let areas = pieces.areas();
    let share = |test: fn(Fit) -> bool| {
        let counts = pieces.counts(&fits.map(|&fit| test(fit)));
        let shares = counts.iter().zip(&areas);
        let shares = shares.map(|(&count, &area)| count as f64 / area as f64);
        shares.collect::<Vec<_>>()
    };
    let missing = share(Fit::missing);
    let missing = (0..pieces.count).filter(|&i| areas[i] >= LEAST && missing[i] > MOST);
    let missing: usize = missing.map(|i| areas[i]).sum();
    let rim = loose.and_not(&clear);
    let rim = rim.zip(&fits, |&rim, fit| rim && fit.missing_here());
    if ((missing + rim.count()) as f64) < MADE_UP * shown.count() as f64 {
        return;
    }
    let drawn = share(Fit::drawn);
    let drawn = pieces.mask_where(|piece| drawn[piece - 1] >= 0.5);
    let gone = loose.and_not(&grown(&drawn, 2 * APART as usize));
    // A little more, for the soft edges.
    let soft = cover.map(|&cover| cover < 0.98);
    let face = layers.iter().find(|l| l.tag == "face" && l.plain());
    let face = face
        .and_then(|face| face.bbox(SOLID))
        .map_or(0.0, |face| face.w());
    let beneath = locks.zip(&other, |&locks, &other| locks > 0.5 && other < 0.5);
    let beneath = beneath.and(&grown(&gone, (BENEATH * face) as usize));
    // What stays in view needs its soft edge.
    let stays = grown(&shown.and_not(&gone), APART as usize);
    let beneath = beneath.and_not(&stays);
    let gone = gone.or(&grown(&gone, 2).and(&soft)).or(&beneath).to_gray();
    take_out(&mut layers[at], &gone, dvec2(x0 as f64, y0 as f64));
}

/// Takes the paint out of a layer that is `gone`, in pixels of the drawing from
/// `corner` on.
fn take_out(layer: &mut Layer, gone: &Gray, corner: DVec2) {
    let mut image = layer.image.clone();
    for (y, x, pixel) in image.cells_mut() {
        if pixel[3] > 0 {
            let p = layer.centre(y, x) - corner - 0.5;
            let keep = 1.0 - cv::bilinear(gone, p.x, p.y);
            pixel[3] = (f32::from(pixel[3]) * keep).round() as u8;
        }
    }
    layer.repaint(image);
}

/// Whether the drawing has the layers in front of the hair at all. `alphas`
/// start at `corner` of it.
fn shown_in(drawing: &Rgb8, layers: &[&Layer], alphas: &[Gray], (y0, x0): (usize, usize)) -> bool {
    let (rows, columns) = alphas.first().map_or((0, 0), Grid::shape);
    let (mut like, mut all) = (0, 0);
    for y in (0..rows).step_by(4) {
        for x in (0..columns).step_by(4) {
            let mut from_front = layers.iter().zip(alphas).rev();
            let top = from_front.find(|(_, alpha)| alpha[(y, x)] > 0.02);
            let Some((layer, _)) = top.filter(|(_, alpha)| alpha[(y, x)] > 0.98) else {
                continue;
            };
            let (y, x) = (y0 + y, x0 + x);
            let p = layer.to_texel(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            let row = (p.y as usize).min(layer.image.h() - 1);
            let column = (p.x as usize).min(layer.image.w() - 1);
            let [r, g, b, _] = layer.image[(row, column)];
            let unit = |color: [u8; 3]| color.map(|v| f32::from(v) / 255.0);
            all += 1;
            like += usize::from(differ(unit([r, g, b]), unit(drawing[(y, x)])) < CONTRAST);
        }
    }
    2 * like >= all
}

/// Compares the `loose` hair with the drawing, whose background is known
/// where it is `free`.
fn compared(
    hair: &Grid<[f32; 4]>,
    loose: &Mask,
    free: &Mask,
    drawn: impl Fn(usize, usize) -> [f32; 3] + Sync,
) -> Grid<Fit> {
    let (rows, columns) = loose.shape();
    let ground = Grid::par_from_fn(rows, columns, |y, x| {
        if free[(y, x)] {
            let [r, g, b] = drawn(y, x);
            [r, g, b, 1.0]
        } else {
            [0.0; 4]
        }
    });
    let ground = cv::gaussian_blur(&ground, 5.0, Border::Reflect101);
    let (_, nearest) = sample::nearest(&free.not());
    Grid::par_from_fn(rows, columns, |y, x| {
        if !loose[(y, x)] {
            return Fit::default();
        }
        let [r, g, b, a] = hair[(y, x)];
        let hair = [r, g, b].map(|v| v / a);
        let [r, g, b, share] = ground[nearest[(y, x)]];
        let ground = [r, g, b].map(|v| v / share.max(1e-3));
        let mut near = f32::INFINITY;
        for dy in -APART..=APART {
            for dx in -APART..=APART {
                let there = y.checked_add_signed(dy).zip(x.checked_add_signed(dx));
                let there = there.filter(|&(y, x)| y < rows && x < columns);
                if let Some((y, x)) = there.filter(|_| dy * dy + dx * dx <= APART * APART + 1) {
                    near = near.min(differ(hair, drawn(y, x)));
                }
            }
        }
        let here = drawn(y, x);
        Fit {
            contrast: differ(ground, hair),
            own: differ(here, hair),
            around: differ(here, ground),
            near,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    const HAIR: [u8; 3] = [140, 80, 50];
    const WALL: [u8; 3] = [230, 220, 190];

    fn block(name: &str, [x, y, w, h]: [usize; 4]) -> Layer {
        let [r, g, b] = HAIR;
        let place = [x as f64, y as f64, w as f64, h as f64];
        Layer::new(name, place, Rgba8::new(h, w, [r, g, b, 255]))
    }

    /// Front hair with a spike and a strand of the back hair beside it, of
    /// which the drawing shows the front hair and the strand. A face lies
    /// below them.
    fn trimmed() -> Layer {
        let mut back = block("back hair", [30, 30, 90, 60]);
        for (y, x, pixel) in back.image.cells_mut() {
            let spike = (10..16).contains(&y);
            let strand = (40..44).contains(&y);
            if x >= 50 && !(spike && x < 65 || strand) {
                pixel[3] = 0;
            }
        }
        back.alpha = back.image.alpha_unit();
        let face = block("face", [30, 100, 100, 20]);
        let front = block("front hair", [30, 30, 50, 60]);
        let drawing = Rgb8::from_fn(120, 160, |y, x| {
            let front = (30..90).contains(&y) && (30..80).contains(&x);
            let face = y >= 100 && (30..130).contains(&x);
            // The strand is drawn a pixel off.
            let strand = (71..75).contains(&y) && (80..120).contains(&x);
            if front || face || strand { HAIR } else { WALL }
        });
        let mut layers = [back, face, front];
        trim(&mut layers, &drawing);
        let [back, ..] = layers;
        back
    }

    #[test]
    fn back_hair_the_drawing_does_not_show_is_taken_off() {
        let back = trimmed();
        assert!(back.sample(dvec2(88.0, 43.0)) < 0.01);
        // It would come out from under the front hair as the head turns.
        assert!(back.sample(dvec2(77.0, 43.0)) < 0.01);
    }

    #[test]
    fn a_drawn_strand_and_hidden_hair_stay() {
        let back = trimmed();
        assert!(back.sample(dvec2(100.0, 72.0)) > 0.99);
        assert!(back.sample(dvec2(60.0, 43.0)) > 0.99);
    }

    #[test]
    fn hair_that_is_drawn_for_the_most_part_stays_whole() {
        // A curl beside it that the drawing has elsewhere.
        let back = Layer::new(
            "back hair",
            [20.0, 20.0, 100.0, 80.0],
            Rgba8::from_fn(80, 100, |_, x| {
                let [r, g, b] = HAIR;
                [r, g, b, if (60..90).contains(&x) { 0 } else { 255 }]
            }),
        );
        let mut layers = [back];
        let before = layers[0].image.clone();
        let drawn = |y, x| (20..100).contains(&y) && (20..80).contains(&x);
        let drawing = Rgb8::from_fn(120, 160, |y, x| if drawn(y, x) { HAIR } else { WALL });
        trim(&mut layers, &drawing);
        assert!(layers[0].image == before);
    }

    #[test]
    fn hair_in_a_crack_beside_skin_stays() {
        let crack = |name: &str, [r, g, b]: [u8; 3]| {
            let image = Rgba8::from_fn(60, 60, |y, x| {
                let open = (28..32).contains(&x) && (10..50).contains(&y);
                [r, g, b, if open { 0 } else { 255 }]
            });
            Layer::new(name, [30.0, 30.0, 60.0, 60.0], image)
        };
        let mut layers = [block("back hair", [30, 30, 60, 60]), crack("face", WALL)];
        let before = layers[0].image.clone();
        trim(&mut layers, &Rgb8::new(120, 160, WALL));
        assert!(layers[0].image == before);
    }

    #[test]
    fn a_drawing_of_something_else_changes_nothing() {
        let mut layers = [
            block("back hair", [30, 30, 90, 60]),
            block("front hair", [30, 30, 50, 60]),
        ];
        let before = layers[0].image.clone();
        trim(&mut layers, &Rgb8::new(120, 160, WALL));
        assert!(layers[0].image == before);
    }

    #[test]
    fn a_drawing_without_a_background_to_tell_from_keeps_it() {
        let mut layers = [block("back hair", [30, 30, 60, 60])];
        let before = layers[0].image.clone();
        trim(&mut layers, &Rgb8::new(120, 160, HAIR));
        assert!(layers[0].image == before);
    }
}
