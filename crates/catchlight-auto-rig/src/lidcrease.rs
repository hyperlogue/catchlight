use glam::{DAffine2, DMat2, DVec2};

use crate::grid::{Grid, Mask, Rgba8};
use crate::ops::filter::{Edge, median_1d};
use crate::ops::label::{label, runs};
use crate::ops::math::{Polynomial, argmax, median};
use crate::ops::sample::at_rgb;

const FRAME_MAX: f64 = 768.0;

pub struct Paint {
    pub lash: Rgba8,
    pub crease: Rgba8,
}

struct Split {
    crease: Mask,
    fold: Mask,
}

struct Frame {
    rgba: Grid<[f64; 4]>,
    original: Grid<DVec2>,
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
    Some(Frame { rgba, original })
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
    let crease = labels.mask(lowest);
    let fold = labels.mask_where(|label| long[label - 1] && label != lowest);
    let total: f64 = alpha.data().iter().sum();
    let fraction = alpha.select(&crease).iter().sum::<f64>() / total.max(1e-12);
    (fraction > 0.015 && fraction < 0.35).then_some(Split { crease, fold })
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
    for cell in split.fold.points() {
        crease[cell] = image[cell];
    }
    Some(Paint { lash, crease })
}
