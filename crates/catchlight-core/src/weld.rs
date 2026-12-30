//! Vertex welding: paired vertices of two Parts are pulled to a weighted
//! meeting point so a seam stays closed under deforms.

use glam::{Affine2, Mat2, Vec2};

use crate::components::{Node, NodeIdx, NodeKind, PartData};
use crate::meshgroup::affine2_from_mat4;
use crate::puppet::Place;
use crate::rank::sort_by_rank;

/// Each unordered `{a, b}` pair appears in at most one record.
#[derive(Debug, Clone)]
pub struct Weld {
    pub a: NodeIdx,
    pub b: NodeIdx,
    pub pairs: Vec<WeldPair>,
}

#[derive(Debug, Clone, Copy)]
pub struct WeldPair {
    pub a_vert: u32,
    pub b_vert: u32,
    /// A's share of the meeting point: 1.0 pins A, 0.0 pins B.
    pub weight: f32,
}

/// The welded vertices of one part, with the offsets they have before a weld
/// pulls on them: a part that is not evaluated again starts from there.
#[derive(Debug, Clone)]
pub struct Seam {
    part: NodeIdx,
    vertices: Vec<u32>,
    unwelded: Vec<Vec2>,
}

pub fn seams_of(welds: &[Weld]) -> Vec<Seam> {
    let mut welded: Vec<_> = welds
        .iter()
        .flat_map(|weld| {
            let pairs = weld.pairs.iter();
            pairs.flat_map(|pair| [(weld.a.0, pair.a_vert), (weld.b.0, pair.b_vert)])
        })
        .collect();
    sort_by_rank(&mut welded, |(part, vertex)| {
        u64::from(*part) << 32 | u64::from(*vertex)
    });
    welded.dedup();
    welded
        .chunk_by(|a, b| a.0 == b.0)
        .map(|part| Seam {
            part: NodeIdx(part[0].0),
            vertices: part.iter().map(|(_, vertex)| *vertex).collect(),
            unwelded: vec![Vec2::ZERO; part.len()],
        })
        .collect()
}

/// Runs once every offset but the welds' own is in place. Records solve
/// sequentially, each seeing earlier records' pulls.
pub fn close_seams(welds: &[Weld], seams: &mut [Seam], nodes: &mut [Node], places: &mut [Place]) {
    let stirred = |seam: &Seam| {
        let changed = places[seam.part.0 as usize].changed;
        changed.model || changed.deform
    };
    if !seams.iter().any(stirred) {
        return;
    }
    let _span = tracing::trace_span!("close_seams").entered();
    for seam in seams {
        let part = seam.part.0 as usize;
        let NodeKind::Part(data) = &mut nodes[part].kind else {
            continue;
        };
        data.deform.unweld();
        let evaluated = std::mem::replace(&mut places[part].changed.deform, true);
        for (vertex, unwelded) in seam.vertices.iter().zip(&mut seam.unwelded) {
            if let Some(offset) = data.deform.offset_mut(*vertex) {
                if evaluated {
                    *unwelded = *offset;
                } else {
                    *offset = *unwelded;
                }
            }
        }
    }
    let mut pulls = Vec::new();
    for weld in welds {
        let side = |id| Side::new(nodes, places, id);
        let (Some(a), Some(b)) = (side(weld.a), side(weld.b)) else {
            continue;
        };
        // Every pair of a record reads the seam as the record found it.
        pulls.clear();
        pulls.extend(weld.pairs.iter().map(|pair| {
            let gap = b.position(pair.b_vert)? - a.position(pair.a_vert)?;
            let weight = pair.weight.clamp(0.0, 1.0);
            Some((a.back * gap * (1.0 - weight), b.back * -gap * weight))
        }));
        for (pair, pull) in weld.pairs.iter().zip(&pulls) {
            if let Some((a, b)) = pull {
                pull_vertex(nodes, weld.a, pair.a_vert, *a);
                pull_vertex(nodes, weld.b, pair.b_vert, *b);
            }
        }
    }
}

/// One of the two parts a weld joins.
struct Side<'a> {
    part: &'a PartData,
    to_model: Affine2,
    /// Takes a pull back to the part's space. Pulls are direction vectors, so
    /// only the linear part applies.
    back: Mat2,
}

impl<'a> Side<'a> {
    /// A disabled part takes no part in its welds.
    fn new(nodes: &'a [Node], places: &[Place], id: NodeIdx) -> Option<Self> {
        let node = nodes.get(id.0 as usize)?;
        let NodeKind::Part(part) = &node.kind else {
            return None;
        };
        let to_model = affine2_from_mat4(places[id.0 as usize].model);
        let determinant = to_model.matrix2.determinant();
        let sound = determinant.is_finite() && determinant.abs() >= 1e-12;
        (node.enabled && sound).then(|| Self {
            part,
            to_model,
            back: to_model.matrix2.inverse(),
        })
    }

    fn position(&self, vertex: u32) -> Option<Vec2> {
        let mesh = &self.part.mesh;
        let rest = *mesh.vertices.get(vertex as usize)? - mesh.origin;
        let offset = self.part.deform.offsets().get(vertex as usize)?;
        Some(self.to_model.transform_point2(rest + *offset))
    }
}

fn pull_vertex(nodes: &mut [Node], id: NodeIdx, vertex: u32, by: Vec2) {
    if let NodeKind::Part(part) = &mut nodes[id.0 as usize].kind {
        part.deform.pull(vertex, by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{NodeKind, Transform};
    use crate::puppet::Frame;
    use crate::puppet::testing::{at, part, placed};
    use glam::Vec3;

    const ROOT: NodeIdx = NodeIdx(0);
    const PUSH: [Vec2; 3] = [Vec2::new(8.0, 0.0); 3];

    /// Two parts that share the edge from (0, 0) to (10, 0), with the second
    /// one's node at `second`.
    fn two_parts(second: Vec2) -> (Frame, NodeIdx, NodeIdx) {
        let mut frame = Frame::new();
        let (left, right) = (Vec2::ZERO, Vec2::new(10.0, 0.0));
        let a = part(&[left, right, Vec2::new(5.0, 10.0)]);
        let a = frame.add(ROOT, placed(a, Transform::default()));
        let b = part(&[left, right, Vec2::new(5.0, -10.0)].map(|v| v - second));
        let b = frame.add(ROOT, placed(b, at(second.x, second.y)));
        (frame, a, b)
    }

    /// Joins the first two vertices of each.
    fn seam(a: NodeIdx, b: NodeIdx, weight: f32) -> Weld {
        let pair = |vertex| WeldPair {
            a_vert: vertex,
            b_vert: vertex,
            weight,
        };
        Weld {
            a,
            b,
            pairs: vec![pair(0), pair(1)],
        }
    }

    #[track_caller]
    fn assert_near(a: &[Vec2], b: &[Vec2]) {
        for (x, y) in a.iter().zip(b) {
            assert!((*x - *y).length() < 1e-4, "{a:?} is not {b:?}");
        }
    }

    #[test]
    fn a_seam_that_is_closed_in_the_world_is_left_alone() {
        let (mut frame, a, b) = two_parts(Vec2::new(4.0, 2.0));
        // Vertices are drawn relative to the mesh's origin.
        let NodeKind::Part(second) = &mut frame.node_mut(b).kind else {
            unreachable!("a part")
        };
        let mesh = std::sync::Arc::make_mut(&mut second.mesh);
        mesh.origin = Vec2::new(3.0, 0.0);
        for vertex in &mut mesh.vertices {
            *vertex += Vec2::new(3.0, 0.0);
        }
        frame.weld(vec![seam(a, b, 0.5)]);
        frame.settle();
        frame.run();
        assert_near(frame.offsets(a), &[Vec2::ZERO; 3]);
        assert_near(frame.offsets(b), &[Vec2::ZERO; 3]);
    }

    #[test]
    fn the_weight_says_where_two_vertices_meet() {
        for (weight, meeting) in [(1.0, 8.0), (0.5, 4.0), (0.25, 2.0), (0.0, 0.0)] {
            let (mut frame, a, b) = two_parts(Vec2::ZERO);
            frame.weld(vec![seam(a, b, weight)]);
            frame.settle();
            frame.push(a, &PUSH);
            frame.run();
            let meeting = Vec2::new(meeting, 0.0);
            assert_near(frame.offsets(a), &[meeting, meeting, PUSH[2]]);
            assert_near(frame.offsets(b), &[meeting, meeting, Vec2::ZERO]);
        }
    }

    #[test]
    fn a_pull_goes_through_the_inverse_of_the_node() {
        let mut frame = Frame::new();
        let a = placed(part(&[Vec2::ZERO; 3]), Transform::default());
        let a = frame.add(ROOT, a);
        // Local (x, y) lands at (-y, x) in the world.
        let turned = Transform {
            rotation: Vec3::Z * std::f32::consts::FRAC_PI_2,
            ..Transform::default()
        };
        let b = frame.add(ROOT, placed(part(&[Vec2::ZERO; 3]), turned));
        frame.weld(vec![seam(a, b, 1.0)]);
        frame.settle();
        frame.push(a, &PUSH);
        frame.run();
        assert_near(&frame.offsets(b)[..1], &[Vec2::new(0.0, -8.0)]);
    }

    #[test]
    fn a_disabled_part_takes_no_part_in_its_welds() {
        let (mut frame, a, b) = two_parts(Vec2::ZERO);
        frame.weld(vec![seam(a, b, 0.5)]);
        frame.settle();
        frame.node_mut(a).enabled = false;
        frame.push(a, &PUSH);
        frame.run();
        assert_eq!(frame.offsets(a), PUSH);
        assert_eq!(frame.offsets(b), [Vec2::ZERO; 3]);
    }

    #[test]
    fn a_record_starts_from_what_the_ones_before_it_did() {
        let (mut frame, a, b) = two_parts(Vec2::ZERO);
        let c = placed(part(&[Vec2::ZERO, Vec2::X * 10.0]), Transform::default());
        let c = frame.add(ROOT, c);
        frame.weld(vec![seam(a, b, 1.0), seam(b, c, 1.0)]);
        frame.settle();
        frame.push(a, &PUSH);
        frame.run();
        assert_near(frame.offsets(c), &PUSH[..2]);
    }

    #[test]
    fn a_pull_does_not_add_up_over_frames() {
        let (mut frame, a, b) = two_parts(Vec2::ZERO);
        frame.weld(vec![seam(a, b, 0.5)]);
        frame.settle();
        frame.push(a, &PUSH);
        frame.run();
        let first = (frame.offsets(a).to_vec(), frame.offsets(b).to_vec());
        for shift in [6.0, 8.0] {
            frame.push(a, &[Vec2::new(shift, 0.0); 3]);
            frame.run();
        }
        assert_eq!((frame.offsets(a), frame.offsets(b)), (&*first.0, &*first.1));
        assert!(frame.deform(b).moves());
        frame.push(a, &[Vec2::ZERO; 3]);
        frame.run();
        assert_eq!(frame.offsets(b), [Vec2::ZERO; 3]);
        assert!(!frame.deform(b).moves());
    }
}
