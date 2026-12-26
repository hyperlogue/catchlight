use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use super::frame::Roll;
use super::layers::{Layer, Rect};
use crate::grid::{Mask, Rgba8, Window};
use crate::ops::color::luma;
use crate::ops::math::{arange, linspace};
use crate::ops::mesh::{FIND_SIMPLEX_TOLERANCE, KdTree, Locator, Triangle, delaunay};
use crate::ops::resample::gaussian;
use crate::ops::{cv, morph, par};

/// Texels along a side that suffice to mesh a layer.
const SHARPEST: usize = 1024;
pub const COVER: f64 = 0.02;
const MARGIN: usize = 3;
const HAIR_FILL: usize = 48;

/// The mesh that a piece is drawn on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartMesh {
    /// In pixels of the drawing.
    pub verts: Vec<DVec2>,
    /// Where each vertex lies on the picture, from 0 to 1.
    pub uvs: Vec<DVec2>,
    /// The vertices of each triangle, by their numbers.
    pub tris: Vec<Triangle>,
}

impl PartMesh {
    /// A mesh of your own, on which each vertex shows the place of `layer` it
    /// lies on.
    #[must_use]
    pub fn new(layer: &Layer, verts: Vec<DVec2>, tris: Vec<Triangle>) -> Self {
        Self {
            uvs: verts.iter().map(|&p| layer.uv(p)).collect(),
            verts,
            tris,
        }
    }

    /// An even grid over `layer` with `cells` along its longer side, without
    /// those that show no paint.
    #[must_use]
    pub fn grid(layer: &Layer, cells: usize) -> Self {
        painted_grid(layer, cells)
    }

    fn used(verts: &[DVec2], uvs: &[DVec2], tris: Vec<Triangle>) -> Self {
        Self::indexed(verts, uvs, tris).0
    }

    pub(super) fn indexed(
        verts: &[DVec2],
        uvs: &[DVec2],
        mut tris: Vec<Triangle>,
    ) -> (Self, Vec<usize>) {
        let mut place = vec![usize::MAX; verts.len()];
        for &i in tris.iter().flatten() {
            place[i] = 0;
        }
        let mut used = Vec::new();
        for (old, index) in place.iter_mut().enumerate() {
            if *index != usize::MAX {
                *index = used.len();
                used.push(old);
            }
        }
        for corner in tris.as_flattened_mut() {
            *corner = place[*corner];
        }
        let mesh = Self {
            verts: used.iter().map(|&i| verts[i]).collect(),
            uvs: used.iter().map(|&i| uvs[i]).collect(),
            tris,
        };
        (mesh, used)
    }

    /// The vertex at `p`, added by splitting the triangle that holds it.
    /// None outside the mesh, or on an edge, where a split would leave a
    /// flat triangle.
    pub fn insert(&mut self, p: DVec2) -> Option<usize> {
        const EDGE: f64 = 1e-6;
        for at in 0..self.tris.len() {
            let corners = self.tris[at];
            let [a, b, c] = corners.map(|i| self.verts[i]);
            let area = (b - a).perp_dot(c - a);
            if area.abs() < 1e-12 {
                continue;
            }
            let weights = [
                (b - p).perp_dot(c - p),
                (c - p).perp_dot(a - p),
                (a - p).perp_dot(b - p),
            ]
            .map(|part| part / area);
            if weights.iter().any(|&w| w < -EDGE) {
                continue;
            }
            if let Some(corner) = weights.iter().position(|&w| w > 1.0 - EDGE) {
                return Some(corners[corner]);
            }
            if weights.iter().any(|&w| w < EDGE) {
                return None;
            }
            let uv = corners
                .iter()
                .zip(weights)
                .map(|(&i, w)| self.uvs[i] * w)
                .sum();
            let [i, j, k] = corners;
            let new = self.verts.len();
            self.verts.push(p);
            self.uvs.push(uv);
            self.tris[at] = [i, j, new];
            self.tris.extend([[j, k, new], [k, i, new]]);
            return Some(new);
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Feature,
    Skin,
    Hair,
    Body,
}

impl Detail {
    const fn steps(self) -> (f64, f64) {
        match self {
            Self::Feature => (1.0 / 14.0, 1.0 / 4.0),
            Self::Skin => (1.0 / 10.0, 1.0 / 5.0),
            Self::Hair => (1.0 / 28.0, 1.0 / 7.0),
            Self::Body => (1.0 / 12.0, 1.0 / 4.0),
        }
    }

    fn fill(self, tag: &str) -> Option<usize> {
        match self {
            Self::Hair => Some(HAIR_FILL),
            Self::Body => Some(24),
            Self::Feature | Self::Skin => (tag == "face").then_some(14),
        }
    }
}

#[must_use]
pub fn split_at_row(mesh: &PartMesh, y: f64) -> PartMesh {
    let height = |i: usize| mesh.verts[i].y - y;
    let (crossing, mut tris): (Vec<Triangle>, Vec<Triangle>) = mesh
        .tris
        .iter()
        .partition(|t| t.iter().any(|&i| height(i) < 0.0) && t.iter().any(|&i| height(i) > 0.0));
    let (mut verts, mut uvs) = (mesh.verts.clone(), mesh.uvs.clone());
    let mut cuts: BTreeMap<[usize; 2], usize> = BTreeMap::new();
    for [i, j, k] in crossing {
        for sign in [-1.0, 1.0] {
            let mut polygon = Vec::with_capacity(4);
            for [i, j] in [[i, j], [j, k], [k, i]] {
                let (a, b) = (height(i), height(j));
                if sign * a >= 0.0 {
                    polygon.push(i);
                }
                if a * b < 0.0 {
                    polygon.push(*cuts.entry([i.min(j), i.max(j)]).or_insert_with(|| {
                        let t = -a / (b - a);
                        let x = verts[i].x + t * (verts[j].x - verts[i].x);
                        verts.push(dvec2(x, y));
                        uvs.push(uvs[i] + t * (uvs[j] - uvs[i]));
                        verts.len() - 1
                    }));
                }
            }
            tris.extend((2..polygon.len()).map(|n| [polygon[0], polygon[n - 1], polygon[n]]));
        }
    }
    PartMesh { verts, uvs, tris }
}

pub(super) fn resample(line: &[(i32, i32)], step: f64, closed: bool) -> Vec<DVec2> {
    let mut points: Vec<DVec2> = line
        .iter()
        .map(|&(x, y)| dvec2(f64::from(x), f64::from(y)))
        .collect();
    if closed {
        points.push(points[0]);
    }
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let count = (pair[0].distance(pair[1]) / step).ceil().max(1.0);
        let at = |i: usize| pair[0] + (pair[1] - pair[0]) * (i as f64 / count);
        out.extend((0..count as usize).map(at));
    }
    if !closed {
        out.extend(points.last());
    }
    out
}

fn outline(region: &Mask, eps: f64, step: f64) -> Vec<DVec2> {
    cv::find_contours_external(region)
        .iter()
        .flat_map(|contour| {
            if contour.len() < 3 {
                let point = |&(x, y): &(i32, i32)| dvec2(f64::from(x), f64::from(y));
                contour.iter().map(point).collect()
            } else {
                resample(&cv::approx_poly(contour, eps, true), step, true)
            }
        })
        .collect()
}

fn lines(layer: &Layer, inner: &Mask, step: f64) -> Vec<Vec<DVec2>> {
    let light = layer
        .image
        .map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)));
    let light = gaussian(&light, 1.0).map(|&light| light.round() as u8);
    let edges = cv::canny(&light, 80, 160).and(inner);
    cv::find_contours_all(&edges)
        .iter()
        .filter(|line| cv::arc_length(line, false) >= 8.0 * step)
        .map(|line| resample(&cv::approx_poly(line, step / 4.0, false), step, false))
        .collect()
}

fn rectangle(layer: &Layer) -> PartMesh {
    let unit = [DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y];
    PartMesh {
        verts: unit.map(|uv| layer.to_canvas(uv * layer.size())).to_vec(),
        uvs: unit.to_vec(),
        tris: vec![[0, 1, 2], [0, 2, 3]],
    }
}

fn raster<'a>(
    points: &[DVec2],
    tris: impl Iterator<Item = &'a Triangle>,
    (h, w): (usize, usize),
) -> Mask {
    let mut drawn = Mask::new(h, w, false);
    for t in tris {
        let corners = t.map(|i| {
            let p = ((points[i] - 0.5) * 4.0).map(f64::round_ties_even);
            (p.x as i32, p.y as i32)
        });
        cv::fill_convex_poly(&mut drawn, &corners, true, 2);
    }
    drawn
}

fn farther_than(points: &mut Vec<DVec2>, others: &[DVec2], distance: f64) {
    let tree = KdTree::new(others);
    points.retain(|&p| tree.nearest(p).0 > distance);
}

/// `mesh` drawn from `layer`'s image instead, vertex for vertex.
#[must_use]
pub fn mapped_onto(mesh: &PartMesh, layer: &Layer) -> PartMesh {
    let size = layer.size();
    PartMesh {
        uvs: mesh
            .verts
            .iter()
            .map(|&v| layer.to_texel(v) / size)
            .collect(),
        ..mesh.clone()
    }
}

/// `layer` at a share of its resolution, where a texel is as opaque as the
/// most opaque one it stands for.
fn shrunk(layer: &Layer, by: usize) -> Layer {
    let (h, w) = layer.image.shape();
    let (rows, cols) = (h.div_ceil(by), w.div_ceil(by));
    let image = Rgba8::par_from_fn(rows, cols, |y, x| {
        let (mut sum, mut most) = ([0; 4], 0);
        for y in y * by..((y + 1) * by).min(h) {
            for &[r, g, b, alpha] in &layer.image.row(y)[x * by..((x + 1) * by).min(w)] {
                let weight = u32::from(alpha);
                for (sum, value) in sum.iter_mut().zip([r, g, b, 1]) {
                    *sum += u32::from(value) * weight;
                }
                most = most.max(alpha);
            }
        }
        let [r, g, b] = [sum[0], sum[1], sum[2]].map(|v| (v / sum[3].max(1)) as u8);
        [r, g, b, most]
    });
    let [x, y, width, height] = layer.place;
    let grown = |length: f64, n: usize, of: usize| length * (n * by) as f64 / of as f64;
    Layer {
        tag: layer.tag.clone(),
        ..Layer::new(
            &*layer.name,
            [x, y, grown(width, cols, w), grown(height, rows, h)],
            image,
        )
    }
}

#[must_use]
pub fn contour_mesh(layer: &Layer, detail: Detail) -> PartMesh {
    let (rows, cols) = layer.alpha.shape();
    let shrink = rows.max(cols) / SHARPEST;
    if shrink > 1 {
        let mesh = contour_mesh(&shrunk(layer, shrink), detail);
        return mapped_onto(&mesh, layer);
    }
    let size = layer.size();
    let cover = layer.alpha.map(|&alpha| alpha > COVER as f32);
    let Some(window) = cover.bounds() else {
        return rectangle(layer);
    };
    let at = |mask: &Mask, p: DVec2| {
        let cell = p.clamp(DVec2::ZERO, size - 1.0);
        mask[(cell.y as usize, cell.x as usize)]
    };
    let side = window.w().max(window.h()) as f64;
    let (contour_step, fill_step) = detail.steps();
    let step = (side * contour_step).max(3.0);
    let pad = MARGIN + 1;
    let grown = cover.pad(pad, pad, pad, pad, false);
    let grown = morph::dilate(&grown, &morph::cross(), MARGIN);
    let grown = cv::morph_close(&grown, ((step * 0.6) as usize | 1).max(3));
    let region = grown.crop(Window {
        y0: pad,
        y1: pad + rows,
        x0: pad,
        x1: pad + cols,
    });
    let (mut points, lines) = par::join(
        || outline(&grown, MARGIN as f64 / 2.0, step),
        || {
            let hair = detail == Detail::Hair;
            hair.then(|| lines(layer, &cv::erode(&cover, 5), step))
        },
    );
    for p in &mut points {
        *p -= pad as f64;
    }
    for mut line in lines.into_iter().flatten() {
        farther_than(&mut line, &points, step / 3.0);
        points.extend(line);
    }
    let step = (side * fill_step).max(6.0);
    let lo = dvec2(window.x0 as f64, window.y0 as f64);
    let hi = dvec2(window.x1 as f64, window.y1 as f64);
    let mut fill = staggered(lo, lo.x, hi, dvec2(step, step * 0.87));
    fill.retain(|&p| at(&cover, p));
    farther_than(&mut fill, &points, step * 0.5);
    points.extend(fill);
    for p in &mut points {
        *p = (*p + 0.5).clamp(DVec2::ZERO, size);
    }
    let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|uv| uv * size);
    points.extend(corners.into_iter().filter(|&p| at(&region, p)));
    if points.len() < 3 {
        return rectangle(layer);
    }
    let tris = delaunay(&points);
    let within = |&[a, b, c]: &Triangle| at(&region, (points[a] + points[b] + points[c]) / 3.0);
    let tris = covering(&points, tris, &cover, within);
    let verts: Vec<DVec2> = points.iter().map(|&p| layer.to_canvas(p)).collect();
    let uvs: Vec<DVec2> = points.iter().map(|&p| p / size).collect();
    PartMesh::used(&verts, &uvs, tris)
}

/// Those of `tris` that `keep` picks or that hold a texel of `cover` which these
/// leave out. `points` are in texels.
fn covering(
    points: &[DVec2],
    mut tris: Vec<Triangle>,
    cover: &Mask,
    keep: impl Fn(&Triangle) -> bool,
) -> Vec<Triangle> {
    let mut kept: Vec<bool> = tris.iter().map(keep).collect();
    let shown = tris.iter().zip(&kept).filter(|t| *t.1).map(|t| t.0);
    let missing = cover.and_not(&raster(points, shown, cover.shape()));
    let locator = Locator::new(points, &tris, FIND_SIMPLEX_TOLERANCE);
    for (y, x) in missing.points() {
        if let Some((hit, _)) = locator.find(dvec2(x as f64 + 0.5, y as f64 + 0.5)) {
            kept[hit] = true;
        }
    }
    let mut kept = kept.into_iter();
    tris.retain(|_| kept.next() == Some(true));
    tris
}

fn staggered(start: DVec2, left: f64, end: DVec2, step: DVec2) -> Vec<DVec2> {
    let mut out = Vec::new();
    for (row, y) in arange(start.y, end.y, step.y).into_iter().enumerate() {
        let shift = if row % 2 == 1 { step.x / 2.0 } else { 0.0 };
        let xs = arange(left + shift, end.x, step.x);
        out.extend(xs.into_iter().map(|x| dvec2(x, y)));
    }
    out
}

#[must_use]
pub fn mesh(layer: &Layer, detail: Detail) -> PartMesh {
    let mesh = contour_mesh(layer, detail);
    match detail.fill(&layer.tag) {
        Some(fill) if !mesh.tris.is_empty() => refill(layer, &mesh, fill),
        _ => mesh,
    }
}

/// Follow the length of an ink stroke with a row through the middle. A
/// triangle spanning the arch can be almost flat at rest and turn inside
/// out even though the surrounding deformer has a positive Jacobian.
pub(super) fn brow_mesh(layer: &Layer) -> Option<PartMesh> {
    let points = layer.solid_points(COVER);
    if points.len() < 3 {
        return None;
    }
    let bounds = Rect::of(&points);
    let texel = layer.texels_per_unit().recip();
    if bounds.w() < (1.4 * bounds.h()).max(5.0 * texel.x) {
        return None;
    }
    let cells = ((bounds.w() / (2.0 * texel.x)).round() as usize).clamp(4, 14);
    let [x, y, w, h] = layer.place;
    let xs = linspace(
        (bounds.x0 - texel.x).max(x),
        (bounds.x1 + texel.x).min(x + w),
        cells + 1,
    );
    let step = xs[1] - xs[0];
    let mut bands = vec![(f64::INFINITY, f64::NEG_INFINITY); cells];
    for p in points {
        let i = (((p.x - xs[0]) / step) as usize).min(cells - 1);
        bands[i].0 = bands[i].0.min(p.y - texel.y);
        bands[i].1 = bands[i].1.max(p.y + texel.y);
    }
    let mut top = Vec::with_capacity(xs.len());
    let mut bottom = Vec::with_capacity(xs.len());
    for i in 0..=cells {
        let a = bands[i.saturating_sub(1)];
        let b = bands[i.min(cells - 1)];
        let (lo, hi) = (a.0.min(b.0), a.1.max(b.1));
        if lo >= hi {
            return None;
        }
        top.push(lo.max(y));
        bottom.push(hi.min(y + h));
    }
    let middle = top
        .iter()
        .zip(&bottom)
        .map(|(&a, &b)| a.midpoint(b))
        .collect();
    let canvas = Roll {
        angle: 0.0,
        pivot: DVec2::ZERO,
    };
    Some(row_mesh(layer, &canvas, &xs, &[top, middle, bottom]))
}

pub(super) fn painted_grid(layer: &Layer, cells: usize) -> PartMesh {
    let [x, y, w, h] = layer.place;
    let step = w.max(h) / cells as f64;
    let count = |length: f64| (length / step).ceil().max(1.0) as usize;
    let (cols, rows) = (count(w), count(h));
    let (verts, uvs, mut tris) = lattice(&Rect::new(x, y, x + w, y + h), cols, rows, &[]);
    let spans = |texels: usize, cells: usize| {
        let edges = linspace(0.0, texels as f64, cells + 1);
        let span = |pair: &[f64]| {
            let start = (pair[0].floor() as usize).saturating_sub(1);
            start..(pair[1].ceil() as usize + 1).min(texels)
        };
        edges.windows(2).map(span).collect::<Vec<_>>()
    };
    let across = spans(layer.alpha.w(), cols);
    let mut painted = Vec::with_capacity(tris.len());
    for down in spans(layer.alpha.h(), rows) {
        for across in &across {
            let any = down
                .clone()
                .any(|y| layer.alpha.row(y)[across.clone()].iter().any(|&a| a != 0.0));
            painted.extend([any; 2]);
        }
    }
    let mut painted = painted.into_iter();
    tris.retain(|_| painted.next() == Some(true));
    if tris.is_empty() {
        return rectangle(layer);
    }
    PartMesh::used(&verts, &uvs, tris)
}

/// Cuts triangles off at the edge of a frame. Where one leaves it, the next
/// gets the same new vertex.
struct Trim {
    frame: Rect,
    verts: Vec<DVec2>,
    made: BTreeMap<(usize, usize, usize), usize>,
}

impl Trim {
    /// The corners of what lies within the frame.
    fn within(&mut self, tri: Triangle) -> Vec<usize> {
        let Rect { x0, y0, x1, y1 } = self.frame;
        let mut around = tri.to_vec();
        for (side, (axis, edge, inward)) in
            [(0, x0, 1.0), (0, x1, -1.0), (1, y0, 1.0), (1, y1, -1.0)]
                .into_iter()
                .enumerate()
        {
            let old = std::mem::take(&mut around);
            for (at, &i) in old.iter().enumerate() {
                let j = old[(at + 1) % old.len()];
                let [a, b] = [i, j].map(|i| self.verts[i]);
                let [here, there] = [a, b].map(|p| inward * (p[axis] - edge));
                if here >= 0.0 {
                    around.push(i);
                }
                if here * there < 0.0 {
                    let new = self.made.entry((i.min(j), i.max(j), side));
                    around.push(*new.or_insert_with(|| {
                        let mut p = a.lerp(b, here / (here - there));
                        p[axis] = edge;
                        self.verts.push(p);
                        self.verts.len() - 1
                    }));
                }
            }
        }
        around
    }
}

/// `layer` on a mesh that reaches past it, as far as it is painted.
pub(super) fn draped(layer: &Layer, verts: &[DVec2], tris: &[Triangle]) -> PartMesh {
    let [x, y, w, h] = layer.place;
    let mut trim = Trim {
        frame: Rect::new(x, y, x + w, y + h),
        verts: verts.to_vec(),
        made: BTreeMap::new(),
    };
    let mut held: Vec<Triangle> = Vec::new();
    for &tri in tris {
        let around = trim.within(tri);
        held.extend(around.windows(2).skip(1).map(|w| [around[0], w[0], w[1]]));
    }
    let verts = trim.verts;
    let uvs: Vec<_> = verts.iter().map(|&p| layer.uv(p)).collect();
    let painted = |t: &Triangle| {
        let [a, b, c] = t.map(|i| verts[i]);
        if (b - a).perp_dot(c - a).abs() < 1e-6 {
            return false;
        }
        let at = Rect::of(&t.map(|i| uvs[i] * layer.size()));
        let cells = |low: f64, high: f64, n: usize| {
            (low.floor() as usize).saturating_sub(1)..(high.ceil() as usize + 1).min(n)
        };
        let across = cells(at.x0, at.x1, layer.alpha.w());
        cells(at.y0, at.y1, layer.alpha.h())
            .any(|y| layer.alpha.row(y)[across.clone()].iter().any(|&a| a != 0.0))
    };
    held.retain(painted);
    if held.is_empty() {
        return rectangle(layer);
    }
    PartMesh::used(&verts, &uvs, held)
}

#[must_use]
pub fn refill(layer: &Layer, mesh: &PartMesh, fill: usize) -> PartMesh {
    let bounds = Rect::of(&mesh.verts);
    let step = bounds.w().max(bounds.h()) / fill as f64;
    let mut points = staggered(
        dvec2(bounds.x0, bounds.y0 + step / 2.0),
        bounds.x0,
        dvec2(bounds.x1, bounds.y1),
        dvec2(step, step * 0.866),
    );
    points.retain(|&p| layer.sample(p) > 0.5);
    farther_than(&mut points, &mesh.verts, 0.6 * step);
    let rim = rim_points(mesh, step);
    if !rim.is_empty() {
        farther_than(&mut points, &rim, 0.5 * step);
        points.extend(rim);
    }
    let mut verts = mesh.verts.clone();
    verts.extend(points);
    let old: Vec<[DVec2; 3]> = mesh.tris.iter().map(|t| t.map(|i| mesh.verts[i])).collect();
    let within = |[a, b, c]: &[DVec2; 3], p: DVec2| {
        let sides = [(a, b), (b, c), (c, a)].map(|(a, b)| (b - a).perp_dot(p - a));
        sides.iter().all(|&side| side >= 0.0) || sides.iter().all(|&side| side <= 0.0)
    };
    let shows = |t: &Triangle| {
        let corners = t.map(|i| verts[i]);
        let [a, b, c] = corners;
        let centre = (a + b + c) / 3.0;
        let area = 0.5 * (b - a).perp_dot(c - a).abs();
        let mut probes = corners
            .into_iter()
            .chain([centre, (a + c) / 2.0, (b + a) / 2.0, (c + b) / 2.0])
            .chain(corners.map(|corner| (2.0 * corner + centre) / 3.0));
        area > 1e-3 * step * step
            && probes.any(|p| layer.sample(p) > COVER)
            && old.iter().any(|triangle| within(triangle, centre))
    };
    let spots: Vec<DVec2> = verts.iter().map(|&p| layer.to_texel(p)).collect();
    let cover = layer.alpha.map(|&alpha| alpha > COVER as f32);
    let tris = covering(&spots, delaunay(&verts), &cover, shows);
    PartMesh {
        uvs: verts.iter().map(|&p| layer.uv(p)).collect(),
        verts,
        tris,
    }
}

fn rim_points(mesh: &PartMesh, step: f64) -> Vec<DVec2> {
    let mut edges: BTreeMap<[usize; 2], usize> = BTreeMap::new();
    for &[a, b, c] in &mesh.tris {
        for [a, b] in [[a, b], [b, c], [c, a]] {
            *edges.entry([a.min(b), a.max(b)]).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for [i, j] in edges.into_iter().filter(|edge| edge.1 == 1).map(|e| e.0) {
        let (a, b) = (mesh.verts[i], mesh.verts[j]);
        let count = (a.distance(b) / step).floor() as usize;
        out.extend((1..=count).map(|k| a + (b - a) * (k as f64 / (count + 1) as f64)));
    }
    out
}

#[must_use]
pub fn lattice(
    bounds: &Rect,
    cols: usize,
    rows: usize,
    guide_rows: &[f64],
) -> (Vec<DVec2>, Vec<DVec2>, Vec<Triangle>) {
    let guides: Vec<f64> = guide_rows
        .iter()
        .filter(|&&y| bounds.y0 < y && y < bounds.y1)
        .map(|y| (y - bounds.y0) / bounds.h())
        .collect();
    let mut down = linspace(0.0, 1.0, rows + 1);
    down.retain(|&v| {
        let clear = |guide: &f64| (v - guide).abs() > 0.08 / rows as f64;
        v == 0.0 || v == 1.0 || guides.iter().all(clear)
    });
    down.extend(guides);
    sort_distinct(&mut down);
    let across = linspace(0.0, 1.0, cols + 1);
    let uvs: Vec<DVec2> = down
        .iter()
        .flat_map(|&v| across.iter().map(move |&u| dvec2(u, v)))
        .collect();
    let corner = dvec2(bounds.x0, bounds.y0);
    let size = dvec2(bounds.w(), bounds.h());
    let verts = uvs.iter().map(|uv| corner + uv * size).collect();
    let mut tris = Vec::with_capacity(2 * cols * down.len());
    for row in 0..down.len() - 1 {
        for column in 0..cols {
            let a = row * (cols + 1) + column;
            let (b, c, d) = (a + 1, a + cols + 2, a + cols + 1);
            tris.extend([[b, c, a], [d, a, c]]);
        }
    }
    (verts, uvs, tris)
}

fn sort_distinct(values: &mut Vec<f64>) {
    values.sort_by(f64::total_cmp);
    values.dedup();
}

#[must_use]
pub fn guided_lattice(
    bounds: &Rect,
    cols: usize,
    rows: usize,
    guides: &[DVec2],
) -> (Vec<DVec2>, Vec<Triangle>) {
    let (mut verts, _, _) = lattice(bounds, cols, rows, &[]);
    let mut points: Vec<DVec2> = guides
        .iter()
        .copied()
        .filter(|p| bounds.x0 < p.x && p.x < bounds.x1 && bounds.y0 < p.y && p.y < bounds.y1)
        .collect();
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if !points.is_empty() {
        let tree = KdTree::new(&points);
        let gap = 0.08 * (bounds.w() / cols as f64).min(bounds.h() / rows as f64);
        verts.retain(|&p| {
            p.x == bounds.x0
                || p.x == bounds.x1
                || p.y == bounds.y0
                || p.y == bounds.y1
                || tree.nearest(p).0 > gap
        });
        verts.extend(points);
    }
    let tris = delaunay(&verts);
    (verts, tris)
}

#[must_use]
pub fn columns_within(bounds: &Rect, columns: &[f64]) -> Vec<f64> {
    let mut xs = vec![bounds.x0, bounds.x1];
    xs.extend(columns.iter().map(|x| x.clamp(bounds.x0, bounds.x1)));
    sort_distinct(&mut xs);
    xs
}

#[must_use]
pub fn band_mesh(
    layer: &Layer,
    roll: &Roll,
    bounds: &Rect,
    xs: &[f64],
    edges: impl Fn(f64) -> (f64, f64),
    rows: [usize; 3],
) -> PartMesh {
    let edges: Vec<(f64, f64)> = xs
        .iter()
        .map(|&x| {
            let (top, bottom) = edges(x);
            let top = top.clamp(bounds.y0, bounds.y1);
            (top, bottom.max(top).clamp(bounds.y0, bounds.y1))
        })
        .collect();
    let mut ys = vec![vec![bounds.y0; xs.len()]];
    let mut band = |count: usize, span: fn((f64, f64), &Rect) -> (f64, f64)| {
        for t in linspace(0.0, 1.0, count + 1).into_iter().skip(1) {
            let y = |&edge: &(f64, f64)| {
                let (from, to) = span(edge, bounds);
                from + (to - from) * t
            };
            ys.push(edges.iter().map(y).collect());
        }
    };
    band(rows[0], |(top, _), bounds| (bounds.y0, top));
    band(rows[1], |edge, _| edge);
    band(rows[2], |(_, bottom), bounds| (bottom, bounds.y1));
    row_mesh(layer, roll, xs, &ys)
}

#[must_use]
pub fn row_mesh(layer: &Layer, roll: &Roll, xs: &[f64], ys: &[Vec<f64>]) -> PartMesh {
    let verts: Vec<DVec2> = ys
        .iter()
        .flat_map(|row| xs.iter().zip(row))
        .map(|(&x, &y)| roll.to_canvas(dvec2(x, y)))
        .collect();
    let columns: Vec<_> = (0..xs.len()).collect();
    PartMesh::new(layer, verts, row_triangles(xs.len(), ys.len(), &columns))
}

pub(super) fn row_triangles(stride: usize, rows: usize, columns: &[usize]) -> Vec<Triangle> {
    let mut tris = Vec::with_capacity(2 * (rows - 1) * (columns.len() - 1));
    for row in 0..rows - 1 {
        for pair in columns.windows(2) {
            let (a, b) = (row * stride + pair[0], row * stride + pair[1]);
            tris.extend([[a, b, b + stride], [a, b + stride, a + stride]]);
        }
    }
    tris
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    fn disc() -> Layer {
        let image = Rgba8::from_fn(60, 80, |y, x| {
            let (u, v) = ((x as f64 - 39.5) / 36.0, (y as f64 - 29.5) / 26.0);
            [90, 80, 70, if u * u + v * v < 1.0 { 255 } else { 0 }]
        });
        Layer::new("face", [10.0, 20.0, 40.0, 30.0], image)
    }

    fn area(mesh: &PartMesh) -> f64 {
        let area = |t: &Triangle| {
            let [a, b, c] = t.map(|i| mesh.verts[i]);
            (b - a).perp_dot(c - a).abs() / 2.0
        };
        mesh.tris.iter().map(area).sum()
    }

    fn covers(layer: &Layer, mesh: &PartMesh) -> bool {
        let locator = Locator::new(&mesh.verts, &mesh.tris, 1e-9);
        layer
            .solid_points(0.5)
            .into_iter()
            .all(|p| locator.find(p).is_some())
    }

    #[test]
    fn a_mesh_covers_its_paint() {
        let disc = disc();
        for detail in [Detail::Feature, Detail::Skin, Detail::Hair, Detail::Body] {
            let mesh = mesh(&disc, detail);
            assert!(covers(&disc, &mesh), "{detail:?}");
            for (vert, uv) in mesh.verts.iter().zip(&mesh.uvs) {
                assert!((disc.uv(*vert) - *uv).length() < 1e-9);
            }
        }
        let grid = painted_grid(&disc, HAIR_FILL);
        assert!(covers(&disc, &grid));
        assert!(area(&grid) < 1100.0);
    }

    #[test]
    fn the_mesh_of_a_sleeve_reaches_into_its_tip() {
        for (lean, power) in [(-1.5, 1.5), (0.5, 2.0), (1.5, 1.5)] {
            let image = Rgba8::from_fn(600, 400, |y, x| {
                let (x, y) = (x as f64 / 2.0 + 0.25, y as f64 / 2.0 + 0.25);
                let t = (y / 10.0).min(1.0);
                let middle = 100.0 + lean * 10.0 * (1.0 - t);
                let wide = 25.0 * t.powf(power);
                [200, 80, 70, if (x - middle).abs() < wide { 255 } else { 0 }]
            });
            let mut sleeve = Layer::new("arm-r", [0.0, 0.0, 200.0, 300.0], image);
            sleeve.tag = "topwear".into();
            let mesh = mesh(&sleeve, Detail::Body);
            assert!(covers(&sleeve, &mesh), "{lean} {power}");
        }
    }

    #[test]
    fn a_dense_layer_is_meshed_from_a_smaller_copy() {
        let coarse = disc();
        let by = 3 * SHARPEST / coarse.image.h();
        let (h, w) = coarse.image.shape();
        let image = Rgba8::from_fn(h * by, w * by, |y, x| coarse.image[(y / by, x / by)]);
        let dense = Layer::new("disc", coarse.place, image);
        let mesh = contour_mesh(&dense, Detail::Hair);
        assert!(covers(&dense, &mesh));
        assert!(area(&mesh) < 1.3 * area(&contour_mesh(&coarse, Detail::Hair)));
        for (vertex, uv) in mesh.verts.iter().zip(&mesh.uvs) {
            assert!((dense.uv(*vertex) - *uv).length() < 1e-9);
        }
    }

    #[test]
    fn an_inserted_vertex_keeps_the_paint_where_it_was() {
        let disc = disc();
        let mut mesh = mesh(&disc, Detail::Body);
        let (before, at) = (area(&mesh), dvec2(31.3, 36.7));
        let new = mesh.insert(at).unwrap();
        assert_eq!((new, mesh.verts[new]), (mesh.verts.len() - 1, at));
        assert!((disc.uv(at) - mesh.uvs[new]).length() < 1e-9);
        assert!((area(&mesh) - before).abs() < 1e-9);
        assert_eq!(mesh.insert(at), Some(new));
        assert_eq!(mesh.insert(dvec2(5.0, 5.0)), None);
    }

    #[test]
    fn a_cut_stroke_samples_the_same_triangles_as_the_skin_below_it() {
        let skin = disc();
        let mut ink = skin.clone();
        for (y, x, _) in skin.alpha.cells() {
            if x > 12 || y < 17 {
                ink.alpha[(y, x)] = 0.0;
            }
        }
        let face = painted_grid(&skin, 24);
        let stroke = painted_grid(&ink, 24);
        assert!(covers(&ink, &stroke));
        assert!(stroke.verts.len() < face.verts.len());
        for triangle in &stroke.tris {
            let points = triangle.map(|i| stroke.verts[i]);
            assert!(
                face.tris
                    .iter()
                    .any(|tri| tri.map(|i| face.verts[i]) == points)
            );
        }
    }

    #[test]
    fn a_curved_brow_keeps_its_tips_and_its_stroke_through_a_bend() {
        let image = Rgba8::from_fn(18, 62, |y, x| {
            let centre = 2.0 + 0.014 * (x as f64 - 30.0).powi(2);
            [
                40,
                25,
                20,
                if (y as f64 - centre).abs() <= 2.0 {
                    255
                } else {
                    0
                },
            ]
        });
        let layer = Layer::new("eyebrow-l", [7.0, 9.0, 31.0, 9.0], image);
        let mesh = brow_mesh(&layer).unwrap();
        assert!(covers(&layer, &mesh));
        assert!(
            mesh.uvs
                .iter()
                .all(|uv| uv.min_element() >= 0.0 && uv.max_element() <= 1.0)
        );
        for tri in &mesh.tris {
            let [a, b, c] = tri.map(|i| {
                let p = mesh.verts[i];
                p + dvec2(0.0, 0.04 * (p.x - 20.0).powi(2))
            });
            assert!((b - a).perp_dot(c - a) > 0.0);
        }
    }

    #[test]
    fn a_mesh_that_reaches_past_its_layer_is_cut_off_at_the_edge() {
        let layer = Layer::new(
            "face",
            [10.0, 20.0, 40.0, 30.0],
            Rgba8::new(30, 40, [200; 4]),
        );
        // Its lines run aslant to all four edges.
        let vert = |i: usize| {
            let at = dvec2((i % 9) as f64, (i / 9) as f64);
            dvec2(-4.0, 6.0) + dvec2(7.3 * at.x + 0.9 * at.y, 7.1 * at.y - 0.8 * at.x)
        };
        let verts: Vec<_> = (0..81).map(vert).collect();
        let cells = (0..8).flat_map(|y| (0..8).map(move |x| 9 * y + x));
        let tris = cells.flat_map(|i| [[i, i + 1, i + 10], [i, i + 10, i + 9]]);
        let mesh = draped(&layer, &verts, &tris.collect::<Vec<_>>());
        assert!(covers(&layer, &mesh));
        // Nothing of it lies double.
        assert!((area(&mesh) - 1200.0).abs() < 1e-6, "{}", area(&mesh));
        for (vert, uv) in mesh.verts.iter().zip(&mesh.uvs) {
            assert!((layer.uv(*vert) - *uv).length() < 1e-9);
        }
    }

    #[test]
    fn an_unpainted_layer_gets_a_rectangle() {
        let layer = Layer::new("nose", [1.0, 2.0, 4.0, 6.0], Rgba8::new(3, 2, [0; 4]));
        let mesh = mesh(&layer, Detail::Feature);
        assert_eq!(mesh.verts[2], dvec2(5.0, 8.0));
        assert_eq!(mesh.tris.len(), 2);
    }

    #[test]
    fn splitting_at_a_row_keeps_the_area_and_shares_the_cuts() {
        let disc = disc();
        let mesh = contour_mesh(&disc, Detail::Body);
        let split = split_at_row(&mesh, 33.3);
        assert!((area(&mesh) - area(&split)).abs() < 1e-9);
        assert!(split.tris.iter().all(|t| {
            let sides = t.map(|i| split.verts[i].y - 33.3);
            sides.iter().all(|&side| side >= 0.0) || sides.iter().all(|&side| side <= 0.0)
        }));
        let (verts, uvs, tris) = lattice(&Rect::new(0.0, 0.0, 2.0, 1.0), 2, 1, &[]);
        let grid = PartMesh { verts, uvs, tris };
        let split = split_at_row(&grid, 0.5);
        assert_eq!((split.verts.len(), split.tris.len()), (11, 12));
        assert_eq!(split_at_row(&grid, 1.0), grid);
    }

    #[test]
    fn guide_rows_replace_the_rows_beside_them() {
        let bounds = Rect::new(0.0, 0.0, 1.0, 10.0);
        let rows = |guides: &[f64]| {
            let (verts, _, tris) = lattice(&bounds, 1, 4, guides);
            assert_eq!(tris.len(), verts.len() - 2);
            verts.iter().step_by(2).map(|p| p.y).collect::<Vec<_>>()
        };
        assert_eq!(rows(&[]), [0.0, 2.5, 5.0, 7.5, 10.0]);
        assert_eq!(
            rows(&[5.1, 6.0, 0.1, 12.0]),
            [0.0, 0.1, 2.5, 5.1, 6.0, 7.5, 10.0]
        );
    }

    #[test]
    fn a_guided_lattice_has_a_vertex_at_each_guide() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let guides = [dvec2(5.1, 5.0), dvec2(3.0, 3.3), dvec2(20.0, 3.0)];
        let (verts, tris) = guided_lattice(&bounds, 4, 4, &guides);
        assert_eq!(verts.len(), 26);
        assert!(!verts.contains(&dvec2(5.0, 5.0)));
        assert!(guides[..2].iter().all(|guide| verts.contains(guide)));
        assert!(!tris.is_empty());
    }

    #[test]
    fn a_band_mesh_follows_its_edges() {
        let roll = Roll {
            angle: 0.0,
            pivot: DVec2::ZERO,
        };
        let bounds = Rect::new(10.0, 20.0, 50.0, 50.0);
        let xs = columns_within(&bounds, &[5.0, 30.0, 30.0]);
        assert_eq!(xs, [10.0, 30.0, 50.0]);
        let mesh = band_mesh(&disc(), &roll, &bounds, &xs, |x| (x, x + 4.0), [1, 2, 1]);
        let ys: Vec<f64> = mesh.verts.iter().skip(1).step_by(3).map(|p| p.y).collect();
        assert_eq!(ys, [20.0, 30.0, 32.0, 34.0, 50.0]);
        assert_eq!(mesh.tris.len(), 16);
        assert_eq!(mesh.uvs[0], DVec2::ZERO);
        let seam = band_mesh(&disc(), &roll, &bounds, &xs, |x| (x, x), [1, 0, 1]);
        assert_eq!(seam.verts.len(), 9);
    }
}
