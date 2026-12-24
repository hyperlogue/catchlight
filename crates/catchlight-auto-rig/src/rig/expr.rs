use std::iter;

use glam::{DVec2, dvec2};

use super::expression_guides::{Contour, MouthShape};
use super::frame::{Eye, Roll};
use super::layers::{Layer, Rect};
use crate::grid::{Grid, Mask};
use crate::ops::math::{self, Pchip, interp, linspace, smoothstep};
use crate::ops::morph;

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub xs: Vec<f64>,
    pub top: Vec<f64>,
    pub bottom: Vec<f64>,
    pub centre: Vec<f64>,
}

impl Profile {
    #[must_use]
    pub fn top_at(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.top)
    }

    #[must_use]
    pub fn bottom_at(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.bottom)
    }

    #[must_use]
    pub fn centre_at(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.centre)
    }
}

#[must_use]
pub fn grid(
    layer: &Layer,
    roll: &Roll,
    bounds: &Rect,
    step: f64,
) -> (Vec<f64>, Vec<f64>, Grid<f64>) {
    let xs = math::arange(bounds.x0, bounds.x1 + step, step);
    let ys = math::arange(bounds.y0, bounds.y1 + step, step);
    let alpha = Grid::from_fn(ys.len(), xs.len(), |y, x| {
        layer.sample(roll.to_canvas(dvec2(xs[x], ys[y])))
    });
    (xs, ys, alpha)
}

fn padded(values: &[f64], by: usize) -> Vec<f64> {
    let (first, last) = (values[0], values[values.len() - 1]);
    iter::repeat_n(first, by)
        .chain(values.iter().copied())
        .chain(iter::repeat_n(last, by))
        .collect()
}

fn averaged(values: &[f64], by: usize) -> Vec<f64> {
    let count = 2 * by + 1;
    math::convolve_valid(&padded(values, by), &vec![1.0 / count as f64; count])
}

fn column_span(mask: &Mask, x: usize) -> Option<(usize, usize)> {
    let top = (0..mask.h()).find(|&y| mask[(y, x)])?;
    let bottom = (top..mask.h()).rev().find(|&y| mask[(y, x)])?;
    Some((top, bottom))
}

#[must_use]
pub fn profile(
    layer: &Layer,
    roll: &Roll,
    bounds: &Rect,
    step: f64,
    threshold: f64,
) -> Option<Profile> {
    let (xs, ys, alpha) = grid(layer, roll, bounds, step);
    let solid = alpha.map(|&a| a >= threshold);
    let mut out = Profile {
        xs: Vec::new(),
        top: Vec::new(),
        bottom: Vec::new(),
        centre: Vec::new(),
    };
    for (column, &x) in xs.iter().enumerate() {
        let Some((top, bottom)) = column_span(&solid, column) else {
            continue;
        };
        let (mut moment, mut mass) = (0.0, 0.0);
        for (row, y) in ys.iter().enumerate() {
            if solid[(row, column)] {
                moment += alpha[(row, column)] * y;
                mass += alpha[(row, column)];
            }
        }
        out.xs.push(x);
        out.top.push(ys[top]);
        out.bottom.push(ys[bottom]);
        out.centre.push(moment / f64::max(mass, 1e-9));
    }
    if out.xs.len() < 2 {
        return None;
    }
    let k = ((out.xs.len() as f64 * 0.04).round_ties_even() as usize).max(1);
    let median: Vec<f64> = padded(&out.centre, 2 * k)
        .windows(4 * k + 1)
        .map(math::median)
        .collect();
    out.centre = averaged(&median, k);
    Some(out)
}

#[must_use]
pub fn arch(u: f64) -> f64 {
    2.0 * (u * (1.0 - u)).max(0.0).sqrt()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    first: f64,
    last: f64,
    gain: Pchip,
}

impl Curve {
    #[must_use]
    pub fn new(samples: &[f64]) -> Self {
        let count = samples.len();
        assert!(count >= 4);
        let (first, last) = (samples[0], samples[count - 1]);
        let at = linspace(0.0, 1.0, count);
        let mut gain: Vec<f64> = samples
            .iter()
            .zip(&at)
            .map(|(s, u)| (s - first - (last - first) * u) / arch(*u))
            .collect();
        let end = |near: f64, far: f64| {
            let value = 2.0 * near - far;
            if value * near > 0.0 { value } else { 0.0 }
        };
        gain[0] = end(gain[1], gain[2]);
        gain[count - 1] = end(gain[count - 2], gain[count - 3]);
        Self {
            first,
            last,
            gain: Pchip::new(&at, &gain),
        }
    }

    #[must_use]
    pub fn at(&self, u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        self.first + (self.last - self.first) * u + arch(u) * self.gain.at(u)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lip {
    Upper,
    Lower,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    xs: Vec<f64>,
    top: Vec<f64>,
    bottom: Vec<f64>,
    height: f64,
    pub x0: f64,
    pub x1: f64,
    pub seam: [DVec2; 2],
    pub inset: f64,
    pub seam_curve: Option<Curve>,
    /// How far the closed line's ink reaches below the seam, by the share of
    /// the way across.
    pub seam_ink: Option<Contour>,
    pub reach: Option<f64>,
}

impl Hole {
    #[must_use]
    pub fn new(xs: Vec<f64>, top: Vec<f64>, bottom: Vec<f64>, seam: [DVec2; 2]) -> Self {
        assert!(!xs.is_empty() && xs.len() == top.len() && xs.len() == bottom.len());
        let height = top
            .iter()
            .zip(&bottom)
            .map(|(top, bottom)| bottom - top)
            .fold(f64::NEG_INFINITY, f64::max);
        Self {
            x0: xs[0],
            x1: xs[xs.len() - 1],
            xs,
            top,
            bottom,
            height,
            seam,
            inset: 0.0,
            seam_curve: None,
            seam_ink: None,
            reach: None,
        }
    }

    #[must_use]
    pub fn xs(&self) -> &[f64] {
        &self.xs
    }

    #[must_use]
    pub fn top(&self) -> &[f64] {
        &self.top
    }

    #[must_use]
    pub fn bottom(&self) -> &[f64] {
        &self.bottom
    }

    #[must_use]
    pub const fn height(&self) -> f64 {
        self.height
    }

    #[must_use]
    pub fn span(&self) -> f64 {
        self.x1 - self.x0
    }

    #[must_use]
    pub const fn centre(&self) -> f64 {
        f64::midpoint(self.x0, self.x1)
    }

    #[must_use]
    pub fn seam_y(&self, x: f64) -> f64 {
        let [a, b] = self.seam;
        let t = self.across(x);
        let bow = self.seam_curve.as_ref().map_or(0.0, |c| c.at(t));
        a.y + (b.y - a.y) * t + (b.x - a.x) * bow
    }

    fn across(&self, x: f64) -> f64 {
        let [a, b] = self.seam;
        ((x - a.x) / (b.x - a.x).max(1e-6)).clamp(0.0, 1.0)
    }

    /// Straight from one corner to the other, without the seam's bow.
    #[must_use]
    pub fn chord_y(&self, x: f64) -> f64 {
        let [a, b] = self.seam;
        a.y + (b.y - a.y) * self.across(x)
    }

    #[must_use]
    pub fn edges(&self, x: f64) -> (f64, f64, f64) {
        let seam = self.seam_y(x);
        if x > self.x0 && x < self.x1 {
            let top = interp(x, &self.xs, &self.top);
            let bottom = interp(x, &self.xs, &self.bottom);
            (top.min(seam), bottom.max(seam), seam)
        } else {
            (seam, seam, seam)
        }
    }

    #[must_use]
    pub fn edge(&self, x: f64, lip: Lip) -> f64 {
        let (top, bottom, _) = self.edges(x);
        match lip {
            Lip::Upper => top,
            Lip::Lower => bottom,
        }
    }
}

fn mouth_step(bounds: &Rect) -> f64 {
    (bounds.w().min(bounds.h()) / 120.0).max(0.1)
}

#[must_use]
pub fn mouth_hole(
    ring: Option<&Layer>,
    cavity: Option<&Layer>,
    roll: &Roll,
    bounds: &Rect,
) -> Option<Hole> {
    let step = mouth_step(bounds);
    let solid = |layer: &Layer| {
        let (xs, ys, alpha) = grid(layer, roll, &bounds.pad(0.05, 0.0), step);
        (xs, ys, alpha.map(|&a| a >= 0.5))
    };
    let columns = |mask: &Mask| {
        let (h, w) = mask.shape();
        (0..w).filter(|&x| (0..h).any(|y| mask[(y, x)])).count()
    };
    let cavity = cavity.map(solid);
    let least = cavity.as_ref().map_or(0, |(_, _, mask)| columns(mask));
    let inside = ring.and_then(|ring| {
        let (xs, ys, ring) = solid(ring);
        let hole = morph::fill_holes(&ring).and_not(&ring);
        // A pinhole in the lips is not the opening.
        let wide = columns(&hole);
        let opens = 2 * wide >= least && 4 * wide >= columns(&ring);
        opens.then(|| measured_hole(&xs, &ys, &hole, step))?
    });
    inside.or_else(|| {
        let (xs, ys, cavity) = cavity?;
        measured_hole(&xs, &ys, &cavity, step)
    })
}

#[must_use]
pub fn lip_ends(ring: &Layer, roll: &Roll, bounds: &Rect) -> Option<[DVec2; 2]> {
    let (xs, ys, alpha) = grid(ring, roll, &bounds.pad(0.05, 0.0), mouth_step(bounds));
    let end = |column: usize| {
        let rows: Vec<f64> = (0..ys.len())
            .filter(|&row| alpha[(row, column)] >= 0.5)
            .map(|row| ys[row])
            .collect();
        let y = rows.iter().sum::<f64>() / rows.len() as f64;
        (!rows.is_empty()).then(|| dvec2(xs[column], y))
    };
    let ends: Vec<DVec2> = (0..xs.len()).filter_map(end).collect();
    let [a, _, .., b] = ends[..] else {
        return None;
    };
    Some([a, b])
}

#[must_use]
pub fn sheet_hole([a, b]: [DVec2; 2], shape: &MouthShape) -> Hole {
    let span = b.x - a.x;
    let half = span * shape.width / 2.0;
    let left = f64::midpoint(a.x, b.x) - half;
    let (upper, lower) = (Curve::new(&shape.upper), Curve::new(&shape.lower));
    let u = linspace(0.0, 1.0, 1025);
    let x: Vec<f64> = u.iter().map(|u| left + u * 2.0 * half).collect();
    let line = |x: f64| interp(x, &[a.x, b.x], &[a.y, b.y]);
    let edge = |curve: &Curve, pick: fn(f64, f64) -> f64| {
        u.iter()
            .zip(&x)
            .map(|(&u, &x)| pick(line(x) + span * curve.at(u), line(x)))
            .collect()
    };
    let (top, bottom) = (edge(&upper, f64::min), edge(&lower, f64::max));
    let seam = [left, left + 2.0 * half].map(|x| dvec2(x, line(x)));
    Hole::new(x, top, bottom, seam)
}

const HOLE_INSET: f64 = 1.5;

fn measured_hole(xs: &[f64], ys: &[f64], mask: &Mask, step: f64) -> Option<Hole> {
    let columns: Vec<(f64, (usize, usize))> = (0..xs.len())
        .filter_map(|x| Some((xs[x], column_span(mask, x)?)))
        .collect();
    if columns.len() < 3 {
        return None;
    }
    let k = ((columns.len() as f64 * 0.03).round_ties_even() as usize).max(1);
    let edge = |pick: fn(&(usize, usize)) -> usize| {
        let rows: Vec<f64> = columns.iter().map(|(_, span)| ys[pick(span)]).collect();
        averaged(&rows, k)
    };
    let (mut top, mut bottom) = (edge(|span| span.0), edge(|span| span.1));
    for (top, bottom) in top.iter_mut().zip(&mut bottom) {
        let middle = f64::midpoint(*top, *bottom);
        *top = (*top + HOLE_INSET * step).min(middle);
        *bottom = (*bottom - HOLE_INSET * step).max(middle);
    }
    let mut xs: Vec<f64> = columns.iter().map(|(x, _)| *x).collect();
    let last = xs.len() - 1;
    let ends = [(0, -step), (last, step)]
        .map(|(i, out)| dvec2(xs[i] + out, f64::midpoint(top[i], bottom[i])));
    for (values, [first, last]) in [
        (&mut xs, ends.map(|end| end.x)),
        (&mut top, ends.map(|end| end.y)),
        (&mut bottom, ends.map(|end| end.y)),
    ] {
        values.insert(0, first);
        values.push(last);
    }
    Some(Hole {
        inset: HOLE_INSET * step,
        ..Hole::new(xs, top, bottom, ends)
    })
}

#[must_use]
pub fn mouth_closed(p: DVec2, hole: &Hole) -> DVec2 {
    let (top, bottom, seam) = hole.edges(p.x);
    let over = if bottom > top { hole.inset } else { 0.0 };
    let slack = 1e-6 * hole.height.max(1.0);
    let y = if p.y <= top + slack {
        p.y + (seam - top) + over
    } else if p.y >= bottom - slack {
        p.y - (bottom - seam) - over
    } else {
        seam + (p.y - f64::midpoint(top, bottom)) * 0.02
    };
    dvec2(p.x, y)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    left: DVec2,
    right: DVec2,
    sag: f64,
    curve: Option<[Vec<f64>; 2]>,
}

impl Closure {
    #[must_use]
    pub fn of(eye: &Eye) -> Self {
        let [left, right] = eye.corners;
        let trough = eye.opening.y0 + eye.opening.h() * 0.72;
        Self {
            left,
            right,
            sag: (trough - f64::midpoint(left.y, right.y)).max(0.0),
            curve: None,
        }
    }

    #[must_use]
    pub fn with_curve(self, samples: &[f64], height: f64) -> Self {
        assert!(samples.len() >= 2);
        let at = linspace(0.0, 1.0, samples.len());
        let curve: Vec<_> = samples.iter().map(|s| s * height).collect();
        let chord = f64::midpoint(curve[0], curve[curve.len() - 1]);
        Self {
            sag: interp(0.5, &at, &curve) - chord,
            curve: Some([at, curve]),
            ..self
        }
    }

    // Continue the tangent past the corners and ease it out at the lash tips.
    fn arch(&self, x: f64) -> f64 {
        let width = (self.right.x - self.left.x).max(1e-6);
        let n = (x - f64::midpoint(self.left.x, self.right.x)).abs() / (width / 2.0);
        if n <= 1.0 {
            1.0 - n * n
        } else {
            let d = (n - 1.0).min(1.0);
            -2.0 * d + d * d
        }
    }

    #[must_use]
    pub fn smile_lift(&self, p: DVec2, height: f64, open: f64) -> f64 {
        let arch = self.arch(p.x);
        let below = (p.y - self.y(p.x)) / height.max(1e-6);
        let lower = smoothstep((below + 0.16) / 0.62);
        let raised = height * 0.26 * lower * (0.3 + 0.7 * arch.max(0.0));

        // At closure the mask rows must coincide. Only add the bend
        // missing from the existing lash, including a hand-drawn one.
        let shut = (self.sag + 0.19 * height).clamp(0.0, 0.6 * height) * arch;
        raised * open + shut * (1.0 - open)
    }

    #[must_use]
    pub fn y(&self, x: f64) -> f64 {
        let width = (self.right.x - self.left.x).max(1e-6);
        let t = (x - self.left.x) / width;
        let line = self.left.y + (self.right.y - self.left.y) * (x - self.left.x) / width;
        let Some([at, curve]) = &self.curve else {
            return line + self.sag * self.arch(x);
        };
        let last = curve.len() - 1;
        let before = (curve[1] - curve[0]) * last as f64 * t.min(0.0);
        let after = (curve[last] - curve[last - 1]) * last as f64 * (t - 1.0).max(0.0);
        line + interp(t, at, curve) + before + after
    }
}

#[must_use]
pub fn mouth_expression_strength(opening: f64) -> f64 {
    (2.0 * (1.0 - opening)).clamp(0.0, 1.0)
}

#[must_use]
pub fn lash_offset(offset: f64, core: f64, scale: f64) -> f64 {
    let band = offset.clamp(-core, core);
    band + (offset - band) * scale
}

#[must_use]
pub fn blink(
    points: &[DVec2],
    closure: &Closure,
    centre: Option<&Profile>,
    squash: f64,
    share: f64,
) -> Vec<DVec2> {
    let mean = points.iter().map(|p| p.y).sum::<f64>() / points.len() as f64;
    points
        .iter()
        .map(|p| {
            let middle = centre.map_or(mean, |centre| centre.centre_at(p.x));
            let target = closure.y(p.x) + (p.y - middle) * squash;
            dvec2(p.x, p.y + (target - p.y) * share)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    const LEVEL: Roll = Roll {
        angle: 0.0,
        pivot: DVec2::ZERO,
    };

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    fn lips(solid: impl Fn(f64) -> bool) -> Layer {
        let image = Rgba8::from_fn(20, 40, |y, x| {
            let (u, v) = ((x as f64 - 19.5) / 18.0, (y as f64 - 9.5) / 8.0);
            [90, 20, 20, if solid(u * u + v * v) { 255 } else { 0 }]
        });
        Layer::new("mouth", [100.0, 50.0, 40.0, 20.0], image)
    }

    #[test]
    fn a_curve_passes_through_its_samples() {
        let samples = [0.1, 0.4, 0.6, 0.5, 0.2, 0.0, -0.1];
        let curve = Curve::new(&samples);
        for (i, sample) in samples.iter().enumerate() {
            close(curve.at(i as f64 / 6.0), *sample);
        }
        close(curve.at(-1.0), 0.1);
        close(curve.at(0.25), 0.520_559_731_946_169);
    }

    #[test]
    fn a_ring_is_measured_by_its_hole() {
        let ring = lips(|r| (0.4..1.0).contains(&r));
        let bounds = ring.bbox(0.5).unwrap();
        let hole = mouth_hole(Some(&ring), None, &LEVEL, &bounds).unwrap();
        assert!(hole.x0 > 106.0 && hole.x1 < 134.0 && hole.span() > 20.0);
        assert!(hole.height() > 8.0 && hole.height() < 11.0);
        let (top, bottom, seam) = hole.edges(120.0);
        assert!(top < seam && seam < bottom);
        assert_eq!(hole.edges(90.0).0, hole.edges(90.0).1);
        for y in [top, bottom] {
            let closed = mouth_closed(dvec2(120.0, y), &hole);
            assert!((closed.y - seam).abs() <= hole.inset + 1e-9);
        }
        let line = lips(|r| r < 1.0);
        assert!(mouth_hole(Some(&line), None, &LEVEL, &bounds).is_none());
        let cavity = mouth_hole(Some(&line), Some(&line), &LEVEL, &bounds).unwrap();
        assert!(cavity.span() > hole.span());
        let pinhole = lips(|r| (0.12..1.0).contains(&r));
        let alone = mouth_hole(Some(&pinhole), None, &LEVEL, &bounds).unwrap();
        assert!(alone.span() < cavity.span() / 2.0);
        let found = mouth_hole(Some(&pinhole), Some(&line), &LEVEL, &bounds).unwrap();
        assert_eq!(found.span(), cavity.span());
        let speck = lips(|r| (0.03..1.0).contains(&r));
        assert!(mouth_hole(Some(&speck), None, &LEVEL, &bounds).is_none());
    }

    #[test]
    fn a_lid_closes_onto_its_curve() {
        let eye = Eye {
            opening: Rect::new(0.0, 0.0, 10.0, 10.0),
            corners: [dvec2(0.0, 4.0), dvec2(10.0, 6.0)],
            lash: [dvec2(0.0, 4.0), dvec2(10.0, 6.0)],
            region: Rect::new(0.0, 0.0, 10.0, 10.0),
            iris: None,
            room: [0.0; 2],
        };
        let closure = Closure::of(&eye);
        close(closure.y(5.0), 5.0 + 2.2);
        close(closure.y(0.0), 4.0);
        close(closure.y(15.0), 7.0 - 2.2);
        let curved = closure.clone().with_curve(&[0.0, 0.5, 0.0], 4.0);
        close(curved.y(5.0), 7.0);
        close(curved.y(12.0), 6.4 - 0.8);
        let lash = [dvec2(5.0, 1.0), dvec2(5.0, 3.0)];
        let shut = blink(&lash, &closure, None, 0.5, 1.0);
        close(shut[0].y, 7.2 - 0.5);
        close(shut[1].y, 7.2 + 0.5);
        close(lash_offset(-5.0, 2.0, 0.5), -3.5);
    }

    #[test]
    fn a_smile_raises_the_lower_lid_and_turns_a_blink_into_an_arch() {
        let eye = Eye {
            opening: Rect::new(0.0, 0.0, 20.0, 10.0),
            corners: [dvec2(0.0, 4.0), dvec2(20.0, 6.0)],
            lash: [dvec2(0.0, 4.0), dvec2(20.0, 6.0)],
            region: Rect::new(0.0, 0.0, 20.0, 10.0),
            iris: None,
            room: [0.0; 2],
        };
        let lid = Closure::of(&eye);
        let lift = |x, y, open| lid.smile_lift(dvec2(x, y), eye.opening.h(), open);
        close(lift(10.0, 0.0, 1.0), 0.0);
        assert!(lift(10.0, 10.0, 1.0) > 0.0);
        close(lift(0.0, 4.0, 0.0), 0.0);
        close(lift(20.0, 6.0, 0.0), 0.0);
        assert!(lid.y(10.0) - lift(10.0, 0.0, 0.0) < 4.0);
        for x in 0..=20 {
            let x = f64::from(x);
            close(lift(x, 0.0, 0.0), lift(x, 10.0, 0.0));
        }
        let smiling = lid.with_curve(&[0.0, -0.25, 0.0], 10.0);
        close(smiling.smile_lift(dvec2(10.0, 2.0), 10.0, 0.0), 0.0);
    }

    #[test]
    fn a_slanted_stroke_has_a_smooth_centre() {
        let image = Rgba8::from_fn(20, 40, |y, x| {
            let on = (2..38).contains(&x) && (x / 4 + 2..x / 4 + 6).contains(&y);
            [0, 0, 0, if on { 255 } else { 0 }]
        });
        let lash = Layer::new("eyelash-l", [0.0, 0.0, 40.0, 20.0], image);
        let bounds = lash.bbox(0.5).unwrap();
        let found = profile(&lash, &LEVEL, &bounds, 0.5, 0.35).unwrap();
        assert!((found.centre_at(20.0) - 8.75).abs() < 0.6);
        assert!(found.top_at(20.0) < found.centre_at(20.0));
        assert!(found.bottom_at(20.0) > found.centre_at(20.0));
        assert!(profile(&lash, &LEVEL, &bounds, 0.5, 2.0).is_none());
    }
}
