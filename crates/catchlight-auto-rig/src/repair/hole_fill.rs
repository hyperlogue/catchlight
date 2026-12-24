use std::ops::Range;

use crate::grid::{Gray, Grid, Mask, Rgb, Window};
use crate::layers::{Blend, Cover, Layers, Part, Region};
use crate::ops::color::delta_e;
use crate::ops::filter::{Edge, gaussian, median_1d};
use crate::ops::label::label;
use crate::ops::math::{argmax, argmin, interp, kmeans2, median, median_rgb};
use crate::ops::morph::{dilate, disk, erode};
use crate::ops::par;
use crate::ops::sample::{at, at_rgb, distance};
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
    let holes = restholes::find(&restholes::drawn(source, shape), &cover, 1.0);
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
        match Gap::find(layers, hole, &src, &covers, &hosts) {
            Some(gap) => gap.close(layers, &src),
            None => fill(layers, hole, &src, &covers, &hosts),
        }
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

/// A dark strand can meet an equally dark neck outline in the portrait.
/// Trace the two intact ends of that outline across the missing paint.
fn outside_neck(neck: &Part, hole: &Hole) -> bool {
    let Some(bounds) = hole.mask.bounds() else {
        return false;
    };
    let [_, top, _, height] = neck.place;
    let (above, below) = (
        (hole.window.y0 + bounds.y0) as f64 - 0.5,
        (hole.window.y0 + bounds.y1) as f64 + 0.5,
    );
    if above < top || below > top + 0.65 * height {
        return false;
    }
    let span = |y| {
        let row = ((y - top) * neck.texels_per_unit().1) as usize;
        let pixels = neck.image.row(row);
        let solid = |p: &[u8; 4]| p[3] >= 128;
        let left = neck.texel_x(pixels.iter().position(solid)?);
        let right = neck.texel_x(pixels.iter().rposition(solid)?);
        Some((left, right))
    };
    let (Some((l0, r0)), Some((l1, r1))) = (span(above), span(below)) else {
        return false;
    };
    let width = (r0 - l0).min(r1 - l1);
    if width < 2.0 || (l1 - l0).abs().max((r1 - r0).abs()) > 0.18 * width {
        return false;
    }
    let mut sides = [0; 2];
    for (y, x) in hole.mask.points() {
        let y = (hole.window.y0 + y) as f64 + 0.5;
        let x = (hole.window.x0 + x) as f64 + 0.5;
        let t = (y - above) / (below - above);
        sides[0] += usize::from(x < l0 + (l1 - l0) * t);
        sides[1] += usize::from(x > r0 + (r1 - r0) * t);
    }
    sides[0].max(sides[1]) as f64 >= 0.9 * hole.mask.count() as f64
}

fn fill(layers: &mut Layers, hole: &Hole, src: &Rgb, covers: &[Cover], hosts: &[usize]) {
    let src = &src.crop(hole.window);
    let band = restholes::ring(&hole.mask, 3);
    let least = (HOST_SHARE * band.count() as f64).max(REPS as f64);
    let mut rims: Vec<Rim> = hosts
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
    if rims.iter().any(|r| {
        matches!(
            layers.parts[r.host].name.as_str(),
            "back hair" | "side hair" | "front hair" | "hair"
        )
    }) {
        rims.retain(|r| {
            let part = &layers.parts[r.host];
            part.name != "neck" || !outside_neck(part, hole)
        });
    }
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
    let colour = Grid::from_fn(src.h(), src.w(), |y, x| {
        if keep[(y, x)] {
            src[(y, x)]
        } else {
            paint[(y, x)]
        }
    });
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

/// A hole below the neck in which the drawing shows skin, down to a collar that
/// the shirt was given too high.
struct Gap {
    neck: usize,
    shirt: usize,
    window: Window,
    radius: f64,
    cloth: Mask,
    /// How opaque the neck is.
    neck_alpha: Gray,
    /// The skin inside of the collar, and how far off it each pixel is.
    skin: Mask,
    away: Grid<f64>,
    /// How much of the drawing replaces the parts there.
    zone: Grid<f64>,
    /// That skin on the canvas, and what of it is clear of the collar.
    aperture: Mask,
    known: Mask,
}

impl Gap {
    fn find(
        layers: &Layers,
        hole: &Hole,
        src: &Rgb,
        covers: &[Cover],
        hosts: &[usize],
    ) -> Option<Self> {
        let (neck, shirt) = (layers.position("neck")?, layers.position("topwear")?);
        let [nx, ny, nw, nh] = layers.parts[neck].place;
        let (hx, hy) = hole.centre;
        if layers.parts[shirt].opacity != 1.0
            || neck >= shirt
            || !hosts.contains(&neck)
            || !hosts.contains(&shirt)
            || !(nx < hx && hx < nx + nw && ny + 0.85 * nh < hy && hy < ny + 1.8 * nh)
        {
            return None;
        }
        let edge = |v: f64, size: usize| (v.ceil().max(0.0) as usize).min(size);
        let window = Window {
            y0: (ny + 0.45 * nh).max(0.0) as usize,
            y1: edge(ny + 1.9 * nh, src.h()),
            x0: nx.max(0.0) as usize,
            x1: edge(nx + nw, src.w()),
        };
        let mut hole_mask = layers.blank_mask();
        hole_mask.paste(hole.window.y0, hole.window.x0, &hole.mask);
        let hole_mask = hole_mask.crop(window);
        let drawing = src.crop(window);
        let cloth = covers[shirt].crop(window).map(|&alpha| alpha >= 0.5);
        let neck_alpha = covers[neck].crop(window);
        let labels = label(&cloth.not(), false);
        let shared = labels.counts(&hole_mask);
        if shared.iter().all(|&count| count == 0) {
            return None;
        }
        let opening = labels.mask(1 + argmax(&shared));
        let throat = Throat::find(&cloth, &opening, &neck_alpha, nh)?;
        let inside_hole = opening.and(&hole_mask).count() as f64;
        let holed = median_rgb(&drawing.select(&hole_mask));
        if inside_hole < 0.8 * hole.mask.count() as f64
            || !throat.drawn_as_skin(&cloth, &drawing, &painted(layers, shirt, window), holed)
        {
            return None;
        }

        let radius = (0.08 * nw).round_ties_even().max(2.0);
        let skin = throat.trace_collar(&drawing, &opening, radius);
        let away = distance(&skin.not());
        let zone = Grid::from_fn(cloth.h(), cloth.w(), |y, x| {
            let below = ((y as f64 - throat.anchor as f64) / radius).clamp(0.0, 1.0);
            (1.0 - away[(y, x)] / radius).clamp(0.0, 1.0) * below
        });
        let blocked = covers[shirt + 1..].iter().any(|cover| {
            let alpha = cover.crop(window);
            let covered = |(y, x, &zone): (usize, usize, &f64)| zone > 0.0 && alpha[(y, x)] > 0.1;
            zone.cells().any(covered)
        });
        let mut aperture = layers.blank_mask();
        aperture.paste(window.y0, window.x0, &skin);
        let margin = (0.015 * nw).round_ties_even().max(1.0) as usize;
        let known = erode(&aperture, &disk(margin), 1);
        (!blocked && known.any()).then_some(Self {
            neck,
            shirt,
            window,
            radius,
            cloth,
            neck_alpha,
            skin,
            away,
            zone,
            aperture,
            known,
        })
    }

    /// Paints the skin on the neck, and takes the shirt back to its collar.
    fn close(&self, layers: &mut Layers, src: &Rgb) {
        let (radius, zone) = (self.radius, &self.zone);
        let on_canvas = |tile: &Gray| {
            let mut out = Gray::new(src.h(), src.w(), 0.0);
            out.paste(self.window.y0, self.window.x0, tile);
            out
        };
        let inside = distance(&self.neck_alpha.map(|&alpha| alpha >= 0.95));
        let faded = zone.zip(&inside, |zone, inside| {
            (zone * (2.0 - inside / (radius / 2.0).max(1.0)).clamp(0.0, 1.0)) as f32
        });
        let neck = &mut layers.parts[self.neck];
        let faded = neck.sample_canvas(&on_canvas(&faded));
        neck.image.zip_apply(&faded, |pixel, &faded| {
            pixel[3] = (f32::from(pixel[3]) * (1.0 - faded)).round_ties_even() as u8;
        });
        let backed = Grid::from_fn(zone.h(), zone.w(), |y, x| {
            let at = (y, x);
            if self.skin[at] || self.cloth[at] || zone[at] > 0.0 {
                (radius + 1.0 - self.away[at]).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        });
        let canvas = Window {
            y0: 0,
            y1: src.h(),
            x0: 0,
            x1: src.w(),
        };
        apply(neck, canvas, &on_canvas(&backed), src, &self.known);

        let shirt = &mut layers.parts[self.shirt];
        let blend = shirt.sample_canvas(&on_canvas(&zone.map(|&zone| zone as f32)));
        let bare = shirt.sample_canvas(&feather(&self.aperture));
        let drawn = shirt.sample_canvas_rgb(src);
        for (y, x, pixel) in shirt.image.cells_mut() {
            let blend = blend[(y, x)];
            let [r, g, b] = drawn[(y, x)];
            let target = [r, g, b, 255.0 * (1.0 - bare[(y, x)])];
            for (value, target) in pixel.iter_mut().zip(target) {
                let mixed = f32::from(*value) * (1.0 - blend) + target * blend;
                *value = mixed.round_ties_even() as u8;
            }
        }
    }
}

/// The colours of a part in a window of the canvas.
fn painted(layers: &Layers, part: usize, window: Window) -> Rgb {
    let paint = layers.canvas_rgb(&layers.parts[part]).crop(window);
    paint.map(|pixel| pixel.map(|v| v * 255.0))
}

struct Throat {
    anchor: usize,
    neckline: Vec<bool>,
    widest: usize,
    bottom: usize,
    core: Range<usize>,
}

impl Throat {
    fn find(cloth: &Mask, opening: &Mask, skin: &Gray, neck_height: f64) -> Option<Self> {
        let (h, w) = cloth.shape();
        let bounds = opening.bounds()?;
        if bounds.y0 == 0 || bounds.y1 == h || bounds.x0 == 0 || bounds.x1 == w {
            return None;
        }
        let count = |row: &[bool]| row.iter().filter(|&&set| set).count();
        let widths: Vec<usize> = (0..h).map(|y| count(opening.row(y))).collect();
        let widest = bounds.y0 + argmax(&widths[bounds.y0..bounds.y1]);
        let middle = f64::midpoint(bounds.y0 as f64, (bounds.y1 - 1) as f64);
        if bounds.h() < 4
            || widest as f64 > middle
            || widths[bounds.y1 - 2] as f64 >= 0.75 * widths[widest] as f64
        {
            return None;
        }
        let reach = (0.35 * neck_height).round_ties_even() as usize;
        let start = bounds.y0.saturating_sub(reach);
        let above: Vec<Vec<bool>> = (start..bounds.y0)
            .map(|y| {
                let cells = skin.row(y).iter().zip(cloth.row(y));
                cells
                    .map(|(&skin, &cloth)| skin >= 0.95 && !cloth)
                    .collect()
            })
            .collect();
        let spans: Vec<usize> = above.iter().map(|row| count(row)).collect();
        let full = spans.iter().copied().max()? as f64;
        let nearest = spans
            .iter()
            .rposition(|&span| span as f64 >= 0.85 * full && span > widths[widest])?;
        let anchor = start + nearest;
        let filled = (0..w).filter(|&x| opening[(widest, x)]);
        let middle = median(&filled.map(|x| x as f64).collect::<Vec<_>>());
        let middle = middle.round_ties_even() as usize;
        let half = (widths[widest] / 6).max(1);
        Some(Self {
            anchor,
            neckline: above[nearest].clone(),
            widest,
            bottom: bounds.y1 - 1,
            core: middle.saturating_sub(half)..(middle + half + 1).min(w),
        })
    }

    fn drawn_as_skin(
        &self,
        cloth: &Mask,
        drawing: &Rgb,
        foreground: &Rgb,
        holed: [f32; 3],
    ) -> bool {
        let skin = median_rgb(&drawing.row(self.anchor)[self.core.clone()]);
        let apart = |colour: [f32; 3], limit: f32| {
            colour.iter().zip(skin).any(|(a, b)| (a - b).abs() > limit)
        };
        let bridge: Vec<usize> = (self.anchor..=self.widest)
            .filter(|&y| self.core.clone().all(|x| cloth[(y, x)]))
            .collect();
        let mut difference = 0.0;
        for &y in &bridge {
            let drawn = &drawing.row(y)[self.core.clone()];
            if apart(median_rgb(drawn), 20.0) {
                return false;
            }
            for (a, b) in foreground.row(y)[self.core.clone()].iter().zip(drawn) {
                for c in 0..3 {
                    difference += f64::from((a[c] - b[c]).abs());
                }
            }
        }
        let count = (3 * bridge.len() * self.core.len()) as f64;
        !bridge.is_empty() && !apart(holed, 25.0) && difference / count >= 12.0
    }

    fn trace_collar(&self, drawing: &Rgb, opening: &Mask, radius: f64) -> Mask {
        let w = opening.w();
        let guides: Vec<(f64, &[bool])> = std::iter::once((self.anchor, &self.neckline[..]))
            .chain((self.widest..=self.bottom).map(|y| (y, opening.row(y))))
            .map(|(y, row)| (y as f64, row))
            .collect();
        let at: Vec<f64> = guides.iter().map(|guide| guide.0).collect();
        let trace = |bound: &dyn Fn(&[bool]) -> Option<usize>, empty: usize| {
            let bounds: Vec<f64> = guides
                .iter()
                .map(|(_, row)| bound(row).unwrap_or(empty) as f64)
                .collect();
            let edge: Vec<f64> = (self.anchor..=self.bottom)
                .map(|y| {
                    let guess = interp(y as f64, &at, &bounds);
                    let cost: Vec<f64> = (0..w)
                        .map(|x| {
                            let away = (x as f64 - guess).abs();
                            let [r, g, b] = drawing[(y, x)];
                            if away <= radius {
                                f64::from((r + g + b) / 3.0) + 2.0 * away
                            } else {
                                f64::INFINITY
                            }
                        })
                        .collect();
                    argmin(&cost) as f64
                })
                .collect();
            median_1d(&edge, 3, Edge::Nearest)
        };
        let left = trace(&|row| row.iter().position(|&set| set), 0);
        let right = trace(&|row| row.iter().rposition(|&set| set), w - 1);
        Grid::from_fn(opening.h(), w, |y, x| {
            (self.anchor..=self.bottom).contains(&y)
                && x as f64 > left[y - self.anchor]
                && (x as f64) < right[y - self.anchor]
        })
    }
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
    fn a_gap_beyond_an_intact_neck_edge_belongs_to_neighboring_hair() {
        let image = Grid::from_fn(90, 80, |y, x| {
            let inside = (18..60).contains(&x) && !((19..29).contains(&y) && x >= 49);
            [40, 28, 24, if inside { 255 } else { 0 }]
        });
        let neck = Part::new("neck", [25.0, 30.0, 80.0, 90.0], image);
        let missing = |x0, y0| Hole {
            window: Window {
                x0,
                x1: x0 + 12,
                y0,
                y1: y0 + 10,
            },
            mask: Mask::new(10, 12, true),
            area: 120.0,
            centre: (x0 as f64 + 6.0, y0 as f64 + 5.0),
        };
        assert!(outside_neck(&neck, &missing(85, 49)));
        assert!(outside_neck(&neck, &missing(31, 49)));
        assert!(!outside_neck(&neck, &missing(74, 47)));
        assert!(!outside_neck(&neck, &missing(85, 98)));
    }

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
