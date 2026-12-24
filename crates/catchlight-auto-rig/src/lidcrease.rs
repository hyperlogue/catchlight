use glam::{DAffine2, DMat2, DVec2, DVec3, DVec4, Vec4Swizzles};

use crate::grid::{Grid, Mask, Rgba8, Window};
use crate::ops::filter::{Edge, median as median_filter, median_1d, per_channel};
use crate::ops::label::{label, runs};
use crate::ops::math::{Pchip, Polynomial, argmax, interp_or, median};
use crate::ops::morph::{dilate, dilate_1d, propagate, square};
use crate::ops::sample::{at, at_rgb};

const FRAME_MAX: f64 = 768.0;

pub struct Paint {
    pub lash: Rgba8,
    pub crease: Rgba8,
}

struct Split {
    crease: Mask,
    occluded: Mask,
    fold: Mask,
}

struct Frame {
    rgba: Grid<[f64; 4]>,
    original: Grid<DVec2>,
    coords: Grid<[f64; 2]>,
}

const fn round(v: f64) -> usize {
    v.round_ties_even().max(0.0) as usize
}

fn band(width: usize) -> std::ops::Range<usize> {
    round(0.12 * width as f64)..round(0.88 * width as f64)
}

fn rectify(image: &Rgba8, affine: DAffine2) -> Option<Frame> {
    let (h, w) = image.shape();
    let size = DVec2::new(w as f64, h as f64);
    let DMat2 { x_axis, y_axis } = affine.matrix2;
    let determinant = affine.matrix2.determinant();
    if determinant.abs() < 1e-12 {
        return None;
    }
    let inverse = DMat2::from_cols(
        DVec2::new(y_axis.y, -x_axis.y) / determinant,
        DVec2::new(-y_axis.x, x_axis.x) / determinant,
    );
    let corners =
        [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|uv| affine.transform_point2(uv));
    let low = corners.into_iter().fold(DVec2::INFINITY, DVec2::min);
    let high = corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max);
    let mut density = (size.x * size.y / determinant.abs()).sqrt();
    let cells = |density: f64| ((high - low) * density - 1e-6).ceil().max(DVec2::ONE);
    density *= (FRAME_MAX / cells(density).max_element()).min(1.0);
    let cells = cells(density);
    let coords = Grid::from_fn(cells.y as usize, cells.x as usize, |y, x| {
        let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5) / density + low;
        let at = inverse * (point - affine.translation) * size - 0.5;
        [at.y, at.x]
    });
    let unit = image.map(|pixel| pixel.map(|v| f64::from(v) / 255.0));
    let rgba = coords.map(|&[y, x]| at_rgb(&unit, y, x, Edge::Constant));
    let original = Grid::from_fn(h, w, |y, x| {
        let uv = DVec2::new(x as f64 + 0.5, y as f64 + 0.5) / size;
        (affine.transform_point2(uv) - low) * density - 0.5
    });
    Some(Frame {
        rgba,
        original,
        coords,
    })
}

fn separator(alpha: &Grid<f64>, nearest: bool) -> Option<Polynomial> {
    let width = alpha.w() as f64;
    let (mut xs, mut middles, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
    for x in band(alpha.w()) {
        let column: Vec<bool> = alpha.column(x).into_iter().map(|a| a > 0.2).collect();
        let bands = runs(&column);
        let sizes: Vec<usize> = bands.iter().map(ExactSizeIterator::len).collect();
        let main = argmax(&sizes);
        if main == 0 {
            continue;
        }
        let above = if nearest { main - 1 } else { 0 };
        let (thickness, lash) = (sizes[above] as f64, &bands[main]);
        let (top, bottom) = (bands[above].end as f64, lash.start as f64);
        if thickness >= 0.004 * width
            && thickness <= 0.08 * width
            && lash.len() as f64 >= 1.6 * thickness
            && bottom - top >= 0.006 * width
        {
            xs.push(x as f64);
            middles.push((top + bottom) / 2.0);
            gaps.push(top..=bottom);
        }
    }
    let enough = 0.35 * width;
    if (xs.len() as f64) < enough {
        return None;
    }
    let window = round(0.15 * xs.len() as f64).max(3) | 1;
    let local = median_1d(&middles, window, Edge::Nearest);
    let limit = (0.02 * width).max(2.0);
    let mut keep: Vec<bool> = middles
        .iter()
        .zip(local)
        .map(|(middle, local)| (middle - local).abs() < limit)
        .collect();
    let mut curve = None;
    for _ in 0..4 {
        let fitted = fit_kept(&xs, &middles, &keep, enough)?;
        let error: Vec<f64> = xs
            .iter()
            .zip(&middles)
            .map(|(&x, middle)| (fitted.at(x) - middle).abs())
            .collect();
        let limit = (0.008 * width).max(2.5 * median(&error));
        keep = error.iter().map(|&error| error < limit).collect();
        curve = Some(fitted);
    }
    let curve = curve?;
    let kept = keep.iter().filter(|&&keep| keep).count() as f64;
    let clear = (0..xs.len())
        .filter(|&i| keep[i] && gaps[i].contains(&curve.at(xs[i])))
        .count() as f64;
    (kept >= enough && clear / kept >= 0.85).then_some(curve)
}

fn fit_kept(xs: &[f64], ys: &[f64], keep: &[bool], enough: f64) -> Option<Polynomial> {
    let kept = |values: &[f64]| -> Vec<f64> {
        let pairs = values.iter().zip(keep);
        pairs.filter_map(|(&v, &keep)| keep.then_some(v)).collect()
    };
    let (xs, ys) = (kept(xs), kept(ys));
    (xs.len() as f64 >= enough).then(|| Polynomial::fit(&xs, &ys, 3))
}

fn centre_line(alpha: &Grid<f64>) -> Option<Polynomial> {
    let width = alpha.w() as f64;
    let xs: Vec<f64> = (0..alpha.w()).map(|x| x as f64).collect();
    let mut mass = vec![0.0; alpha.w()];
    let mut centre = mass.clone();
    for (y, x, &weight) in alpha.cells().filter(|(_, _, alpha)| **alpha > 0.3) {
        mass[x] += weight;
        centre[x] += weight * y as f64;
    }
    for (centre, &mass) in centre.iter_mut().zip(&mass) {
        *centre /= mass.max(1e-12);
    }
    let valid = |x: usize| mass[x] > (0.002 * width).max(1.0);
    let mut keep: Vec<bool> = (0..xs.len()).map(valid).collect();
    let mut curve = None;
    for _ in 0..5 {
        let fitted = fit_kept(&xs, &centre, &keep, 0.3 * width)?;
        let limit = (0.005 * width).max(1.0);
        keep = (0..xs.len())
            .map(|x| valid(x) && (centre[x] - fitted.at(xs[x])).abs() < limit)
            .collect();
        curve = Some(fitted);
    }
    curve
}

fn strip_radius(width: usize) -> usize {
    round(0.08 * width as f64).max(2)
}

fn median_colour(colours: &[DVec3]) -> DVec3 {
    let channel = |c: usize| median(&colours.iter().map(|v| v[c]).collect::<Vec<_>>());
    DVec3::new(channel(0), channel(1), channel(2))
}

/// The strip of a frame along the centre line of a crease, laid out straight.
struct Strip {
    radius: usize,
    seen: Grid<DVec4>,
    /// The crease by itself, over white, and how opaque it is.
    crease: Grid<DVec3>,
    alpha: Grid<f64>,
}

impl Strip {
    fn read(frame: &Frame, crease_alpha: &Grid<f64>, curve: &Polynomial) -> Self {
        let columns = crease_alpha.w();
        let radius = strip_radius(columns);
        let rows = 2 * radius + 1;
        let line: Vec<f64> = (0..columns)
            .map(|x| curve.at(x as f64) - radius as f64)
            .collect();
        let strip = |y: usize, x: usize| (y as f64 + line[x], x as f64);
        let seen = Grid::from_fn(rows, columns, |y, x| {
            let (y, x) = strip(y, x);
            DVec4::from(at_rgb(&frame.rgba, y, x, Edge::Constant))
        });
        let selected = Grid::from_fn(rows, columns, |y, x| {
            let (y, x) = strip(y, x);
            at(crease_alpha, y, x, Edge::Constant)
        });
        let window = round(0.14 * columns as f64) | 1;
        let smooth = |plane: &Grid<f64>| median_filter(plane, (1, window), Edge::Nearest);
        let on_white = seen.zip(&selected, |seen, &alpha| {
            (seen.xyz() * alpha + 1.0 - alpha).to_array()
        });
        Self {
            radius,
            seen,
            crease: per_channel(&on_white, smooth).map(|&rgb| DVec3::from(rgb)),
            alpha: smooth(&selected),
        }
    }

    const fn width(&self) -> f64 {
        self.seen.w() as f64
    }

    fn mask(&self, fits: impl Fn((usize, usize)) -> bool) -> Mask {
        Mask::from_fn(self.seen.h(), self.seen.w(), |y, x| fits((y, x)))
    }

    /// What is drawn right below the crease.
    fn below(&self) -> Mask {
        let (rows, columns) = self.seen.shape();
        let bottom: Vec<usize> = (0..columns)
            .map(|x| {
                (0..rows)
                    .rev()
                    .find(|&y| self.alpha[(y, x)] > 0.15)
                    .unwrap_or(0)
            })
            .collect();
        let inside = band(columns);
        self.mask(|(y, x)| {
            inside.contains(&x)
                && self.seen[(y, x)].w > 0.5
                && y > bottom[x] + 1
                && (y as f64) < bottom[x] as f64 + 0.025 * self.width()
        })
    }

    /// The colour of the crease between two columns.
    fn ink(&self, from: f64, to: f64) -> Option<DVec3> {
        let near = self.crease.cells().filter(|&(y, x, _)| {
            let x_at = x as f64;
            self.alpha[(y, x)] > 0.5 && x_at > from && x_at < to
        });
        let near = near.map(|(y, x, &colour)| {
            let alpha = self.alpha[(y, x)];
            (colour - 1.0 + alpha) / alpha.max(1e-12)
        });
        let near: Vec<DVec3> = near.collect();
        (!near.is_empty()).then(|| median_colour(&near))
    }
}

/// How the colour of a strand differs from that of the crease.
struct Contrast {
    crease: DVec3,
    towards: DVec3,
    much: f64,
}

impl Contrast {
    fn of(crease: DVec3, strand: DVec3) -> Self {
        let off = crease - strand;
        let much = off.length().max(1e-12);
        Self {
            crease,
            towards: off / much,
            much,
        }
    }

    fn holds(&self, seen: DVec4) -> bool {
        (self.crease - seen.xyz()).dot(self.towards) > 0.5 * self.much
    }
}

/// A strand of the lash that runs up across a crease.
struct Strand {
    colour: Contrast,
    /// Its first and last row below the crease, and along them its middle and
    /// half its width.
    rows: (f64, f64),
    middle: Polynomial,
    half: Polynomial,
}

impl Strand {
    /// Reads it from what is below the crease, the cells `own` in `part`.
    fn read(strip: &Strip, part: Window, own: impl Fn(&(usize, usize)) -> bool) -> Option<Self> {
        let width = strip.width();
        let rise = (0.008 * width).max(3.0);
        if ((part.h() - 1) as f64) < rise || (part.w() - 1) as f64 > 0.16 * width {
            return None;
        }
        let cells = |y: usize| (part.x0..part.x1).map(move |x| (y, x)).filter(&own);
        let crease = strip.ink(
            part.x0 as f64 - 0.04 * width,
            (part.x1 - 1) as f64 + 0.04 * width,
        )?;
        let tip: Vec<DVec3> = (part.y1 - 2..part.y1)
            .flat_map(cells)
            .map(|cell| strip.seen[cell].xyz())
            .collect();
        let colour = Contrast::of(crease, median_colour(&tip));
        let (mut ys, mut middles, mut halves) = (Vec::new(), Vec::new(), Vec::new());
        for y in part.y0..part.y1 {
            let mut inked = cells(y).filter(|&cell| colour.holds(strip.seen[cell]));
            if let Some((_, first)) = inked.next() {
                let last = inked.next_back().map_or(first, |(_, x)| x);
                ys.push(y as f64);
                middles.push((first + last) as f64 / 2.0);
                halves.push((last - first + 1) as f64 / 2.0);
            }
        }
        let rows = (*ys.first()?, *ys.last()?);
        if rows.1 - rows.0 < rise {
            return None;
        }
        let middle = Polynomial::fit(&ys, &middles, 1);
        (middle.derivative().at(0.0).abs() <= 4.0).then(|| Self {
            colour,
            rows,
            middle,
            half: Polynomial::fit(&ys, &halves, 1),
        })
    }

    /// Adds where it shows on the crease.
    fn mark(&self, strip: &Strip, on: &mut Mask) {
        let width = strip.width();
        let (first, last) = self.rows;
        let region = strip.mask(|(y, x)| {
            let (y, x) = (y as f64, x as f64);
            let reach = (self.half.at(y) + 0.007 * width).max(0.012 * width);
            (x - self.middle.at(y)).abs() < reach && y <= last && y >= first - 0.08 * width
        });
        let residual = |cell: (usize, usize)| {
            let seen = strip.seen[cell];
            let white = seen.xyz() * seen.w + 1.0 - seen.w;
            let darker = (strip.crease[cell] - white).dot(self.colour.towards) / 3.0_f64.sqrt();
            darker.max(0.5 * (seen.w - strip.alpha[cell]))
        };
        let allowed = strip.mask(|cell| {
            region[cell]
                && strip.seen[cell].w > 0.0
                && residual(cell) > 0.012
                && self.colour.holds(strip.seen[cell])
        });
        let seeds = strip.mask(|cell| {
            let clear = cell.0 > strip.radius + 2 && strip.alpha[cell] < 0.05;
            allowed[cell] && residual(cell) > 0.12 && clear
        });
        let traced = propagate(&seeds, &allowed, &square(3));
        for cell in dilate(&traced, &square(3), 1).points() {
            let alpha = strip.seen[cell].w;
            let fringe = region[cell] && alpha > 0.0 && alpha < 0.5 && strip.alpha[cell] < 0.2;
            on[cell] |= traced[cell] || fringe;
        }
    }
}

/// Where strands of the lash cross the crease.
fn crossings(frame: &Frame, crease_alpha: &Grid<f64>) -> Option<Mask> {
    let curve = centre_line(crease_alpha)?;
    let strip = Strip::read(frame, crease_alpha, &curve);
    let labels = label(&strip.below(), true);
    let mut crossed = strip.mask(|_| false);
    for (index, part) in labels.windows().into_iter().enumerate() {
        let own = |cell: &(usize, usize)| labels.map[*cell] as usize == index + 1;
        if let Some(strand) = Strand::read(&strip, part, own) {
            strand.mark(&strip, &mut crossed);
        }
    }
    let crossed = crossed.to_gray();
    Some(frame.original.map(|point| {
        let y = point.y - curve.at(point.x) + strip.radius as f64;
        at(&crossed, y, point.x, Edge::Constant) > 0.2
    }))
}

fn detect(image: &Rgba8, frame: &Frame) -> Option<Split> {
    let alpha = frame.rgba.map(|pixel| pixel[3]);
    let curve = separator(&alpha, true).or_else(|| separator(&alpha, false))?;
    let width = frame.rgba.w() as f64;
    let alpha = image.map(|pixel| f64::from(pixel[3]) / 255.0);
    let above = frame.original.zip(&alpha, |point, &alpha| {
        alpha > 0.0 && point.y < curve.at(point.x)
    });
    let labels = label(&above, true);
    let mut spans = vec![(f64::INFINITY, f64::NEG_INFINITY); labels.count];
    for (&label, point) in labels.map.data().iter().zip(frame.original.data()) {
        if label > 0 {
            let span = &mut spans[label as usize - 1];
            *span = (span.0.min(point.x), span.1.max(point.x));
        }
    }
    let long: Vec<bool> = spans.iter().map(|(a, b)| b - a >= 0.2 * width).collect();
    if !spans.iter().any(|(a, b)| b - a >= 0.35 * width) {
        return None;
    }
    let depths = labels.sums(&frame.original.map(|point| point.y));
    let depths: Vec<f64> = depths
        .into_iter()
        .zip(labels.areas())
        .zip(&long)
        .map(|((depth, area), &long)| {
            if long {
                depth / area as f64
            } else {
                f64::NEG_INFINITY
            }
        })
        .collect();
    let lowest = argmax(&depths) + 1;
    let mut crease = labels.mask(lowest);
    let fold = labels.mask_where(|label| long[label - 1] && label != lowest);
    let crease_alpha = alpha.zip(&crease, |&a, &kept| if kept { a } else { 0.0 });
    let crease_alpha = frame
        .coords
        .map(|&[y, x]| at(&crease_alpha, y, x, Edge::Constant));
    let occluded = crossings(frame, &crease_alpha)
        .map_or_else(|| crease.map(|_| false), |found| found.and(&crease));
    crease = crease.and_not(&occluded);
    let total: f64 = alpha.data().iter().sum();
    let fraction = alpha.select(&crease).iter().sum::<f64>() / total.max(1e-12);
    (fraction > 0.015 && fraction < 0.35).then_some(Split {
        crease,
        occluded,
        fold,
    })
}

fn complete(crease: &mut Rgba8, occluded: &Mask, frame: &Frame) {
    if !occluded.any() {
        return;
    }
    let columns = frame.rgba.w();
    let width = columns as f64;
    let alpha = crease.map(|pixel| f64::from(pixel[3]) / 255.0);
    let alpha = frame.coords.map(|&[y, x]| at(&alpha, y, x, Edge::Constant));
    let Some(curve) = centre_line(&alpha) else {
        return;
    };
    let radius = strip_radius(columns);
    let rows = 2 * radius + 1;
    let coords = Grid::from_fn(rows, columns, |row, column| {
        let x = column as f64;
        let y = row as f64 - radius as f64 + curve.at(x);
        at_rgb(&frame.coords, y, x, Edge::Nearest)
    });
    let premultiplied = crease.map(|pixel| {
        let [r, g, b, a] = pixel.map(|v| f64::from(v) / 255.0);
        [r * a, g * a, b * a, a]
    });
    let mut profile = coords.map(|&[y, x]| at_rgb(&premultiplied, y, x, Edge::Constant));
    let occluded = occluded.to_gray();
    let missing = coords.map(|&[y, x]| at(&occluded, y, x, Edge::Constant));
    let expected = median_filter(
        &profile.map(|pixel| pixel[3]),
        (1, round(0.14 * width) | 1),
        Edge::Reflect,
    );
    let bad = missing.zip(&expected, |&missing, &alpha| missing > 0.1 && alpha > 0.15);
    let bad = dilate_1d(&bad.any_column(), 1);
    let mut blend = vec![0.0; columns];
    for run in runs(&bad) {
        if run.len() as f64 > 0.08 * width || run.start < 4 || run.end + 3 >= columns {
            continue;
        }
        let anchors = [run.start - 3, run.start - 1, run.end, run.end + 2];
        let strength = anchors.map(|x| profile.column(x).iter().map(|v| v[3]).sum::<f64>());
        let weakest = strength.into_iter().fold(f64::INFINITY, f64::min);
        let strongest = strength.into_iter().fold(0.0, f64::max);
        if anchors.iter().any(|&x| bad[x]) || weakest < 1.0 || strongest > 2.0 * weakest {
            continue;
        }
        let xs = anchors.map(|x| x as f64);
        for y in 0..rows {
            for c in 0..4 {
                let curve = Pchip::new(&xs, &anchors.map(|x| profile[(y, x)][c]));
                for x in run.clone() {
                    profile[(y, x)][c] = curve.at(x as f64);
                }
            }
        }
        for x in run.clone() {
            blend[x] = ((x - run.start + 1).min(run.end - x) as f64 / 2.0).min(1.0);
        }
    }
    let xs: Vec<f64> = (0..columns).map(|x| x as f64).collect();
    for (i, point) in frame.original.data().iter().enumerate() {
        let amount = interp_or(point.x, &xs, &blend, 0.0, 0.0);
        let normal = point.y - curve.at(point.x) + radius as f64;
        if amount <= 0.0 || normal < 0.0 || normal >= 2.0 * radius as f64 {
            continue;
        }
        let sampled = at_rgb(&profile, normal, point.x, Edge::Constant);
        let under = premultiplied.data()[i];
        let [r, g, b, a]: [f64; 4] =
            std::array::from_fn(|c| under[c] * (1.0 - amount) + sampled[c] * amount);
        let [r, g, b] = [r, g, b].map(|v| v / a.max(1e-12));
        let output = [r, g, b, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8);
        let pixel = &mut crease.data_mut()[i];
        if pixel[3] > 0 || output[3] > 0 {
            *pixel = output;
        }
    }
}

#[must_use]
pub fn split_paint(image: &Rgba8, uv_to_eye: DAffine2) -> Option<Paint> {
    let frame = rectify(image, uv_to_eye)?;
    let split = detect(image, &frame)?;
    let cut = |mask: &Mask| {
        image.zip(mask, |&[r, g, b, a], &kept| {
            [r, g, b, if kept { a } else { 0 }]
        })
    };
    let lash = cut(&split.crease.or(&split.fold).not());
    let mut crease = cut(&split.crease);
    complete(&mut crease, &split.occluded, &frame);
    for cell in split.fold.points() {
        crease[cell] = image[cell];
    }
    Some(Paint { lash, crease })
}
