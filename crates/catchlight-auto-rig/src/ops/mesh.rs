use glam::{DVec2, Vec2Swizzles};
use spade::{DelaunayTriangulation, HasPosition, Point2, Triangulation, mitigate_underflow};

use super::math::range;
use crate::grid::Mask;

pub type Triangle = [usize; 3];

pub const FIND_SIMPLEX_TOLERANCE: f64 = 100.0 * f64::EPSILON;

fn span(points: &[DVec2]) -> f64 {
    points
        .iter()
        .filter(|p| p.is_finite())
        .fold(0.0, |most, p| most.max(p.abs().max_element()))
}

fn flatness(points: &[DVec2]) -> f64 {
    8.0 * f64::EPSILON * span(points)
}

fn order(points: &[DVec2]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..points.len())
        .filter(|&i| points[i].is_finite())
        .collect();
    order.sort_unstable_by(|&i, &j| {
        let (a, b) = (points[i], points[j]);
        a.x.total_cmp(&b.x)
            .then(a.y.total_cmp(&b.y))
            .then(i.cmp(&j))
    });
    order
}

struct Site {
    at: Point2<f64>,
    index: usize,
}

impl HasPosition for Site {
    type Scalar = f64;

    fn position(&self) -> Point2<f64> {
        self.at
    }
}

fn distinct(points: &[DVec2]) -> Vec<usize> {
    let apart = 1e-13 * span(points);
    let order = order(points);
    let mut merged = vec![false; points.len()];
    for (k, &i) in order.iter().enumerate() {
        for &j in &order[k + 1..] {
            if points[j].x - points[i].x > apart {
                break;
            }
            if !merged[i] && !merged[j] && points[i].distance(points[j]) <= apart {
                merged[i.max(j)] = true;
            }
        }
    }
    (0..points.len())
        .filter(|&i| points[i].is_finite() && !merged[i])
        .collect()
}

#[must_use]
pub fn delaunay(points: &[DVec2]) -> Vec<Triangle> {
    let sites = distinct(points)
        .into_iter()
        .map(|index| Site {
            at: mitigate_underflow(Point2::new(points[index].x, points[index].y)),
            index,
        })
        .collect();
    let Ok(mesh) = DelaunayTriangulation::<Site>::bulk_load(sites) else {
        return Vec::new();
    };
    let slack = flatness(points);
    mesh.inner_faces()
        .map(|face| face.vertices().map(|vertex| vertex.data().index))
        .filter(|t| {
            let [a, b, c] = t.map(|i| points[i]);
            let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
            (b - a).perp_dot(c - a) > slack * longest
        })
        .collect()
}

/// Sets the cells of `mask` in a convex shape, and those that it comes up to
/// half a cell from along their row or column. The middle of a cell has whole
/// coordinates.
pub fn fill_convex(mask: &mut Mask, corners: &[DVec2]) {
    let (h, w) = mask.shape();
    for (turned, lines, cells) in [(false, h, w), (true, w, h)] {
        let turn = |p: &DVec2| if turned { p.yx() } else { *p };
        let corners: Vec<DVec2> = corners.iter().map(turn).collect();
        let within = |(low, high): (f64, f64), count: usize| {
            low.ceil().max(0.0) as usize..(high.floor() + 1.0).clamp(0.0, count as f64) as usize
        };
        for line in within(range(corners.iter().map(|p| p.y)), lines) {
            let y = line as f64;
            let next = corners.iter().cycle().skip(1);
            let edges = corners.iter().zip(next);
            let edges = edges.filter(|(a, b)| a.y.min(b.y) <= y && y <= a.y.max(b.y));
            let (low, high) = range(edges.map(|(a, b)| {
                let along = if a.y == b.y {
                    0.0
                } else {
                    (y - a.y) / (b.y - a.y)
                };
                a.x + (b.x - a.x) * along
            }));
            for cell in within((low - 0.5, high + 0.5), cells) {
                mask[if turned { (cell, line) } else { (line, cell) }] = true;
            }
        }
    }
}

#[must_use]
pub fn convex_hull(points: &[DVec2]) -> Vec<usize> {
    let slack = flatness(points);
    let mut order = order(points);
    order.dedup_by_key(|i| (points[*i].x.to_bits(), points[*i].y.to_bits()));
    if order.len() < 3 {
        return order;
    }
    let chain = |order: &mut dyn Iterator<Item = usize>| {
        let mut chain: Vec<usize> = Vec::new();
        for i in order {
            while let [.., a, b] = chain[..] {
                let side = points[i] - points[a];
                let bulge = (points[b] - points[a]).perp_dot(side);
                if bulge > slack * side.length() {
                    break;
                }
                chain.pop();
            }
            chain.push(i);
        }
        chain.pop();
        chain
    };
    let mut hull = chain(&mut order.iter().copied());
    hull.extend(chain(&mut order.iter().rev().copied()));
    hull
}

const LEAF: usize = 8;

#[derive(Debug, Clone)]
struct Node {
    lo: DVec2,
    hi: DVec2,
    start: usize,
    end: usize,
    right: Option<usize>,
}

impl Node {
    fn gap(&self, p: DVec2) -> f64 {
        p.distance_squared(p.clamp(self.lo, self.hi))
    }
}

#[derive(Debug, Clone)]
pub struct KdTree {
    points: Vec<(DVec2, usize)>,
    nodes: Vec<Node>,
}

impl KdTree {
    #[must_use]
    pub fn new(points: &[DVec2]) -> Self {
        let mut tree = Self {
            points: points.iter().copied().zip(0..).collect(),
            nodes: Vec::new(),
        };
        if !points.is_empty() {
            tree.build(0, points.len());
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize) {
        let here = &mut self.points[start..end];
        let (lo, hi) = here.iter().fold(
            (DVec2::INFINITY, DVec2::NEG_INFINITY),
            |(lo, hi), (p, _)| (lo.min(*p), hi.max(*p)),
        );
        let node = self.nodes.len();
        self.nodes.push(Node {
            lo,
            hi,
            start,
            end,
            right: None,
        });
        let size = hi - lo;
        if here.len() <= LEAF {
            return;
        }
        let axis = usize::from(size.y > size.x);
        let middle = here.len() / 2;
        here.select_nth_unstable_by(middle, |a, b| a.0[axis].total_cmp(&b.0[axis]));
        self.build(start, start + middle);
        self.nodes[node].right = Some(self.nodes.len());
        self.build(start + middle, end);
    }

    fn search(&self, index: usize, p: DVec2, best: &mut (f64, usize)) {
        let node = &self.nodes[index];
        if let Some(right) = node.right {
            let mut children = [index + 1, right].map(|child| (self.nodes[child].gap(p), child));
            if children[1].0 < children[0].0 {
                children.swap(0, 1);
            }
            for (gap, child) in children {
                if gap <= best.0 {
                    self.search(child, p, best);
                }
            }
        } else {
            for &(q, at) in &self.points[node.start..node.end] {
                let gap = p.distance_squared(q);
                if gap < best.0 || (gap == best.0 && at < best.1) {
                    *best = (gap, at);
                }
            }
        }
    }

    #[must_use]
    pub fn nearest(&self, p: DVec2) -> (f64, usize) {
        self.nearer(p, f64::INFINITY)
    }

    /// How far the nearest point is, or `most` if none is as near.
    #[must_use]
    pub fn distance(&self, p: DVec2, most: f64) -> f64 {
        self.nearer(p, most).0
    }

    fn nearer(&self, p: DVec2, most: f64) -> (f64, usize) {
        let mut best = (most * most, self.points.len());
        if !self.nodes.is_empty() && p.is_finite() {
            self.search(0, p, &mut best);
        }
        (best.0.sqrt(), best.1)
    }
}

#[derive(Debug, Clone)]
pub struct Locator {
    corners: Vec<[DVec2; 3]>,
    tolerance: f64,
    lo: DVec2,
    hi: DVec2,
    cols: usize,
    rows: usize,
    starts: Vec<usize>,
    items: Vec<usize>,
}

impl Locator {
    #[must_use]
    pub fn new(points: &[DVec2], triangles: &[Triangle], tolerance: f64) -> Self {
        let corners: Vec<[DVec2; 3]> = triangles.iter().map(|t| t.map(|i| points[i])).collect();
        let rounding = 1e-9 * (1.0 + span(points));
        let bounds: Vec<(DVec2, DVec2)> = corners
            .iter()
            .map(|[a, b, c]| {
                let (lo, hi) = (a.min(*b).min(*c), a.max(*b).max(*c));
                let room = 3.0 * tolerance * (hi - lo) + rounding;
                (lo - room, hi + room)
            })
            .collect();
        let (lo, hi) = bounds
            .iter()
            .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), b| {
                (lo.min(b.0), hi.max(b.1))
            });
        let size = hi - lo;
        let across = (corners.len() as f64 * size.x / size.y).sqrt();
        let cols = (across.ceil() as usize).clamp(1, 1024);
        let rows = corners.len().div_ceil(cols).clamp(1, 1024);
        let mut locator = Self {
            corners,
            tolerance,
            lo,
            hi,
            cols,
            rows,
            starts: vec![0; cols * rows + 1],
            items: Vec::new(),
        };
        let cells: Vec<Vec<usize>> = bounds
            .iter()
            .map(|&(lo, hi)| {
                let ((x0, y0), (x1, y1)) = (locator.cell(lo), locator.cell(hi));
                (y0..=y1)
                    .flat_map(|y| (x0..=x1).map(move |x| y * cols + x))
                    .collect()
            })
            .collect();
        for &cell in cells.iter().flatten() {
            locator.starts[cell + 1] += 1;
        }
        for i in 1..locator.starts.len() {
            locator.starts[i] += locator.starts[i - 1];
        }
        let mut next = locator.starts.clone();
        locator.items = vec![0; locator.starts[cols * rows]];
        for (triangle, cells) in cells.iter().enumerate() {
            for &cell in cells {
                locator.items[next[cell]] = triangle;
                next[cell] += 1;
            }
        }
        locator
    }

    fn cell(&self, p: DVec2) -> (usize, usize) {
        let at = (p - self.lo) / (self.hi - self.lo);
        (
            ((at.x * self.cols as f64) as usize).min(self.cols - 1),
            ((at.y * self.rows as f64) as usize).min(self.rows - 1),
        )
    }

    #[must_use]
    pub fn find(&self, p: DVec2) -> Option<(usize, [f64; 3])> {
        if !(p.cmpge(self.lo).all() && p.cmple(self.hi).all()) {
            return None;
        }
        let (x, y) = self.cell(p);
        let cell = y * self.cols + x;
        self.items[self.starts[cell]..self.starts[cell + 1]]
            .iter()
            .find_map(|&triangle| {
                let [a, b, c] = self.corners[triangle];
                let (ab, ac, ap) = (b - a, c - a, p - a);
                let det = ab.perp_dot(ac);
                let (u, v) = (ap.perp_dot(ac) / det, ab.perp_dot(ap) / det);
                let inside = det.abs() > 1e-12
                    && u >= -self.tolerance
                    && v >= -self.tolerance
                    && u + v <= 1.0 + self.tolerance;
                inside.then_some((triangle, [1.0 - u - v, u, v]))
            })
    }
}

#[must_use]
pub fn barycentric(
    points: &[DVec2],
    verts: &[DVec2],
    tris: &[Triangle],
) -> Vec<Option<(usize, [f64; 3])>> {
    let locator = Locator::new(verts, tris, 1e-6);
    points.iter().map(|&p| locator.find(p)).collect()
}

#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;

    const KITE: [(f64, f64); 5] = [(0.0, 0.0), (4.0, 0.0), (5.0, 3.0), (1.0, 4.0), (2.0, 1.5)];

    fn sorted(mut triangles: Vec<Triangle>) -> Vec<Triangle> {
        for triangle in &mut triangles {
            triangle.sort_unstable();
        }
        triangles.sort_unstable();
        triangles
    }

    #[test]
    fn a_convex_shape_fills_its_cells_and_those_right_beside_it() {
        let filled = |corners: &[DVec2]| {
            let mut mask = Mask::new(4, 6, false);
            fill_convex(&mut mask, corners);
            let row = |y: usize| mask.row(y).iter().map(|&on| if on { '#' } else { '.' });
            (0..4).map(|y| row(y).collect()).collect::<Vec<String>>()
        };
        let slanted = [dvec2(1.0, 0.0), dvec2(4.0, 1.0), dvec2(3.0, 3.0)];
        assert_eq!(filled(&slanted), [".##...", "..###.", "..###.", "...#.."]);
        let past = [
            dvec2(-3.0, 1.0),
            dvec2(9.0, 1.0),
            dvec2(9.0, 9.0),
            dvec2(-3.0, 9.0),
        ];
        assert_eq!(filled(&past), ["......", "######", "######", "######"]);
        let outside = [dvec2(2.0, -8.0), dvec2(4.0, -2.0), dvec2(1.0, -3.0)];
        assert_eq!(filled(&outside), ["......"; 4]);
        assert_eq!(filled(&[]), ["......"; 4]);
    }

    #[test]
    fn delaunay_keeps_indices_and_skips_duplicates() {
        let mut points = KITE.map(DVec2::from).to_vec();
        let wanted = [[0, 1, 4], [0, 3, 4], [1, 2, 4], [2, 3, 4]];
        assert_eq!(sorted(delaunay(&points)), wanted);
        points.extend([points[1], points[4] + 1e-14]);
        let found = delaunay(&points);
        for [a, b, c] in found.iter().map(|t| t.map(|i| points[i])) {
            assert!((b - a).perp_dot(c - a) > 0.0);
        }
        assert_eq!(sorted(found), wanted);
    }

    #[test]
    fn delaunay_of_a_turned_lattice_has_no_slivers() {
        let turn = DVec2::from_angle(0.3);
        let points: Vec<DVec2> = (0..391)
            .map(|i| {
                let at = DVec2::new(f64::from(i % 23) * 14.4, f64::from(i / 23) * 13.2);
                turn.rotate(at + 100.0)
            })
            .collect();
        let found = delaunay(&points);
        assert_eq!(found.len(), 2 * 22 * 16);
        let mut used: Vec<usize> = found.into_iter().flatten().collect();
        used.sort_unstable();
        used.dedup();
        assert_eq!(used.len(), points.len());
    }

    #[test]
    fn degenerate_points_give_no_triangles() {
        assert!(delaunay(&[]).is_empty());
        let line = [0.0, 1.0, 2.0].map(DVec2::splat);
        assert!(delaunay(&line).is_empty());
    }

    #[test]
    fn convex_hull_is_counterclockwise_without_collinear_points() {
        let points = [
            (0.0, 0.0),
            (1.0, 0.0),
            (2.0, 0.0),
            (2.0, 2.0),
            (1.0, 1.0),
            (0.0, 2.0),
            (0.0, 1.0),
        ]
        .map(DVec2::from);
        assert_eq!(convex_hull(&points), [0, 2, 3, 5]);
    }

    #[test]
    fn kd_tree_agrees_with_a_full_search() {
        let points: Vec<DVec2> = (0..500)
            .map(|i| DVec2::new(f64::from(i * 37 % 101), f64::from(i * 53 % 89)))
            .collect();
        let tree = KdTree::new(&points);
        for i in 0..200 {
            let p = DVec2::new(f64::from(i) * 0.75 - 20.0, f64::from(i * 7 % 120));
            let mut best = (f64::INFINITY, points.len());
            for (index, q) in points.iter().enumerate() {
                if p.distance(*q) < best.0 {
                    best = (p.distance(*q), index);
                }
            }
            assert_eq!(tree.nearest(p), best);
        }
        let empty = KdTree::new(&[]);
        assert_eq!(empty.nearest(DVec2::ZERO), (f64::INFINITY, 0));
    }

    #[test]
    fn barycentric_takes_the_first_triangle() {
        let verts = KITE.map(DVec2::from);
        let tris = [[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let points = [(2.0, 0.75), (2.0, 1.5), (9.0, 9.0), (2.0, -1e-7)].map(DVec2::from);
        let found = barycentric(&points, &verts, &tris);
        assert_eq!(found[0], Some((0, [0.25, 0.25, 0.5])));
        assert_eq!(found[1], Some((0, [0.0, 0.0, 1.0])));
        assert_eq!(found[2], None);
        assert_eq!(found[3].map(|(triangle, _)| triangle), Some(0));
        let exact = Locator::new(&verts, &tris, FIND_SIMPLEX_TOLERANCE);
        assert_eq!(exact.find(points[3]), None);
        let empty = Locator::new(&verts, &[], FIND_SIMPLEX_TOLERANCE);
        assert_eq!(empty.find(points[0]), None);
    }
}
