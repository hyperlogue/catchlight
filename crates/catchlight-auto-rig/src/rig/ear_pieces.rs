//! A drawing split into parts can leave some of an ear with the face or the
//! neck, and some of the neck with an ear, where it would stay behind as the
//! ear moves. A head drawn from the side is often cut up like that. The drawing
//! looks the same once each bit is with its own.

use glam::dvec2;

use super::layers::{Layer, Rect, onto, premultiplied};
use crate::grid::{Gray, Grid, Mask, Window};
use crate::layers::Place;
use crate::ops::color::luma;
use crate::ops::filter::grey_closing;
use crate::ops::label::{Labels, claim, label, runs};
use crate::ops::math::{median_rgb, smoothstep_f32};
use crate::ops::mesh::convex_hull;
use crate::ops::morph::{close, dilate, ellipse, erode, fill_holes, open, square};
use crate::ops::pil::fill_convex_polygon;
use crate::ops::resample::{self, gaussian};
use crate::ops::{par, sample};

/// The most any colour differs in a copy.
const ALIKE: f32 = 0.06;
/// The least share of a bit that has to be a copy, and the most that shows of
/// a stray line.
const MOST: f64 = 0.6;
const SHOWN: f64 = 0.5;
/// What lies under this much alpha is out of view.
const VEILED: f32 = 0.9;
/// How much a cell of the drawing may change, and the most that do, in square
/// face widths.
const TEAR: f32 = 0.12;
const TORN: f64 = 0.0005;
/// In face widths: half of what joins an ear to a neck at most, how far a copy
/// may stick out from the ear, and half of the width of a stray line.
const LOBE: f64 = 0.035;
const AROUND: f64 = 0.12;
pub(super) const LINE: f64 = 0.012;
/// The most of the face that is found in an ear, in square face widths, and
/// over how many face widths the skin beside it fades out.
const NOTCH: f64 = 0.01;
const FADE: f64 = 0.05;
/// How much darker than its surroundings an outline is.
const DARK: f64 = 0.12;
/// How far a cut is evened out, in cells.
const EVEN: f64 = 1.5;

pub(super) type Paint = Grid<[f32; 4]>;

pub(super) fn over(top: [f32; 4], below: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|c| top[c] + below[c] * (1.0 - top[3]))
}

fn solid(paint: &Paint, least: f32) -> Mask {
    paint.map(|pixel| pixel[3] > least)
}

/// Where both are opaque and of one colour.
fn alike(a: &Paint, b: &Paint) -> Mask {
    a.zip(b, |a, b| {
        let near = |c: usize| (a[c] / a[3] - b[c] / b[3]).abs() < ALIKE;
        a[3].min(b[3]) > 0.98 && (0..3).all(near)
    })
}

fn largest(found: &Labels) -> usize {
    let areas = found.areas();
    let most = areas.iter().enumerate().max_by_key(|(_, area)| **area);
    most.map_or(0, |(at, _)| at + 1)
}

/// One layer laid out over the shared cells, and which of these changed.
#[derive(Clone)]
struct Skin {
    at: usize,
    paint: Paint,
    changed: Mask,
}

impl Skin {
    fn set(&mut self, on: &Mask, pixel: impl Fn((usize, usize)) -> [f32; 4]) {
        for at in on.points() {
            self.paint[at] = pixel(at);
            self.changed[at] = true;
        }
    }

    /// `on` goes to `other`, laid over what that has there or beneath it.
    fn hand(&mut self, other: &mut Self, on: &Mask, above: bool) {
        for at in on.points() {
            let (own, held) = (self.paint[at], other.paint[at]);
            other.paint[at] = if above {
                over(own, held)
            } else {
                over(held, own)
            };
            other.changed[at] = true;
        }
        self.set(on, |_| [0.0; 4]);
    }

    /// Fills the dip in coverage where two soft edges met at `joint`, up to
    /// `wide` cells across.
    fn mend(&mut self, joint: &Mask, wide: usize) {
        let full = grey_closing(&self.paint.map(|pixel| pixel[3]), &square(wide | 1));
        // Faint paint has next to no color of its own.
        let nearest = sample::nearest_cell(&self.paint.map(|pixel| pixel[3] <= 0.5));
        let color = |pixel: [f32; 4]| pixel.map(|v| v / pixel[3].max(1e-3));
        for at in joint.points() {
            let [.., alpha] = self.paint[at];
            if alpha > 0.0 && full[at] > alpha {
                let sure = smoothstep_f32(alpha / 0.5);
                let near = color(self.paint[nearest[at]]);
                let own = color(self.paint[at]);
                self.paint[at] = std::array::from_fn(|c| match c {
                    3 => full[at],
                    _ => full[at] * (own[c] * sure + near[c] * (1.0 - sure)),
                });
                self.changed[at] = true;
            }
        }
    }
}

/// Moves what each ear has in the face and the neck to its own layer, and
/// takes the neck and the face out of it.
pub fn gather(layers: &mut Vec<Layer>) {
    super::ear_cut::cut(layers);
    let find = |tag: &str| layers.iter().position(|l| l.tag == tag && l.plain());
    let (Some(neck), Some(face)) = (find("neck"), find("face")) else {
        return;
    };
    let ears = ["ears-l", "ears-r"].iter().filter_map(|tag| find(tag));
    let ears: Vec<_> = ears.filter(|&ear| neck < ear && ear < face).collect();
    let frame = ears.iter().chain([&neck, &face]).map(|&at| {
        let [x, y, w, h] = layers[at].place;
        Rect::new(x, y, x + w, y + h)
    });
    let Some(frame) = frame
        .reduce(|a, b| a.union(&b))
        .filter(|_| !ears.is_empty())
    else {
        return;
    };
    let fine = layers[neck].texels_per_unit().min_element().clamp(0.5, 2.0);
    let fine = fine.min(1600.0 / frame.w().max(frame.h()));
    let shape = [frame.h(), frame.w()].map(|side| (side * fine).ceil().max(1.0) as usize);
    let (h, w) = (shape[0], shape[1]);
    let place = [frame.x0, frame.y0, w as f64 / fine, h as f64 / fine];
    let read = |at: usize| Skin {
        at,
        paint: onto(
            &premultiplied(&layers[at].image),
            layers[at].place,
            place,
            (h, w),
        ),
        changed: Mask::new(h, w, false),
    };
    let above = |at: usize, but: &[usize]| -> Gray {
        let above = (at + 1..layers.len()).filter(|at| layers[*at].plain() && !but.contains(at));
        let above: Vec<_> = above.map(|at| &layers[at]).collect();
        let above = par::map(&above, |l| onto(&l.alpha, l.place, place, (h, w)));
        Grid::par_from_fn(h, w, |y, x| {
            above.iter().map(|alpha| alpha[(y, x)]).fold(0.0, f32::max)
        })
    };
    let (mut neck, mut face) = par::join(|| read(neck), || read(face));
    let hidden = above(neck.at, &[]);
    let bits = label(&solid(&face.paint, 0.02), true);
    let main = largest(&bits);
    let Some(width) = bits.windows().get(main.wrapping_sub(1)).map(Window::w) else {
        return;
    };
    let cells = |share: f64| ((share * width as f64).round() as usize).max(2);

    let look = |skins: &[&Skin]| -> Paint {
        Grid::par_from_fn(h, w, |y, x| {
            let below = |sum, skin: &&Skin| over(sum, skin.paint[(y, x)]);
            skins.iter().fold([0.0; 4], below)
        })
    };
    let cover = above(neck.at, &[ears.clone(), vec![face.at]].concat());
    let mut done = Vec::new();
    for ear in ears {
        let veil = above(ear, &[]);
        let mut ear = read(ear);
        if !solid(&ear.paint, 0.5).any() {
            continue;
        }
        let before = [face.clone(), ear.clone(), neck.clone()];
        fill_notches(
            &mut ear,
            &mut face,
            cells(FADE),
            NOTCH * (width * width) as f64,
        );
        shed(&mut ear, &mut neck, cells(LOBE), cells(LINE));
        drop_chips(&mut ear, &veil);
        take_tips(&mut ear, &mut face);
        drop_copy(&mut ear, &mut neck, &face, &veil, [AROUND, LINE].map(cells));
        let (was, now) = (look(&before.each_ref()), look(&[&face, &ear, &neck]));
        let torn = Mask::from_fn(h, w, |y, x| {
            let (a, b, open) = (was[(y, x)], now[(y, x)], 1.0 - cover[(y, x)]);
            (0..4).any(|c| (a[c] - b[c]).abs() * open > TEAR)
        });
        if torn.count() as f64 > TORN * (width * width) as f64 {
            [face, ear, neck] = before;
        }
        done.push(ear);
    }
    tidy(&mut neck, &hidden, cells(LINE));
    done.extend([neck, face]);
    for skin in done.iter().filter(|skin| skin.changed.any()) {
        write(&mut layers[skin.at], skin, place, fine);
    }
}

/// Takes off the ear what is a strip of the neck, and scraps.
fn shed(ear: &mut Skin, neck: &mut Skin, lobe: usize, line: usize) {
    let on = solid(&ear.paint, 0.5);
    let cores = label(&erode(&on, &ellipse(lobe), 1), true);
    let cores = if cores.count == 0 {
        label(&on, true)
    } else {
        cores
    };
    let (areas, windows) = (cores.areas(), cores.windows());
    let most = areas.iter().copied().max().unwrap_or(0);
    // A strip of the neck can be the largest, but it lies below the ear.
    let large = (1..=cores.count).filter(|core| 3 * areas[core - 1] >= most);
    let own = large.min_by_key(|core| windows[core - 1].y0).unwrap_or(0);
    let main = cores.mask_where(|core| 10 * areas[core - 1] > most);
    let same = alike(&neck.paint, &ear.paint);
    let opaque = solid(&ear.paint, 0.98);
    // They part at the narrowest place or at the outline of the lobe, which
    // is its own.
    let drawn = lines(&ear.paint, line);
    let held = ear.paint.map(|pixel| pixel[3] > 0.0);
    let wide = 2.0 * lobe as f64;
    let toll = sample::inset(&held).zip(&drawn, |&deep, &dark| {
        (16.0 * (wide - deep + wide * dark).max(0.0)) as u32
    });
    let seeds = cores.map.zip(&main, |&core, &on| if on { core } else { 0 });
    let parts = claim(&seeds, &toll, &held);
    let outline = dilate(&parts.map(|&name| name as usize == own), &ellipse(line), 1);
    let outline = outline.zip(&drawn, |&near, &dark| near && dark > DARK);
    let parts = parts.zip(&outline, |&name, &on| if on { own as u32 } else { name });
    let mut goes = Mask::new(on.h(), on.w(), false);
    for core in (1..=cores.count).filter(|&core| core != own) {
        let part = parts.map(|&name| name as usize == core);
        let all = part.and(&opaque).count().max(1);
        if part.and(&same).count() as f64 > MOST * all as f64 {
            goes = goes.or(&part);
        }
    }
    // A line of the neck that runs into the outline would stay on it as a nub.
    let kept = parts.map(|&name| name > 0).and_not(&goes);
    let nubs = kept.and_not(&open(&kept, &ellipse(line), 1));
    let goes = goes.or(&nubs.and(&dilate(&goes, &ellipse(2 * line), 1)));
    // The cut runs evenly along the outline. What is soft of the ear there
    // lies on the same paint.
    let kept = parts.map(|&name| if name > 0 { 1.0 } else { 0.0 });
    let kept = kept.zip(&goes, |&kept: &f32, &goes| if goes { 0.0 } else { kept });
    let near = |of: &Gray| gaussian(of, EVEN);
    let (all, kept) = (near(&held.to_gray()), near(&kept));
    let joint = dilate(&goes, &square(3), 3).and(&held);
    let paint = ear.paint.clone();
    ear.hand(neck, &joint, true);
    ear.set(&joint, |at| {
        let share = smoothstep_f32(2.0 * kept[at] / all[at].max(1e-3) - 0.5);
        paint[at].map(|v| v * share)
    });
    let bits = label(&solid(&ear.paint, 0.02), true);
    let Some(whole) = cores.mask(own).points().first().map(|&at| bits.map[at]) else {
        return;
    };
    let on_neck = bits.counts(&solid(&neck.paint, 0.5).or(&joint));
    let areas = bits.areas();
    let scraps = bits.mask_where(|bit| {
        bit != whole as usize && on_neck[bit - 1] as f64 > 0.5 * areas[bit - 1] as f64
    });
    ear.hand(neck, &scraps, true);
}

/// How much darker each cell is than what surrounds it, in lines up to twice
/// as wide as `line`.
pub(super) fn lines(paint: &Paint, line: usize) -> Grid<f64> {
    let light = paint.map(|&[r, g, b, a]| f64::from(luma([r, g, b].map(|v| v + 1.0 - a))));
    let clear = grey_closing(&light, &ellipse(line));
    clear.zip(&light, |clear, light| clear - light)
}

/// Takes small loose bits off an ear that the drawing hides.
fn drop_chips(ear: &mut Skin, veil: &Gray) {
    let bits = label(&solid(&ear.paint, 0.02), true);
    let areas = bits.areas();
    let most = areas.iter().copied().max().unwrap_or(0);
    let shown = bits.counts(&veil.map(|&veil| veil < VEILED));
    let chips = bits.mask_where(|bit| {
        let area = areas[bit - 1];
        10 * area < most && 20 * shown[bit - 1] < area
    });
    ear.set(&chips, |_| [0.0; 4]);
}

/// Loose bits of the face beside an ear are part of it.
fn take_tips(ear: &mut Skin, face: &mut Skin) {
    let bits = label(&solid(&face.paint, 0.02), true);
    if bits.count < 2 {
        return;
    }
    let main = largest(&bits);
    let touched = bits.counts(&dilate(&solid(&ear.paint, 0.5), &square(3), 4));
    let tips = bits.mask_where(|bit| bit != main && touched[bit - 1] > 0);
    let beside = |on: &Mask| dilate(on, &square(3), 2);
    let joint = beside(&solid(&ear.paint, 0.0)).and(&beside(&tips));
    face.hand(ear, &tips, true);
    ear.mend(&joint, 5);
}

/// A small piece of an ear's layer that fills a notch in the outline of the
/// face is skin that was cut off along the hair.
fn fill_notches(ear: &mut Skin, face: &mut Skin, wide: usize, most: f64) {
    let bits = label(&solid(&ear.paint, 0.02), true);
    let faces = label(&solid(&face.paint, 0.5), true);
    let rim = faces.mask(largest(&faces));
    let rim = rim.and_not(&erode(&rim, &square(3), 1)).points();
    let rim: Vec<_> = rim
        .into_iter()
        .map(|(y, x)| dvec2(x as f64, y as f64))
        .collect();
    let hull = convex_hull(&rim).into_iter();
    let hull: Vec<_> = hull.map(|i| (rim[i].x as i32, rim[i].y as i32)).collect();
    let mut within = ear.changed.map(|_| false);
    fill_convex_polygon(&mut within, &hull, true);
    let (areas, within) = (bits.areas(), bits.counts(&within));
    let notches = bits.mask_where(|bit| {
        let area = areas[bit - 1] as f64;
        area < most && within[bit - 1] as f64 > 0.9 * area
    });
    if notches.any() {
        // The main piece stays too, to tell on which side an ear is.
        let mut copy = ear.clone();
        copy.hand(face, &notches, false);
        let main = bits.mask(largest(&bits));
        ear.set(&notches.and_not(&main), |_| [0.0; 4]);
        // The skin above often fades out towards it.
        face.mend(&dilate(&notches, &square(3), wide), 2 * wide);
    }
}

/// Takes the copy of an ear off the neck, with what of the face it repeats
/// beside it.
fn drop_copy(
    ear: &mut Skin,
    neck: &mut Skin,
    face: &Skin,
    veil: &Gray,
    [around, line]: [usize; 2],
) {
    let on = solid(&ear.paint, 0.5);
    let both = solid(&neck.paint, 0.5).and(&on);
    let parts = label(&both, true);
    let same = parts.counts(&alike(&neck.paint, &ear.paint));
    let opaque = solid(&neck.paint, 0.98).and(&solid(&ear.paint, 0.98));
    let opaque = parts.counts(&opaque);
    let seeds = parts.mask_where(|part| {
        let (same, all) = (same[part - 1], opaque[part - 1]);
        all >= 8 && same as f64 > MOST * all as f64
    });
    let Some(own) = on.bounds().filter(|_| seeds.any()) else {
        return;
    };
    let (h, w) = on.shape();
    let window = own.grown(around, (h, w));
    let near = Mask::from_fn(h, w, |y, x| {
        (window.y0..own.y1).contains(&y) && (window.x0..window.x1).contains(&x)
    });
    let held = solid(&neck.paint, 0.02).and(&near);
    // What shows of it at rest is its own.
    let like = alike(&neck.paint, &face.paint).and(&near);
    let like = like.zip(veil, |&on, &veil| on && veil > 0.5).or(&seeds);
    let like = close(&like, &square(3), 2).and(&held).or(&seeds);
    let found = label(&like, true);
    let seeded = found.counts(&seeds);
    let copy = found.mask_where(|part| seeded[part - 1] > 0);
    let body = open(&solid(&neck.paint, 0.5), &ellipse(3), 1);
    let rim = Mask::from_fn(h, w, |y, x| {
        let at = (y, x);
        let beside = ear.paint[at][3].max(face.paint[at][3]) > 0.02 || !body[at];
        neck.paint[at][3] > 0.0 && beside
    });
    let copy = copy.or(&dilate(&copy, &square(3), 2).and(&rim));
    let shown = copy.zip(veil, |&copy, &veil| copy && veil < VEILED);
    neck.hand(ear, &shown, false);
    neck.set(&copy, |_| [0.0; 4]);
    // What is left of it beyond is hidden.
    let bits = label(&solid(&neck.paint, 0.02), true);
    let main = largest(&bits);
    let beside = bits.counts(&dilate(&copy, &square(3), 2));
    let left = bits.mask_where(|bit| bit != main && beside[bit - 1] > 0);
    let shown = left.zip(veil, |&left, &veil| left && veil < VEILED);
    neck.hand(ear, &shown, false);
    neck.set(&left, |_| [0.0; 4]);
    raise(neck, veil, &copy, &own, line);
}

/// Carries the neck on up beneath an ear that had a `copy` on it, no wider than
/// it is just below.
fn raise(neck: &mut Skin, veil: &Gray, copy: &Mask, ear: &Window, line: usize) {
    let (h, w) = copy.shape();
    let below = ear.y1.min(h - 1)..(ear.y1 + 2 * line).min(h);
    let tone = |x| {
        median_rgb(
            &below
                .clone()
                .map(|y| neck.paint[(y, x)])
                .collect::<Vec<_>>(),
        )
    };
    let tones: Vec<_> = (0..w).map(tone).collect();
    let wide: Vec<_> = tones.iter().map(|tone| tone[3] > 0.5).collect();
    let Some(throat) = runs(&wide).into_iter().max_by_key(ExactSizeIterator::len) else {
        return;
    };
    let right = ear.x0 + ear.x1 > throat.start + throat.end;
    // Shoulders are wider.
    if (right && throat.end > ear.x1) || (!right && throat.start < ear.x0) {
        return;
    }
    let above = |test: &dyn Fn((usize, usize)) -> bool| {
        Mask::from_fn(h, w, |y, x| y < ear.y1 && test((y, x)))
    };
    let within = above(&|at| copy[at] && throat.contains(&at.1));
    let beside = above(&|at| {
        let out = if right {
            at.1 >= throat.end
        } else {
            at.1 < throat.start
        };
        out && neck.paint[at][3] > 0.0 && veil[at] >= VEILED
    });
    neck.set(&within, |(_, x)| tones[x]);
    neck.set(&beside, |_| [0.0; 4]);
}

/// Takes stray lines and loose bits off the neck that all but lie hidden, and
/// closes the pinholes an ear left there.
fn tidy(neck: &mut Skin, hidden: &Gray, line: usize) {
    let on = solid(&neck.paint, 0.02);
    let body = dilate(&open(&on, &ellipse(line), 1), &ellipse(line + 1), 1);
    let (lines, bits) = (label(&on.and_not(&body), true), label(&on, true));
    let areas = lines.areas();
    let main = largest(&bits);
    let shown = neck.paint.zip(hidden, |pixel, &a| pixel[3] * (1.0 - a));
    let held = neck.paint.map(|pixel| pixel[3]);
    let stray = |found: &Labels, least: &dyn Fn(usize) -> bool| {
        let (shown, all) = (found.sums(&shown), found.sums(&held));
        found.mask_where(|bit| least(bit) && shown[bit - 1] < SHOWN * all[bit - 1])
    };
    let lines = stray(&lines, &|bit| areas[bit - 1] < 12 * line * line);
    let bits = stray(&bits, &|bit| bit != main);
    neck.set(&lines.or(&bits), |_| [0.0; 4]);

    let body = solid(&neck.paint, 0.98);
    let holes = label(&fill_holes(&body).and_not(&body), true);
    let areas = holes.areas();
    let holes = holes.mask_where(|hole| areas[hole - 1] < 12 * line * line);
    let holes = holes.zip(hidden, |&hole, &a| hole && a >= VEILED);
    let nearest = sample::nearest_cell(&body.not());
    let paint = neck.paint.clone();
    neck.set(&holes, |at| paint[nearest[at]]);
}

/// Puts the changed cells back, on more texels if need be.
fn write(layer: &mut Layer, skin: &Skin, place: Place, fine: f64) {
    let filled = skin
        .changed
        .zip(&skin.paint, |&on, pixel| on && pixel[3] > 0.0);
    if let Some(filled) = filled.bounds() {
        let corner = dvec2(place[0], place[1]) + dvec2(filled.x0 as f64, filled.y0 as f64) / fine;
        let size = dvec2(filled.w() as f64, filled.h() as f64) / fine;
        *layer = layer.covering([corner.x, corner.y, size.x, size.y]);
    }
    let texels = layer.texels_per_unit();
    let (h, w) = skin.paint.shape();
    let corner = dvec2(layer.place[0] - place[0], layer.place[1] - place[1]);
    // The faint rim of what went is in no cell.
    let near = dilate(&skin.changed, &square(3), 1);
    let rim = near.zip(&skin.paint, |&near, pixel| near && pixel[3] <= 0.0);
    for (y, x, pixel) in layer.image.cells_mut() {
        let cell = (corner + dvec2(x as f64 + 0.5, y as f64 + 0.5) / texels) * fine;
        if cell.min_element() < 0.0 || cell.y >= h as f64 || cell.x >= w as f64 {
            continue;
        }
        let at = (cell.y as usize, cell.x as usize);
        if skin.changed[at] || rim[at] {
            let [r, g, b, a] = resample::bilinear(&skin.paint, cell.x - 0.5, cell.y - 0.5);
            let full = a.max(1e-4);
            *pixel = [r / full, g / full, b / full, a]
                .map(|v| (255.0 * v + 0.5).clamp(0.0, 255.0) as u8);
        }
    }
    layer.alpha = layer.image.alpha_unit();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    const SKIN: [u8; 4] = [240, 200, 180, 255];
    const SHADE: [u8; 4] = [200, 150, 130, 255];
    const EAR: [u8; 4] = [230, 160, 140, 255];

    fn layer(name: &str, paint: impl Fn(usize, usize) -> Option<[u8; 4]>) -> Layer {
        let image = Rgba8::from_fn(200, 200, |y, x| paint(y, x).unwrap_or([0; 4]));
        Layer::new(name, [0.0, 0.0, 200.0, 200.0], image)
    }

    fn within(y: usize, x: usize, [x0, y0, x1, y1]: [usize; 4]) -> bool {
        (y0..y1).contains(&y) && (x0..x1).contains(&x)
    }

    const FACE: [usize; 4] = [40, 20, 140, 120];
    const LOBE_: [usize; 4] = [140, 60, 164, 90];
    const TIP: [usize; 4] = [164, 60, 180, 70];
    const STRIP: [usize; 4] = [144, 92, 160, 116];
    const NECK: [usize; 4] = [60, 90, 162, 180];

    fn neck(y: usize, x: usize) -> Option<[u8; 4]> {
        within(y, x, NECK).then_some(SHADE)
    }

    fn head(copy: bool, strip: bool, tip: bool) -> [Layer; 3] {
        let ear = |y, x| within(y, x, LOBE_).then_some(EAR);
        [
            layer("neck", |y, x| {
                ear(y, x).filter(|_| copy).or_else(|| neck(y, x))
            }),
            layer("ears-l", |y, x| {
                let joint = within(y, x, [150, 90, 152, 92]);
                let strip = strip && (joint || within(y, x, STRIP));
                let tip = within(y, x, TIP) && !tip;
                let part = strip.then_some(SHADE).or_else(|| tip.then_some(EAR));
                ear(y, x).or(part)
            }),
            layer("face", |y, x| {
                let tip = tip && within(y, x, TIP);
                within(y, x, FACE)
                    .then_some(SKIN)
                    .or_else(|| tip.then_some(EAR))
            }),
        ]
    }

    fn drawn(layers: &[Layer]) -> Rgba8 {
        Rgba8::from_fn(200, 200, |y, x| {
            let p = dvec2(x as f64 + 0.5, y as f64 + 0.5);
            let top = layers.iter().rev().find_map(|layer| {
                let at = layer.to_texel(p).floor();
                let (rows, columns) = layer.image.shape();
                let within = at.min_element() >= 0.0 && at.y < rows as f64 && at.x < columns as f64;
                let pixel = within.then(|| layer.image[(at.y as usize, at.x as usize)])?;
                (pixel[3] > 127).then_some(pixel)
            });
            top.unwrap_or([0; 4])
        })
    }

    fn gathered(layers: impl Into<Vec<Layer>>) -> Vec<Layer> {
        let mut layers = layers.into();
        let before = drawn(&layers);
        gather(&mut layers);
        assert!(drawn(&layers) == before);
        layers
    }

    #[test]
    fn a_copy_of_the_ear_comes_off_the_neck() {
        let layers = gathered(head(true, false, false));
        let (neck, ear) = (&layers[0], &layers[1]);
        assert!(neck.sample(dvec2(155.0, 75.0)) < 0.01);
        assert!(neck.sample(dvec2(100.0, 150.0)) > 0.99);
        assert!(ear.sample(dvec2(155.0, 75.0)) > 0.99);
    }

    #[test]
    fn a_strip_of_the_neck_comes_off_the_ear() {
        let layers = gathered(head(false, true, false));
        let (neck, ear) = (&layers[0], &layers[1]);
        assert!(ear.sample(dvec2(152.0, 108.0)) < 0.01);
        assert!(neck.sample(dvec2(152.0, 108.0)) > 0.99);
    }

    #[test]
    fn a_strip_of_the_neck_can_be_larger_than_the_ear_above_it() {
        const STRIP: [usize; 4] = [136, 92, 162, 130];
        let [neck, ear, face] = head(false, true, false);
        let more = layer("ears-l", |y, x| {
            let own = ear.image[(y, x)];
            let strip = within(y, x, STRIP).then_some(SHADE);
            strip.or_else(|| (own[3] > 0).then_some(own))
        });
        let layers = gathered([neck, more, face]);
        for (p, on_ear) in [([152.0, 75.0], true), ([150.0, 115.0], false)] {
            let [neck, ear] = [0, 1].map(|at: usize| layers[at].sample(p.into()));
            assert!(if on_ear {
                ear > 0.99
            } else {
                ear < 0.01 && neck > 0.99
            });
        }
    }

    #[test]
    fn a_line_of_the_neck_that_runs_into_the_outline_of_a_lobe_stays_with_the_neck() {
        const INK: [u8; 4] = [60, 30, 25, 255];
        const CREASE: [usize; 4] = [151, 90, 153, 116];
        let [neck, ear, face] = head(false, true, false);
        let crease = |of: &Layer, name: &str| {
            layer(name, |y, x| {
                let own = of.image[(y, x)];
                let line = within(y, x, CREASE).then_some(INK);
                let rim = name == "ears-l" && within(y, x, [140, 88, 164, 90]);
                line.or_else(|| rim.then_some(INK))
                    .or_else(|| (own[3] > 0).then_some(own))
            })
        };
        let layers = gathered([crease(&neck, "neck"), crease(&ear, "ears-l"), face]);
        for (y, stays) in [(89.0, true), (92.5, false), (95.0, false), (108.0, false)] {
            let on = layers[1].sample(dvec2(152.0, y));
            assert!(if stays { on > 0.9 } else { on < 0.05 }, "{y} {on}");
        }
    }

    #[test]
    fn the_tip_of_an_ear_in_the_face_goes_to_the_ear() {
        let layers = gathered(head(false, false, true));
        let (ear, face) = (&layers[1], &layers[2]);
        assert!(face.sample(dvec2(172.0, 65.0)) < 0.01);
        assert!(ear.sample(dvec2(172.0, 65.0)) > 0.99);
        assert!(face.sample(dvec2(90.0, 60.0)) > 0.99);
    }

    #[test]
    fn a_bit_of_the_ear_layer_that_fills_a_notch_of_the_face_goes_to_the_face() {
        const NOTCH: [usize; 4] = [40, 60, 48, 70];
        let [neck, ear, face] = head(false, false, false);
        let paint = |of: &Layer, y, x| {
            let own: [u8; 4] = of.image[(y, x)];
            (own[3] > 0).then_some(own)
        };
        let bit = |y, x| within(y, x, NOTCH);
        let ear = layer("ears-l", |y, x| {
            paint(&ear, y, x).or_else(|| bit(y, x).then_some(SKIN))
        });
        let face = layer("face", |y, x| paint(&face, y, x).filter(|_| !bit(y, x)));
        let layers = gathered([neck, ear, face]);
        assert!(layers[1].sample(dvec2(44.0, 65.0)) < 0.01);
        assert!(layers[2].sample(dvec2(44.0, 65.0)) > 0.99);
    }

    #[test]
    fn layers_that_are_cut_well_stay_as_they_are() {
        let layers = head(false, false, false);
        let after = gathered(layers.clone());
        assert!(after == layers);
    }

    #[test]
    fn a_loose_bit_of_an_ear_goes_only_if_the_drawing_hides_it() {
        let bit = [180, 40, 190, 48];
        let kept = |hidden: bool| {
            let [neck, ear, face] = head(false, false, false);
            let ear = layer("ears-l", |y, x| {
                let own = ear.image[(y, x)];
                let loose = within(y, x, bit).then_some(SHADE);
                loose.or_else(|| (own[3] > 0).then_some(own))
            });
            let lock = layer("front hair", |y, x| {
                (hidden && within(y, x, [178, 38, 192, 50])).then_some([90, 50, 40, 255])
            });
            let layers = gathered([neck, ear, face, lock]);
            layers[1].sample(dvec2(185.0, 44.0)) > 0.5
        };
        assert!(!kept(true));
        assert!(kept(false));
    }

    #[test]
    fn a_tip_of_other_texels_joins_its_ear_without_a_light_line() {
        let [neck, _, face] = head(false, false, true);
        // The ear is twice as fine as the face, which has its upper half.
        let ear = Rgba8::from_fn(400, 400, |y, x| {
            if within(y / 2, x / 2, [140, 75, 164, 90]) {
                EAR
            } else {
                [0; 4]
            }
        });
        let ear = Layer::new("ears-l", [0.0, 0.0, 200.0, 200.0], ear);
        let face = layer("face", |y, x| {
            let own = face.image[(y, x)];
            let tip = within(y, x, [141, 60, 164, 75]).then_some(EAR);
            tip.or_else(|| (own[3] > 0).then_some(own).filter(|_| x < 140))
        });
        let mut layers = vec![neck, ear, face];
        gather(&mut layers);
        for y in 62..88 {
            assert!(layers[1].sample(dvec2(152.0, f64::from(y))) > 0.97, "{y}");
        }
    }
}
