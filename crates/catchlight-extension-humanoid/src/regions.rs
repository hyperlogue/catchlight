use catchlight_core::geometry::{Bounds2, EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, ModelNodeKind, Puppet, Vec2};

use crate::{ControlValues, Humanoid};

/// A part of the body a camera can frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyRegion {
    Head,
    UpperBody,
    FullBody,
}

impl BodyRegion {
    pub const ALL: [Self; 3] = [Self::Head, Self::UpperBody, Self::FullBody];
}

/// Where a model's body lies at rest, in world units, Y up. A region is
/// `None` when the model gives no way to find it: the head and upper body
/// need a humanoid head yaw or pitch mapping that moves the art, and the
/// full body needs a part with triangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyRegions {
    pub head: Option<Bounds2>,
    pub upper_body: Option<Bounds2>,
    pub full_body: Option<Bounds2>,
}

/// Roll is left out: it turns the head about the neck, so even the face
/// moves unevenly under it.
const HEAD_CONTROLS: [&str; 2] = ["head_yaw", "head_pitch"];

/// How far a part must move, as a share of how far the head controls
/// typically move a part, to belong to the head. Ears and the back of the
/// head move less than the face in a rig that turns by parallax.
const HEAD_MOVE_SHARE: f32 = 0.25;

/// How evenly a part must move to belong to the head: its least moved
/// vertices (the 10th percentile) against its most (the 90th). Hair that
/// hangs from the head follows it near the roots and barely at the tips.
const HEAD_RIGIDITY: f32 = 0.5;

/// How far below the chin the upper body reaches, in head heights: to
/// about the waist.
const UPPER_BODY_HEADS: f32 = 1.0;

impl BodyRegions {
    /// Finds the regions from `model` at rest. The head is the parts that
    /// the humanoid head controls carry along whole; the upper body runs
    /// from the top of the head to a head's height below the chin, as wide
    /// as the art in that band; the full body is every part.
    pub fn of(model: &Model) -> Result<Self, GeometryError> {
        let rest = posed(model, None)?;
        let full_body = bounds(rest.iter().flatten().copied());
        let head = match model.extension::<Humanoid>() {
            Ok(humanoid) => head(model, humanoid, &rest)?,
            Err(_) => None,
        };
        let upper_body = head.and_then(|head| {
            let bottom = head.min.y - (head.max.y - head.min.y) * UPPER_BODY_HEADS;
            bounds(
                rest.iter()
                    .flatten()
                    .copied()
                    .filter(|p| p.y >= bottom && p.y <= head.max.y),
            )
            .map(|band| band.union(head))
        });
        Ok(Self {
            head,
            upper_body,
            full_body,
        })
    }

    #[must_use]
    pub const fn get(&self, region: BodyRegion) -> Option<Bounds2> {
        match region {
            BodyRegion::Head => self.head,
            BodyRegion::UpperBody => self.upper_body,
            BodyRegion::FullBody => self.full_body,
        }
    }
}

fn head(
    model: &Model,
    humanoid: &Humanoid,
    rest: &[Vec<Vec2>],
) -> Result<Option<Bounds2>, GeometryError> {
    let mut moved: Vec<Vec<f32>> = rest.iter().map(|part| vec![0.0; part.len()]).collect();
    for control in HEAD_CONTROLS {
        if humanoid.mapping(control).is_none() {
            continue;
        }
        for value in [-1.0, 1.0] {
            let mut controls = ControlValues::new();
            controls.set(control, value);
            let posed = posed(model, Some((humanoid, &controls)))?;
            for ((far, rest), posed) in moved.iter_mut().zip(rest).zip(&posed) {
                for ((far, rest), posed) in far.iter_mut().zip(rest).zip(posed) {
                    *far = far.max(rest.distance(*posed));
                }
            }
        }
    }
    let spreads: Vec<Option<[f32; 3]>> = moved.iter_mut().map(|part| spread(part)).collect();
    let mut medians: Vec<f32> = spreads
        .iter()
        .flatten()
        .map(|[_, median, _]| *median)
        .filter(|median| *median > 0.0)
        .collect();
    medians.sort_by(f32::total_cmp);
    // Taken over parts, so a densely meshed part counts once.
    let Some(typical) = medians.get(medians.len() / 2).copied() else {
        return Ok(None);
    };
    Ok(bounds(
        rest.iter()
            .zip(&spreads)
            .filter(|(_, spread)| {
                spread.is_some_and(|[low, median, high]| {
                    median >= typical * HEAD_MOVE_SHARE && low >= high * HEAD_RIGIDITY
                })
            })
            .flat_map(|(part, _)| part.iter().copied()),
    ))
}

/// The 10th, 50th and 90th percentiles of a part's displacements, sorting
/// them; `None` for a part without vertices.
fn spread(moved: &mut [f32]) -> Option<[f32; 3]> {
    moved.sort_by(f32::total_cmp);
    let at = |share: f32| {
        moved
            .get(((moved.len() - 1) as f32 * share) as usize)
            .copied()
    };
    Some([at(0.1)?, at(0.5)?, at(0.9)?])
}

/// Every part's drawn world vertices, part by part in node order, after a
/// tick from rest with the given controls. A non-finite vertex is kept so
/// poses line up vertex by vertex; [`bounds`] skips it.
fn posed(
    model: &Model,
    controls: Option<(&Humanoid, &ControlValues)>,
) -> Result<Vec<Vec<Vec2>>, GeometryError> {
    let mut puppet = Puppet::new(model);
    if let Some((humanoid, controls)) = controls {
        humanoid.pose(controls, &mut puppet);
    }
    puppet.tick(model, 0.0);
    let geometry = EvaluatedGeometry::new(model, &puppet)?;
    let mut parts = Vec::new();
    for id in model.nodes_in_order() {
        if !matches!(
            model.node(&id).map(|node| &node.kind),
            Some(ModelNodeKind::Part(_))
        ) {
            continue;
        }
        let mesh = geometry.mesh(&id)?;
        // Only vertices a triangle draws, as in the mesh's own bounds.
        let mut drawn = vec![false; mesh.vertex_count()];
        for (_, triangle) in mesh.triangles() {
            for vertex in triangle {
                if let Some(drawn) = drawn.get_mut(vertex as usize) {
                    *drawn = true;
                }
            }
        }
        parts.push(
            mesh.vertices()
                .filter(|v| drawn[v.index])
                .map(|v| v.world.truncate())
                .collect(),
        );
    }
    Ok(parts)
}

fn bounds(points: impl IntoIterator<Item = Vec2>) -> Option<Bounds2> {
    points
        .into_iter()
        .filter(|p| p.is_finite())
        .fold(None, |bounds, p| {
            let point = Bounds2 { min: p, max: p };
            Some(bounds.map_or(point, |b: Bounds2| b.union(point)))
        })
}
