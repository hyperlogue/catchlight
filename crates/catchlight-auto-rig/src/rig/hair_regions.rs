use catchlight_core::ParamId;
use glam::{DVec2, dvec2};

use super::layers::Rect;
use super::strand::link_count;
use crate::grid::{Grid, Mask};
use crate::ops::cv;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::runs;
use crate::ops::math::{argmax, argmin, interp, linspace, lstsq, median, quantile, smoothstep};
use crate::ops::mesh::Triangle;

#[must_use]
pub fn raster(
    alpha: &Grid<u8>,
    uvs: &[DVec2],
    points: &[DVec2],
    triangles: &[Triangle],
    (h, w): (usize, usize),
) -> Grid<u8> {
    let scale = dvec2(alpha.w() as f64 - 1.0, alpha.h() as f64 - 1.0);
    let texels: Vec<DVec2> = uvs.iter().map(|&uv| uv * scale).collect();
    let basis: Vec<[f64; 3]> = texels.iter().map(|p| [p.x, p.y, 1.0]).collect();
    let wanted: Vec<[f64; 2]> = points.iter().map(DVec2::to_array).collect();
    let [x, y, shift] = lstsq(&basis, &wanted).map(DVec2::from);
    let close = |(from, to): (&DVec2, &DVec2)| {
        let gap = from.x * x + from.y * y + shift - to;
        gap.abs().max_element() < 0.25
    };
    if texels.iter().zip(points).all(close) {
        let affine = [[x.x, y.x, shift.x], [x.y, y.y, shift.y]];
        return cv::warp_affine_u8(alpha, &affine, (h, w));
    }
    let mut out = Grid::new(h, w, 0);
    for triangle in triangles {
        let target = triangle.map(|i| points[i].as_vec2().as_dvec2());
        let (left, top, tile_w, tile_h) = cv::bounding_rect(&target);
        let inside = |start: i32, size: i32, limit: usize| {
            start >= 0 && size >= 1 && i64::from(start) + i64::from(size) <= limit as i64
        };
        if !inside(left, tile_w, w) || !inside(top, tile_h, h) {
            continue;
        }
        let local = target.map(|p| p - dvec2(f64::from(left), f64::from(top)));
        let affine = cv::affine_from_triangles(&triangle.map(|i| texels[i]), &local);
        let size = (tile_h as usize, tile_w as usize);
        let tile = cv::warp_affine_u8(alpha, &affine, size);
        let mut mask = Grid::new(size.0, size.1, false);
        let corners = local.map(|p| {
            let p = p.map(f64::round_ties_even);
            (p.x as i32, p.y as i32)
        });
        cv::fill_convex_poly(&mut mask, &corners, true, 0);
        for (y, x, &value) in tile.cells() {
            if mask[(y, x)] {
                let out = &mut out[(top as usize + y, left as usize + x)];
                *out = value.max(*out);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Guide {
    pub path: Vec<DVec2>,
    pub length: f64,
    pub width: f64,
    pub links: usize,
    pub period: f64,
    pub damping: f64,
}

impl Guide {
    #[must_use]
    pub fn top(&self) -> DVec2 {
        self.path[0]
    }

    #[must_use]
    pub fn tip(&self) -> DVec2 {
        self.path[self.path.len() - 1]
    }

    /// Swing over `length`: the links, period and damping of a lock that
    /// long and as wide as this one.
    pub fn swing_over(&mut self, length: f64, face_width: f64, front: bool) {
        let width = self.width;
        self.length = length;
        self.links = link_count(length, face_width, front);
        self.period = (0.36 * (length / face_width).sqrt()).clamp(0.30, 0.95);
        self.damping = interp(length / face_width, &[0.6, 2.0], &[0.42, 0.30])
            * (1.0 + 0.25 * width / (width + 0.33 * face_width));
    }

    #[must_use]
    pub fn x_at(&self, y: f64) -> f64 {
        let rising = || self.path.iter().rev();
        let ys: Vec<f64> = rising().map(|p| p.y).collect();
        let xs: Vec<f64> = rising().map(|p| p.x).collect();
        interp(y, &ys, &xs)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub guides: Vec<Guide>,
    pub centre: f64,
    pub height: Vec<f64>,
    pub left: Vec<f64>,
    pub right: Vec<f64>,
    pub centres: Vec<f64>,
    pub top: f64,
    pub bottom: f64,
    /// The guide each painted cell of the mask belongs to.
    pub columns: Grid<Option<usize>>,
}

impl Layer {
    /// The period and damping every lock of this piece swings with: the
    /// upper medians of its guides'. Neighbouring locks out of phase fold
    /// the sheet they are painted on.
    #[must_use]
    pub fn timing(&self) -> (f64, f64) {
        self.timing_without(&[])
    }

    /// [`Self::timing`] over the guides not `held`, or over every guide
    /// when all are held.
    #[must_use]
    pub fn timing_without(&self, held: &[bool]) -> (f64, f64) {
        let swinging = |i: &usize| !held.get(*i).copied().unwrap_or(false);
        let mut kept: Vec<&Guide> = (0..self.guides.len())
            .filter(swinging)
            .map(|i| &self.guides[i])
            .collect();
        if kept.is_empty() {
            kept = self.guides.iter().collect();
        }
        let upper = |value: fn(&Guide) -> f64| {
            let mut values: Vec<f64> = kept.iter().map(|guide| value(guide)).collect();
            values.sort_by(f64::total_cmp);
            values[values.len() / 2]
        };
        (upper(|guide| guide.period), upper(|guide| guide.damping))
    }

    #[must_use]
    pub fn coordinate(&self, p: DVec2) -> f64 {
        let dx = p.x - self.centre;
        let side = if dx < 0.0 { &self.left } else { &self.right };
        dx / interp(p.y, &self.height, side)
    }

    #[must_use]
    pub fn shares(&self, points: &[DVec2]) -> Grid<f64> {
        let count = self.centres.len();
        if count == 1 {
            return Grid::new(points.len(), 1, 1.0);
        }
        let mut shares = Grid::new(points.len(), count, 0.0);
        for (row, &p) in points.iter().enumerate() {
            let u = self.coordinate(p);
            let at = self.centres.partition_point(|&centre| centre < u);
            let at = at.saturating_sub(1).min(count - 2);
            let (a, b) = (self.centres[at], self.centres[at + 1]);
            let t = ((u - a) / (b - a)).clamp(0.0, 1.0);
            shares[(row, at)] = 1.0 - t;
            shares[(row, at + 1)] = t;
        }
        shares
    }
}

fn guide(matte: &Mask, origin: DVec2, step: f64, face_width: f64, front: bool) -> Option<Guide> {
    let found = cv::components_with_stats(matte);
    let areas: Vec<usize> = found.stats.iter().skip(1).map(|part| part.area).collect();
    if areas.is_empty() {
        return None;
    }
    let largest = 1 + argmax(&areas);
    let part = found.stats[largest];
    if part.area < 3 || part.bounds.h() < 3 {
        return None;
    }
    let part = found.labels.map(|&label| label as usize == largest);
    let rows: Vec<f64> = part.points().iter().map(|&(y, _)| y as f64).collect();
    let [first, last] = [0.002, 0.998].map(|q| quantile(&rows, q).round_ties_even() as usize);
    if last <= first {
        return None;
    }
    let (mut mids, mut widths, mut limits) = (Vec::new(), Vec::new(), Vec::new());
    let mut target: Option<f64> = None;
    for y in first..=last {
        let bands = runs(part.row(y));
        let ends = |i: usize| (bands[i].start as f64, bands[i].end as f64 - 1.0);
        let longest = |i: usize| -(bands[i].len() as f64);
        let scores: Vec<(f64, f64)> = (0..bands.len())
            .map(|i| {
                let (low, high) = ends(i);
                let away = target.map_or(0.0, |x| (low - x).max(x - high).max(0.0));
                (away, longest(i))
            })
            .collect();
        let chosen = argmin(&scores);
        let (low, high) = ends(chosen);
        let middle = f64::midpoint(low, high);
        target = Some(middle);
        mids.push(middle);
        widths.push(bands[chosen].len() as f64 * step);
        limits.push((low, high));
    }
    let mut samples: Vec<usize> = linspace(0.0, (last - first) as f64, 19)
        .into_iter()
        .map(|at| at.round_ties_even() as usize)
        .collect();
    samples.dedup();
    let middle = gaussian_1d(&mids, (0.045 * face_width / step).max(1.0), Edge::Nearest);
    let point = |&row: &usize| {
        let (low, high) = limits[row];
        let x = middle[row].round_ties_even().clamp(low, high);
        origin + step * dvec2(x, (first + row) as f64)
    };
    let path: Vec<DVec2> = samples.iter().rev().map(point).collect();
    let length: f64 = path.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
    let count = widths.len();
    let width = median(&widths[count / 6..(count * 5 / 6).max(1)]);
    let mut guide = Guide {
        path,
        length: 0.0,
        width,
        links: 0,
        period: 0.0,
        damping: 0.0,
    };
    guide.swing_over(length, face_width, front);
    Some(guide)
}

#[must_use]
pub fn layout(
    mask: &Grid<u8>,
    origin: DVec2,
    step: f64,
    face_centre: f64,
    face_width: f64,
    front: bool,
) -> Option<Layer> {
    let solid = mask.map(|&value| value >= 128);
    let cells = solid.points();
    if cells.len() < 3 {
        return None;
    }
    let count = if front { 5 } else { 3 };
    let place = |&(y, x): &(usize, usize)| dvec2(x as f64, y as f64) * step + origin;
    let points: Vec<DVec2> = cells.iter().map(place).collect();
    let (bottom, top) = (points[0].y, points[points.len() - 1].y);
    if top - bottom <= step {
        return None;
    }
    let (mut height, mut left, mut right) = (Vec::new(), Vec::new(), Vec::new());
    for row in cells.chunk_by(|a, b| a.0 == b.0) {
        let (y, first) = row[0];
        let last = row[row.len() - 1].1;
        height.push(origin.y + y as f64 * step);
        let reach = |distance: f64| distance.max(0.46 * face_width);
        left.push(reach(face_centre - origin.x - step * first as f64));
        right.push(reach(origin.x + step * last as f64 - face_centre));
    }
    let blur = (0.20 * face_width / step).max(1.0);
    let mut layer = Layer {
        guides: Vec::new(),
        centre: face_centre,
        height,
        left: gaussian_1d(&left, blur, Edge::Reflect),
        right: gaussian_1d(&right, blur, Edge::Reflect),
        centres: Vec::new(),
        top,
        bottom,
        columns: Grid::new(mask.h(), mask.w(), None),
    };
    let across: Vec<f64> = points.iter().map(|&p| layer.coordinate(p)).collect();
    let crown = top - (1.05 * face_width).min(0.80 * (top - bottom));
    let upper: Vec<f64> = points
        .iter()
        .zip(&across)
        .filter_map(|(p, &u)| (p.y >= crown).then_some(u))
        .collect();
    let mut centres: Vec<f64> = (0..count)
        .map(|i| quantile(&upper, (f64::from(i) + 0.5) / f64::from(count)))
        .collect();
    centres.dedup();
    let edges: Vec<f64> = centres
        .windows(2)
        .map(|pair| f64::midpoint(pair[0], pair[1]))
        .collect();
    let mut mattes = vec![Mask::new(mask.h(), mask.w(), false); centres.len()];
    let column = |u: f64| edges.partition_point(|&edge| edge <= u);
    for (&cell, &u) in cells.iter().zip(&across) {
        mattes[column(u)][cell] = true;
    }
    let mut guides = Vec::with_capacity(centres.len());
    for (centre, matte) in centres.into_iter().zip(&mattes) {
        let found = guide(matte, origin, step, face_width, front);
        guides.push(found.map(|guide| {
            layer.guides.push(guide);
            layer.centres.push(centre);
            layer.guides.len() - 1
        }));
    }
    for (&cell, &u) in cells.iter().zip(&across) {
        layer.columns[cell] = guides[column(u)];
    }
    (!layer.guides.is_empty()).then_some(layer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Fringe,
    Back,
    Side,
}

impl Section {
    #[must_use]
    pub const fn scales(self) -> [f64; 3] {
        match self {
            Self::Fringe => [0.80, 1.0, 1.10],
            Self::Back => [0.90, 0.9025, 1.0],
            Self::Side => [1.0; 3],
        }
    }

    #[must_use]
    pub fn of(guide: &Guide, face: &[DVec2], front: bool) -> Self {
        if !front {
            return Self::Back;
        }
        let face = Rect::of(face);
        let (top, tip) = (guide.top(), guide.tip());
        let lower: Vec<f64> = guide
            .path
            .iter()
            .filter(|p| p.y <= tip.y + (top.y - tip.y) / 3.0)
            .map(|p| (p.x - face.cx()).abs())
            .collect();
        let over_face = median(&lower) <= 0.45 * face.w();
        let above_cheek = tip.y >= face.y1 - 0.70 * face.h();
        if over_face && above_cheek {
            Self::Fringe
        } else {
            Self::Side
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub xy: ParamId,
    pub z: ParamId,
    pub hinge: DVec2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    pub column: usize,
    pub guide: Guide,
    pub section: Section,
    pub links: Vec<Link>,
}

#[must_use]
pub fn section_weights(
    chains: &[Chain],
    points: &[DVec2],
    shares: &Grid<f64>,
    face_width: f64,
) -> Vec<f64> {
    let weight = |(row, p): (usize, &DVec2)| {
        let mix: Vec<f64> = shares.row(row).iter().map(|share| share.powi(4)).collect();
        let total = mix.iter().sum::<f64>().max(1e-12);
        let mut weight = 1.0;
        for chain in chains {
            let (start, end) = (chain.guide.top().y, chain.guide.tip().y);
            let [top, middle, tip] = chain.section.scales();
            let along = (start - p.y) / (start - end).max(1.0);
            let factor = top
                + (middle - top) * smoothstep((along - 0.38) / 0.14)
                + (tip - middle) * smoothstep((along - 0.62) / 0.16);
            let mut delta = factor - 1.0;
            if chain.section == Section::Fringe {
                delta *= 1.0 - smoothstep((end - p.y) / (0.16 * face_width));
            }
            weight += mix[chain.column] / total * delta;
        }
        weight
    };
    points.iter().enumerate().map(weight).collect()
}

#[must_use]
pub fn coarse_fringe(triangles: &[Triangle], points: &[DVec2], chains: &[Chain]) -> bool {
    let shortest = chains
        .iter()
        .filter(|chain| chain.section == Section::Fringe)
        .map(|chain| chain.guide.top().y - chain.guide.tip().y)
        .reduce(f64::min);
    let height = |triangle: &Triangle| Rect::of(&triangle.map(|i| points[i])).h();
    let heights: Vec<f64> = triangles.iter().map(height).collect();
    shortest.is_some_and(|drop| median(&heights) > 0.07 * drop)
}

#[must_use]
pub fn fringe_hinge_positions(guide: &Guide, hinges: &[DVec2]) -> Vec<DVec2> {
    let mut arc = vec![0.0];
    for pair in guide.path.windows(2) {
        arc.push(arc[arc.len() - 1] + pair[0].distance(pair[1]));
    }
    let end = arc[arc.len() - 1];
    let xs: Vec<f64> = guide.path.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = guide.path.iter().map(|p| p.y).collect();
    let rising: Vec<f64> = ys.iter().rev().copied().collect();
    let distance: Vec<f64> = arc.iter().rev().copied().collect();
    let positions: Vec<f64> = hinges
        .iter()
        .map(|hinge| interp(hinge.y, &rising, &distance))
        .collect();
    let first = positions[1];
    let second = f64::midpoint(first, end);
    let stop = (2..positions.len())
        .find(|&i| positions[i] > second)
        .unwrap_or(positions.len());
    let boundary = positions.get(stop).copied().unwrap_or(end);
    let moved = |&at: &f64| {
        let at = interp(at, &[first, boundary], &[second, boundary]);
        dvec2(interp(at, &arc, &xs), interp(at, &arc, &ys))
    };
    positions[1..stop].iter().map(moved).collect()
}

#[must_use]
pub fn shifted_hinge_weight(y: f64, old: f64, new: f64, tip: f64) -> f64 {
    let reach = |hinge: f64| smoothstep((hinge - y) / (hinge - tip).max(1e-6));
    let before = reach(old);
    if before > 0.0 {
        reach(new) / before
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strand(top: DVec2, tip: DVec2) -> Guide {
        Guide {
            path: vec![top, top.midpoint(tip), tip],
            length: top.distance(tip),
            width: 10.0,
            links: 3,
            period: 0.4,
            damping: 0.6,
        }
    }

    #[test]
    fn a_piece_times_its_locks_together() {
        let piece = |timings: &[(f64, f64)]| {
            let guides = timings.iter().map(|&(period, damping)| Guide {
                period,
                damping,
                ..strand(DVec2::ZERO, dvec2(0.0, -100.0))
            });
            Layer {
                guides: guides.collect(),
                centre: 0.0,
                height: vec![0.0],
                left: vec![1.0],
                right: vec![1.0],
                centres: vec![0.0],
                top: 0.0,
                bottom: -100.0,
                columns: Grid::new(1, 1, None),
            }
        };
        let back = piece(&[(0.9, 0.30), (0.5, 0.40), (0.7, 0.35)]);
        assert_eq!(back.timing(), (0.7, 0.35));
        let front = piece(&[(0.4, 0.42), (0.3, 0.38)]);
        assert_eq!(front.timing(), (0.4, 0.42));
    }

    #[test]
    fn paint_follows_a_straight_or_bent_mesh() {
        let alpha = Grid::new(9, 9, 200_u8);
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let uvs = corners.map(|(x, y)| dvec2(x, y));
        let triangles = [[0, 1, 2], [0, 2, 3]];
        let mut points = uvs.map(|uv| 8.0 * uv + 2.0);
        let count = |out: Grid<u8>| out.map(|&v| v == 200).points().len();
        let straight = raster(&alpha, &uvs, &points, &triangles, (14, 14));
        assert_eq!((straight[(6, 6)], straight[(1, 6)]), (200, 0));
        points[2] = dvec2(7.0, 7.0);
        let bent = raster(&alpha, &uvs, &points, &triangles, (14, 14));
        assert_eq!((bent[(4, 4)], bent[(9, 9)]), (200, 0));
        assert!(count(bent) < count(straight));
        points[2] = dvec2(40.0, 40.0);
        let outside = raster(&alpha, &uvs, &points, &triangles, (14, 14));
        assert_eq!(count(outside), 0);
    }

    #[test]
    fn hair_is_divided_into_strands() {
        let mut mask = Grid::new(80, 60, 0_u8);
        for y in 5..75 {
            for x in 5..55 {
                mask[(y, x)] = 255;
            }
        }
        let build = |front| layout(&mask, DVec2::ZERO, 1.0, 30.0, 40.0, front).unwrap();
        for (front, count) in [(true, 5), (false, 3)] {
            let layer = build(front);
            assert_eq!((layer.guides.len(), layer.centres.len()), (count, count));
            assert_eq!((layer.top, layer.bottom), (74.0, 5.0));
            let shares = layer.shares(&[dvec2(-90.0, 40.0), dvec2(33.0, 40.0)]);
            assert_eq!(shares[(0, 0)], 1.0);
            assert!((shares.row(1).iter().sum::<f64>() - 1.0).abs() < 1e-12);
            let guide = &layer.guides[0];
            assert!(guide.top().y > guide.tip().y);
            assert_eq!(guide.x_at(900.0), guide.top().x);
        }
        let blank = Grid::new(80, 60, 0_u8);
        assert!(layout(&blank, DVec2::ZERO, 1.0, 30.0, 40.0, true).is_none());

        let mut column = Grid::new(80, 60, 0_u8);
        for y in 5..75 {
            column[(y, 30)] = 255;
        }
        let single = layout(&column, DVec2::ZERO, 1.0, 30.0, 40.0, true).unwrap();
        assert_eq!(single.guides.len(), 1);
        assert_eq!(single.shares(&[dvec2(90.0, 0.0)]).row(0), [1.0]);
    }

    #[test]
    fn a_section_depends_on_where_its_strand_ends() {
        let face = [dvec2(-50.0, 0.0), dvec2(50.0, 100.0)];
        let fringe = strand(dvec2(0.0, 120.0), dvec2(0.0, 60.0));
        let long = strand(dvec2(0.0, 120.0), dvec2(0.0, 10.0));
        let outer = strand(dvec2(60.0, 120.0), dvec2(60.0, 60.0));
        let of = |guide: &Guide, front| Section::of(guide, &face, front);
        assert_eq!(of(&fringe, true), Section::Fringe);
        assert_eq!([of(&long, true), of(&outer, true)], [Section::Side; 2]);
        assert_eq!(of(&fringe, false), Section::Back);

        let chain = Chain {
            column: 0,
            guide: fringe,
            section: Section::Fringe,
            links: Vec::new(),
        };
        let points = [120.0, 90.0, 60.0, 40.0].map(|y| dvec2(0.0, y));
        let shares = Grid::new(4, 1, 1.0);
        let weights = section_weights(std::slice::from_ref(&chain), &points, &shares, 100.0);
        for (weight, expected) in weights.iter().zip([0.80, 1.0, 1.10, 1.0]) {
            assert!((weight - expected).abs() < 0.03, "{weight} {expected}");
        }

        let triangle = |height| [DVec2::ZERO, dvec2(1.0, 0.0), dvec2(0.0, height)];
        let coarse =
            |height, chains: &[Chain]| coarse_fringe(&[[0, 1, 2]], &triangle(height), chains);
        let chains = [chain];
        assert_eq!([coarse(4.1, &chains), coarse(4.3, &chains)], [false, true]);
        assert!(!coarse(4.3, &[]));
    }

    #[test]
    fn fringe_hinges_move_halfway_to_the_tip() {
        let guide = strand(dvec2(0.0, 100.0), dvec2(0.0, 0.0));
        let hinges = [100.0, 80.0, 50.0, 20.0].map(|y| dvec2(0.0, y));
        let moved = fringe_hinge_positions(&guide, &hinges);
        assert_eq!(moved.len(), 2);
        assert!((moved[0].y - 40.0).abs() < 1e-9);
        assert!(moved[1].y < moved[0].y && moved[1].y > 20.0);

        assert_eq!(shifted_hinge_weight(90.0, 80.0, 40.0, 0.0), 0.0);
        assert_eq!(shifted_hinge_weight(60.0, 80.0, 40.0, 0.0), 0.0);
        assert_eq!(shifted_hinge_weight(0.0, 80.0, 40.0, 0.0), 1.0);
    }
}
