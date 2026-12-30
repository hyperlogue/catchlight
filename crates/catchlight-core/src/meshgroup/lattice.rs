//! A mesh group's mesh at rest: which triangle a point is in, and how near
//! to each of its corners.

use glam::{BVec4A, Mat4, Vec2, Vec4};

use crate::components::Mesh;
use crate::points::{LANES, Points};

/// How far outside the mesh still counts as inside, as a share of a triangle's
/// height. It is far above the `f32` error of a weight, so that a vertex on the
/// rim of a mesh group is not left behind.
const RIM: f32 = 1e-4;

/// How far a point may go past a side before it is in the next triangle. The
/// two agree on the side itself, so this is only there to keep a point that is
/// on it from being looked up again and again.
const SLACK: f32 = 1e-5;

/// Each corner's weight at four points, in the order of the corners.
pub type Weights = [Vec4; 3];

#[derive(Debug, Clone, Copy)]
struct Triangle {
    /// The first corner, and how the weight of the second grows away from it.
    /// Not a number for a triangle without an area, which so holds nothing.
    first_two: [Vec2; 2],
    /// How the weight of the third corner grows away from the first.
    third: Vec2,
    corners: [u32; 3],
    /// The triangle across the side that faces each corner, or [`NONE`].
    beyond: [u32; 3],
}

const NONE: u32 = u32::MAX;

impl Triangle {
    /// As a share of the longer of two sides.
    const LEAST_HEIGHT: f32 = 1e-6;

    fn new(vertices: &[Vec2], corners: [u32; 3]) -> Self {
        let corner = |k: usize| vertices.get(corners[k] as usize).copied();
        let none = Self {
            first_two: [Vec2::ZERO, Vec2::NAN],
            third: Vec2::NAN,
            corners: [0; 3],
            beyond: [NONE; 3],
        };
        let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) else {
            return none;
        };
        let (ab, ac) = (b.as_dvec2() - a.as_dvec2(), c.as_dvec2() - a.as_dvec2());
        let area = ab.perp_dot(ac);
        let reach = ab.length_squared().max(ac.length_squared());
        // A needle's weights would be mostly rounding. What little is in it is
        // on the rim of its neighbours too.
        if !area.is_finite() || area.abs() <= reach * f64::from(Self::LEAST_HEIGHT) {
            return none;
        }
        Self {
            first_two: [a, (-ac.perp() / area).as_vec2()],
            third: (ab.perp() / area).as_vec2(),
            corners,
            beyond: [NONE; 3],
        }
    }

    /// The box of everything the triangle holds, rounding included.
    fn bounds(&self, vertices: &[Vec2]) -> (Vec2, Vec2) {
        let [a, b, c] = self.corners.map(|i| vertices[i as usize]);
        let (lower, upper) = (a.min(b).min(c), a.max(b).max(c));
        let size = upper - lower;
        let [_, second] = self.first_two;
        let steepest = second.length().max(self.third.length()) * size.length();
        let share = 2.0 * RIM + 8.0 * f32::EPSILON * steepest;
        let padding = size * share + lower.abs().max(upper.abs()) * (4.0 * f32::EPSILON);
        (lower - padding, upper + padding)
    }

    fn weights(&self, p: Vec2) -> [f32; 3] {
        let [first, second] = self.first_two;
        let from = p - first;
        let (second, third) = (from.dot(second), from.dot(self.third));
        [1.0 - second - third, second, third]
    }
}

#[derive(Debug, Default)]
pub struct Lattice {
    triangles: Vec<Triangle>,
    bins: Bins,
    overlaps: bool,
}

impl Lattice {
    pub fn new(mesh: &Mesh) -> Self {
        if mesh.vertices.is_empty() {
            return Self::default();
        }
        let vertices: Vec<_> = mesh.vertices.iter().map(|v| *v - mesh.origin).collect();
        let mut indices = mesh.indices.iter_u32();
        let mut triangles: Vec<_> = std::iter::from_fn(|| {
            let corners = [indices.next()?, indices.next()?, indices.next()?];
            Some(Triangle::new(&vertices, corners))
        })
        .collect();
        link(&mut triangles, vertices.len());
        let mut lattice = Self {
            bins: Bins::new(&vertices, &triangles),
            triangles,
            overlaps: false,
        };
        lattice.overlaps = lattice.triangles.iter().any(|triangle| {
            let middle = triangle.corners.map(|i| vertices[i as usize]);
            let middle = (middle[0] + middle[1] + middle[2]) / 3.0;
            let least = || {
                lattice
                    .near(middle)
                    .flat_map(|(ids, l)| l.into_iter().take(ids.len()))
            };
            lattice.bins.reach(middle) && least().filter(|l| *l > RIM).count() > 1
        });
        lattice
    }

    pub const fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Whether some triangle's middle is in another one too.
    pub const fn overlaps(&self) -> bool {
        self.overlaps
    }

    /// The triangles near `p`, up to four at a time, with the least of its
    /// three weights in each. `p` is within reach of the bins.
    fn near(&self, p: Vec2) -> impl Iterator<Item = (&[u32], [f32; LANES])> {
        let listed = self.bins.near(p).chunks(LANES);
        listed
            .chain(self.bins.spanning.chunks(LANES))
            .map(move |ids| {
                let four = std::array::from_fn(|k| ids[k.min(ids.len() - 1)]);
                let [a, b, c] = self.weights(&four, Points::new(p, p, p, p));
                (ids, a.min(b).min(c).to_array())
            })
    }

    /// The triangle that `p` is deepest in.
    fn find(&self, p: Vec2) -> Option<u32> {
        if !self.bins.reach(p) {
            return None;
        }
        let (mut deepest, mut found) = (-RIM, None);
        for (ids, least) in self.near(p) {
            for (id, least) in ids.iter().zip(least) {
                if least > deepest {
                    (deepest, found) = (least, Some(*id));
                }
            }
        }
        found
    }

    /// The triangle that `p` is in, looked for in those around `from`.
    fn find_near(&self, from: u32, p: Vec2) -> Option<u32> {
        // A frame moves a point past a triangle or two. Further away, or once
        // the walk has come to the edge, the bins are faster.
        const MOST_STEPS: usize = 6;
        let mut id = from;
        for _ in 0..MOST_STEPS {
            let triangle = &self.triangles[id as usize];
            let [a, b, c] = triangle.weights(p);
            let (least, side) = if a < b { (a, 0) } else { (b, 1) };
            let (least, side) = if c < least { (c, 2) } else { (least, side) };
            let next = triangle.beyond[side];
            if least >= -SLACK || (next == NONE && least >= -RIM) {
                return Some(id);
            }
            if next == NONE {
                break;
            }
            id = next;
        }
        self.find(p)
    }

    /// Where a point goes when the corners go by `offsets`; `None` outside
    /// every triangle.
    pub fn offset_at(&self, offsets: &[Vec2], p: Vec2) -> Option<Vec2> {
        let triangle = &self.triangles[self.find(p)? as usize];
        let [a, b, c] = triangle.corners.map(|i| offsets[i as usize]);
        let [u, v, w] = triangle.weights(p);
        Some(a * u + b * v + c * w)
    }

    /// The weights of four points in a triangle each.
    #[inline(always)]
    pub fn weights(&self, ids: &[u32; LANES], at: Points) -> Weights {
        // Whole rows are read and then turned: gathering each number by itself
        // takes twice as long.
        let [a, b, c, d] = *ids;
        let (a, b, c, d) = (
            &self.triangles[a as usize],
            &self.triangles[b as usize],
            &self.triangles[c as usize],
            &self.triangles[d as usize],
        );
        let row = |t: &Triangle| bytemuck::cast::<_, Vec4>(t.first_two);
        let columns = Mat4::from_cols(row(a), row(b), row(c), row(d)).transpose();
        let third = Points::new(a.third, b.third, c.third, d.third);
        let (x, y) = (at.x - columns.x_axis, at.y - columns.y_axis);
        let second = x * columns.z_axis + y * columns.w_axis;
        let third = x * third.x + y * third.y;
        [Vec4::ONE - second - third, second, third]
    }

    /// Which of four points are in the triangle their weights are of, as bits.
    #[inline(always)]
    pub fn held([a, b, c]: Weights) -> u32 {
        a.min(b).min(c).cmpge(Vec4::splat(-SLACK)).bitmask()
    }

    /// Finds the triangles of the points that `held` says are not in the ones
    /// in `ids`, and all four points' weights: none for a point outside every
    /// triangle.
    #[inline(never)]
    pub fn search(&self, ids: &mut [u32; LANES], at: Points, held: u32) -> Weights {
        let mut inside = [true; LANES];
        for (lane, p) in at.store().into_iter().enumerate() {
            if held >> lane & 1 == 0 {
                match self.find_near(ids[lane], p) {
                    Some(id) => ids[lane] = id,
                    None => inside[lane] = false,
                }
            }
        }
        let inside = BVec4A::from_array(inside);
        self.weights(ids, at)
            .map(|w| Vec4::select(inside, w, Vec4::ZERO))
    }

    /// Where four points go when the corners go by `offsets`.
    #[inline(always)]
    pub fn offsets(&self, offsets: &[Vec2], ids: &[u32; LANES], [u, v, w]: Weights) -> Points {
        let [a, b, c, d] = *ids;
        let (a, b, c, d) = (
            &self.triangles[a as usize].corners,
            &self.triangles[b as usize].corners,
            &self.triangles[c as usize].corners,
            &self.triangles[d as usize].corners,
        );
        Points::pick(offsets, a[0], b[0], c[0], d[0]) * u
            + Points::pick(offsets, a[1], b[1], c[1], d[1]) * v
            + Points::pick(offsets, a[2], b[2], c[2], d[2]) * w
    }
}

/// Tells the triangles on both sides of each side about each other.
fn link(triangles: &mut [Triangle], vertices: usize) {
    // Of each corner, the last side listed there; of each side, the one before.
    // A side is listed at the lower of its corners.
    let mut last = vec![NONE; vertices];
    let mut before = vec![NONE; triangles.len() * 3];
    let ends = |triangles: &[Triangle], side: u32| {
        let corners = triangles[side as usize / 3].corners;
        let (a, b) = match side % 3 {
            0 => (corners[1], corners[2]),
            1 => (corners[2], corners[0]),
            _ => (corners[0], corners[1]),
        };
        (a.min(b), a.max(b))
    };
    for side in 0..before.len() as u32 {
        let (low, high) = ends(triangles, side);
        let mut other = last[low as usize];
        while other != NONE && ends(triangles, other).1 != high {
            other = before[other as usize];
        }
        if other == NONE {
            before[side as usize] = std::mem::replace(&mut last[low as usize], side);
        } else {
            let (one, other) = ((side / 3, side % 3), (other / 3, other % 3));
            triangles[one.0 as usize].beyond[one.1 as usize] = other.0;
            triangles[other.0 as usize].beyond[other.1 as usize] = one.0;
        }
    }
}

/// A grid of square bins over a lattice, each listing the triangles near it.
#[derive(Debug, Default)]
struct Bins {
    min: Vec2,
    max: Vec2,
    per_unit: Vec2,
    /// Bins along each axis.
    side: u32,
    /// Where each bin's run of `listed` starts, then where the last one ends.
    starts: Vec<u32>,
    /// Triangles in every bin their padded bounds touch, in the mesh's order.
    listed: Vec<u32>,
    /// A triangle that would fill many bins is kept here once instead.
    spanning: Vec<u32>,
}

impl Bins {
    fn new(vertices: &[Vec2], triangles: &[Triangle]) -> Self {
        let holding: Vec<_> = (0..)
            .zip(triangles)
            .filter(|(_, triangle)| triangle.first_two[1].is_finite())
            .map(|(id, triangle)| (id, triangle.bounds(vertices)))
            .collect();
        if holding.is_empty() {
            return Self::default();
        }
        let start = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        let (min, max) = holding.iter().fold(start, |(min, max), (_, bounds)| {
            (min.min(bounds.0), max.max(bounds.1))
        });
        let side = ((triangles.len() as f32).sqrt()).clamp(1.0, 128.0) as u32;
        let mut bins = Self {
            min,
            max,
            per_unit: side as f32 / (max - min).max(Vec2::splat(f32::MIN_POSITIVE)),
            side,
            starts: vec![0; (side * side) as usize + 1],
            listed: Vec::new(),
            spanning: Vec::new(),
        };
        let mut touching = Vec::with_capacity(holding.len());
        for (id, (lower, upper)) in holding {
            let (lo, hi) = (bins.bin(lower), bins.bin(upper));
            if (hi.0 - lo.0 + 1) * (hi.1 - lo.1 + 1) > 2 * side {
                bins.spanning.push(id);
            } else {
                touching.push((id, lo, hi));
            }
        }
        let touched = |&(_, lo, hi): &(u32, (u32, u32), (u32, u32))| {
            (lo.1..=hi.1).flat_map(move |y| (lo.0..=hi.0).map(move |x| (y * side + x) as usize))
        };
        for bin in touching.iter().flat_map(touched) {
            bins.starts[bin] += 1;
        }
        let mut end = 0;
        for start in &mut bins.starts {
            end += *start;
            *start = end;
        }
        // Filled from the back, each run's end moves down to its start.
        bins.listed = vec![0; end as usize];
        for triangle in touching.iter().rev() {
            for bin in touched(triangle) {
                bins.starts[bin] -= 1;
                bins.listed[bins.starts[bin] as usize] = triangle.0;
            }
        }
        bins
    }

    /// The bin `p` is in, or the nearest one.
    fn bin(&self, p: Vec2) -> (u32, u32) {
        let scaled = (p - self.min) * self.per_unit;
        (
            (scaled.x as u32).min(self.side - 1),
            (scaled.y as u32).min(self.side - 1),
        )
    }

    /// Whether `p` is anywhere near a triangle.
    fn reach(&self, p: Vec2) -> bool {
        self.side > 0 && p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    fn near(&self, p: Vec2) -> &[u32] {
        let (x, y) = self.bin(p);
        let bin = (y * self.side + x) as usize;
        &self.listed[self.starts[bin] as usize..self.starts[bin + 1] as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::MeshIndices;

    fn lattice(vertices: Vec<Vec2>, indices: Vec<u16>) -> Lattice {
        let indices = MeshIndices::U16(indices);
        Lattice::new(&Mesh::new(vertices, vec![], indices, Vec2::ZERO))
    }

    fn square(side: f32) -> Lattice {
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        lattice(corners.map(|c| c * side).to_vec(), vec![0, 1, 2, 0, 2, 3])
    }

    /// Numbers in `0.0..1.0`, the same ones every run.
    fn random(mut seed: u32) -> impl FnMut() -> f32 {
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        }
    }

    /// The lookup by definition: the deepest of every triangle.
    fn scan(lattice: &Lattice, p: Vec2) -> Option<u32> {
        let least = |t: &Triangle| t.weights(p).into_iter().fold(f32::INFINITY, f32::min);
        let triangles = (0..).zip(&lattice.triangles);
        let sound = triangles.filter(|(_, t)| t.first_two[1].is_finite());
        let within = sound
            .map(|(id, t)| (id, least(t)))
            .filter(|(_, l)| *l > -RIM);
        let deepest = within.reduce(|best, next| if next.1 > best.1 { next } else { best });
        Some(deepest?.0)
    }

    #[test]
    fn a_square_of_any_size_finds_what_is_in_it() {
        for side in [1e-4, 1.0, 2e6] {
            let square = square(side);
            for (at, expected) in [
                (Vec2::new(0.8, 0.1), Some(0)),
                (Vec2::new(0.1, 0.8), Some(1)),
                (Vec2::splat(0.5), Some(0)),
                (Vec2::splat(1.0 + RIM / 2.0), Some(0)),
                (Vec2::splat(-0.5), None),
                (Vec2::splat(10.0), None),
            ] {
                assert_eq!(square.find(at * side), expected, "{at} of {side}");
            }
        }
    }

    #[test]
    fn the_bins_leave_out_no_triangle() {
        let mut random = random(0x31579);
        for scale in [0.001, 1.0, 64.0] {
            let mut vertices = Vec::new();
            for i in 0..128 {
                let mut point = |size: f32| Vec2::new(random() - 0.5, random() - 0.5) * size;
                let (a, edge, other) = (point(16.0), point(8.0), point(8.0));
                // Every other one is thin, some as thin as a needle.
                let thin = edge * random() + edge.perp() * 10f32.powf(-6.0 * random());
                let c = if i % 2 == 0 { thin } else { other };
                vertices.extend([a, a + edge, a + c].map(|v| v * scale));
            }
            let lattice = lattice(vertices.clone(), (0..384).collect());
            for [a, b, c] in vertices.as_chunks::<3>().0 {
                for _ in 0..24 {
                    let (s, t) = (random() * 3.0 - 1.0, random() * 3.0 - 1.0);
                    let p = *a + (*b - *a) * s + (*c - *a) * t;
                    assert_eq!(lattice.find(p), scan(&lattice, p), "{p} at scale {scale}");
                }
            }
        }
    }

    #[test]
    fn long_diagonals_do_not_fill_the_bins() {
        let vertices = (0..2000).flat_map(|i| {
            let o = i as f32 * 0.001;
            [
                Vec2::new(0.0, o),
                Vec2::new(4000.0, 4000.0 - o),
                Vec2::new(4000.0, 3990.0 - o),
            ]
        });
        let lattice = lattice(vertices.collect(), (0..6000).collect());
        let entries = lattice.bins.listed.len() + lattice.bins.spanning.len();
        assert!(
            entries <= 2000 * 2 * lattice.bins.side as usize,
            "{entries}"
        );
        let p = Vec2::new(2000.0, 1996.0);
        assert!(lattice.find(p).is_some());
        assert_eq!(lattice.find(p), scan(&lattice, p));
    }

    #[test]
    fn a_distant_thin_triangle_does_not_claim_a_point() {
        let vertices = vec![
            Vec2::new(6.1465526, 3.4940288),
            Vec2::new(25.191957, 15.446337),
            Vec2::new(21.09729, 12.879735),
            Vec2::new(37.3, 23.04),
            Vec2::new(37.4, 23.04),
            Vec2::new(37.3, 23.14),
        ];
        let lattice = lattice(vertices, (0..6).collect());
        assert_eq!(lattice.find(Vec2::new(37.332767, 23.065533)), Some(1));
    }

    #[test]
    fn a_mesh_without_a_sound_triangle_holds_nothing() {
        assert!(lattice(vec![], vec![0, 1, 2]).is_empty());
        for vertices in [
            vec![Vec2::ZERO; 3],
            vec![Vec2::ZERO, Vec2::X, Vec2::X * 2.0],
            vec![Vec2::ZERO, Vec2::X, Vec2::NAN],
        ] {
            let lattice = lattice(vertices, vec![0, 1, 2, 0, 1, 9]);
            assert_eq!(lattice.find(Vec2::ZERO), None);
            let at = Points::load(&[Vec2::ZERO; LANES]);
            assert_eq!(Lattice::held(lattice.weights(&[0, 1, 0, 1], at)), 0);
        }
    }

    #[test]
    fn only_triangles_that_share_more_than_an_edge_overlap() {
        assert!(!square(10.0).overlaps());
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::new(0.9, 0.0)];
        assert!(lattice(corners.to_vec(), vec![0, 1, 2, 0, 2, 3]).overlaps());
    }

    #[test]
    fn four_points_go_where_each_would_by_itself() {
        let square = square(10.0);
        let offsets = [
            Vec2::ZERO,
            Vec2::new(3.0, 1.0),
            Vec2::new(-2.0, 5.0),
            Vec2::Y,
        ];
        let at = [
            Vec2::new(7.0, 2.0),
            Vec2::new(1.0, 9.0),
            Vec2::new(-4.0, 3.0),
            Vec2::splat(5.0),
        ];
        let points = Points::load(&at);
        let mut ids = [0; LANES];
        let held = Lattice::held(square.weights(&ids, points));
        assert_eq!(held, 0b1001, "the first triangle holds two of them");
        let weights = square.search(&mut ids, points, held);
        let moved = square.offsets(&offsets, &ids, weights).store();
        for (at, moved) in at.iter().zip(moved) {
            let alone = square.offset_at(&offsets, *at).unwrap_or_default();
            assert!((moved - alone).length() < 1e-5, "{at} goes {moved}");
        }
        assert_eq!(moved[2], Vec2::ZERO, "nothing moves what is outside");
    }
}
