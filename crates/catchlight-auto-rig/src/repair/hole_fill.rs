use crate::grid::{Gray, Grid, Mask, Rgb, Window};
use crate::layers::{Blend, Cover, Layers, Part, Region};
use crate::ops::color::delta_e;
use crate::ops::filter::Edge;
use crate::ops::math::{argmin, kmeans2};
use crate::ops::morph::{dilate, disk};
use crate::ops::par;
use crate::ops::resample::gaussian;
use crate::ops::sample::{at, at_rgb};
use crate::paint::nc_fill;
use crate::restholes::{self, Hole};

const UNDER_PX: usize = 4;
const HOST_SHARE: f64 = 0.05;
const HOST_OWNS: f64 = 0.1;
const REPS: usize = 3;

pub fn hole_fill(layers: &mut Layers) {
    let Some(source) = &layers.source else {
        return;
    };
    let covers = par::map(&layers.parts, |part| {
        Cover::new(&layers.own_canvas_alpha(part)).faded(part.opacity as f32)
    });
    let shape = (layers.height, layers.width);
    let cover = highest(&covers, shape);
    let holes = restholes::find(&restholes::drawn(source, shape), &cover);
    if holes.is_empty() {
        return;
    }
    let src = source.to_rgb();
    let hosts: Vec<usize> = layers
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| {
            matches!(part.region, Some(Region::Body | Region::Hair))
                && part.blend == Blend::Normal
                && part.masks.is_empty()
                && part.opacity > 0.0
        })
        .map(|(index, _)| index)
        .collect();
    for hole in &holes {
        fill(layers, hole, &src, &covers, &hosts);
    }
}

fn highest(covers: &[Cover], (h, w): (usize, usize)) -> Gray {
    let mut out = Gray::new(h, w, 0.0);
    for (at, alpha) in covers.iter().flat_map(Cover::cells) {
        out[at] = out[at].max(alpha);
    }
    out
}

struct Rim {
    host: usize,
    mask: Mask,
    paint: Rgb,
}

fn fill(layers: &mut Layers, hole: &Hole, src: &Rgb, covers: &[Cover], hosts: &[usize]) {
    let src = &src.crop(hole.window);
    let band = restholes::ring(&hole.mask, 3);
    let least = (HOST_SHARE * band.count() as f64).max(REPS as f64);
    let rims: Vec<Rim> = hosts
        .iter()
        .filter_map(|&host| {
            let mask = band.zip(&covers[host].crop(hole.window), |&band, &alpha| {
                band && alpha > 0.5
            });
            (mask.count() as f64 >= least).then(|| Rim {
                host,
                mask,
                paint: painted(layers, host, hole.window),
            })
        })
        .collect();
    if rims.is_empty() {
        return;
    }
    let samples: Vec<Vec<[f32; 3]>> = rims
        .iter()
        .map(|rim| representatives(&rim.paint.select(&rim.mask)))
        .collect();
    let mut counts = vec![0; rims.len()];
    let mut owners: Grid<Option<usize>> = hole.mask.map(|_| None);
    for (y, x) in hole.mask.points() {
        let gaps: Vec<f32> = samples
            .iter()
            .map(|colours| {
                let gaps = colours.iter().map(|&colour| delta_e(src[(y, x)], colour));
                gaps.fold(f32::INFINITY, f32::min)
            })
            .collect();
        let owner = argmin(&gaps);
        owners[(y, x)] = Some(owner);
        counts[owner] += 1;
    }
    let least = HOST_OWNS * hole.mask.count() as f64;
    let Some(lowest) = counts
        .iter()
        .position(|&count| count > 0 && f64::from(count) >= least)
    else {
        return;
    };
    let Rim { host, mask, paint } = &rims[lowest];
    let keep = owners.map(|owner| owner.is_some_and(|owner| owner <= lowest));
    let mut front = hole.mask.map(|_| 0.0_f32);
    for cover in &covers[host + 1..] {
        let alpha = cover.crop(hole.window);
        front.zip_apply(&alpha, |front, &alpha| *front = front.max(alpha));
    }
    let under =
        dilate(&hole.mask, &disk(UNDER_PX), 1).zip(&front, |&near, &front| near && front > 0.5);
    let weight = feather(&dilate(&hole.mask, &disk(1), 1).or(&under));
    let colour = src.like(|at| if keep[at] { src[at] } else { paint[at] });
    let part = &mut layers.parts[*host];
    apply(part, hole.window, &weight, &colour, &keep.or(mask));
    for above in lowest + 1..rims.len() {
        if counts[above] > 0 {
            let strokes = owners.map(|&owner| owner == Some(above));
            let mut weight = feather(&strokes);
            weight.fill_where(&hole.mask.not(), 0.0);
            let part = &mut layers.parts[rims[above].host];
            apply(part, hole.window, &weight, src, &strokes);
        }
    }
}

/// The colours of a part in a window of the canvas.
fn painted(layers: &Layers, part: usize, window: Window) -> Rgb {
    let paint = layers.canvas_rgb(&layers.parts[part]).crop(window);
    paint.map(|pixel| pixel.map(|v| v * 255.0))
}

fn representatives(colours: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let mut unique: Vec<[f32; 3]> = Vec::new();
    for colour in colours {
        if !unique.contains(colour) {
            unique.push(*colour);
        }
        if unique.len() > REPS {
            let points: Vec<[f64; 3]> = colours.iter().map(|p| p.map(f64::from)).collect();
            let centres = kmeans2(&points, REPS).0;
            return centres
                .into_iter()
                .map(|centre| centre.map(|v| v as f32))
                .collect();
        }
    }
    unique
}

fn feather(mask: &Mask) -> Gray {
    gaussian(&mask.to_gray(), 0.6).map(|v| v.clamp(0.0, 1.0))
}

/// Paints under `part`'s own paint. `weight`, `colour` and `known` cover `tile`.
fn apply(part: &mut Part, tile: Window, weight: &Gray, colour: &Rgb, known: &Mask) {
    let Some(reach) = weight.map(|&weight| weight > 0.0).bounds() else {
        return;
    };
    let window = reach.grown(2, weight.shape());
    let (seen, mut near) = (known.crop(window), colour.crop(window));
    let spread = nc_fill(&near, &seen, 2.0);
    for (y, x, &seen) in seen.cells() {
        if !seen {
            near[(y, x)] = spread[(y, x)];
        }
    }
    let place = [tile.x0 + reach.x0, tile.y0 + reach.y0, reach.w(), reach.h()];
    part.widen(place.map(|v| v as f64));
    let inside = |at: f64, size: usize, start: usize, end: usize| {
        let at = at.clamp(0.0, (size - 1) as f64);
        (start as f64 - 1.0..end as f64).contains(&at)
    };
    let (h, w) = weight.shape();
    for row in 0..part.image.h() {
        let y = part.texel_y(row) - 0.5 - tile.y0 as f64;
        if !inside(y, h, reach.y0, reach.y1) {
            continue;
        }
        for column in 0..part.image.w() {
            let x = part.texel_x(column) - 0.5 - tile.x0 as f64;
            if !inside(x, w, reach.x0, reach.x1) {
                continue;
            }
            let weight = at(weight, y, x, Edge::Nearest) as f32;
            let under = f32::from(part.image[(row, column)][3]) / 255.0;
            let added = weight * (1.0 - under);
            if added <= 0.0 {
                continue;
            }
            let (y, x) = (y - window.y0 as f64, x - window.x0 as f64);
            let paint = at_rgb(&near, y, x, Edge::Nearest).map(|v| v as f32);
            let alpha = under + added;
            let pixel = &mut part.image[(row, column)];
            for c in 0..3 {
                let mixed = f32::from(pixel[c]) * under + paint[c] * added;
                pixel[c] = (mixed / alpha.max(1e-6)).clamp(0.0, 255.0) as u8;
            }
            pixel[3] = (alpha * 255.0).round_ties_even().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texels_that_get_no_paint_are_unchanged() {
        let image = Grid::from_fn(200, 200, |y, x| [x as u8, y as u8, 77, y as u8]);
        let place = [0.0, 0.0, 200.0, 200.0];
        let fill = |tile: Window| {
            let mut part = Part::new("topwear", place, image.clone());
            let hole = Grid::from_fn(tile.h(), tile.w(), |y, x| {
                (40..44).contains(&(tile.y0 + y)) && (60..64).contains(&(tile.x0 + x))
            });
            let colour = Grid::from_fn(tile.h(), tile.w(), |y, x| {
                [(tile.y0 + y) as f32, (tile.x0 + x) as f32, 90.0]
            });
            apply(&mut part, tile, &feather(&hole), &colour, &hole);
            part.image
        };
        let window = |y0, y1, x0, x1| Window { y0, y1, x0, x1 };
        let filled = fill(window(0, 200, 0, 200));
        assert!(filled[(41, 61)][3] > 250);
        for (y, x, pixel) in filled.cells() {
            if !(36..48).contains(&y) || !(56..68).contains(&x) {
                assert_eq!(*pixel, image[(y, x)], "({y}, {x})");
            }
        }
        assert_eq!(fill(window(28, 56, 48, 76)), filled);
    }
}
