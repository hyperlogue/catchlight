use std::collections::HashSet;

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry, GeometryError};
use catchlight_core::{Model, ModelNodeKind, NodeId, Puppet, Vec2};

use crate::Humanoid;

/// A standard zone: a stretch of the body an author marks as a list of
/// nodes, for a camera to frame. It is everything drawn by the parts at or
/// under them. Every zone is optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Zone {
    /// The face, the ears, the hair around the skull and small accessories
    /// on it. Not long hair that hangs below the head, nor a large hat.
    Head,
    /// The face alone, from the brows to the chin and cheek to cheek, with
    /// the eyes, the nose and the mouth on it: no hair, ears or neck.
    Face,
    /// The whole character, without props or a background. Unmarked, it is
    /// every part.
    FullBody,
}

impl Zone {
    pub const ALL: [Self; 3] = [Self::Head, Self::Face, Self::FullBody];

    /// The name it is marked under.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Face => "face",
            Self::FullBody => "full_body",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|z| z.name() == name)
    }
}

/// A standard landmark: a point on the body an author pins to a vertex
/// slot, so it moves with the vertex. Every landmark is optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Landmark {
    /// On the body's centre line, at the height where a bust shot ends.
    Chest,
    /// On the body's centre line, at the natural waist, where a waist-up
    /// shot ends.
    Waist,
}

impl Landmark {
    pub const ALL: [Self; 2] = [Self::Chest, Self::Waist];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chest => "chest",
            Self::Waist => "waist",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }
}

/// Where a point lies by height against the chest and the waist, the cuts a
/// bust shot and a waist-up shot end at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Band {
    AboveChest,
    ChestToWaist,
    BelowWaist,
}

impl Band {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::AboveChest => "above_chest",
            Self::ChestToWaist => "chest_to_waist",
            Self::BelowWaist => "below_waist",
        }
    }
}

/// Where a model's marked zones and landmarks lie in one pose, in world
/// units, Y up. The head and the face are `None` unless marked; the full body, when not
/// marked, is every part. A landmark is `None` unless marked on a filled
/// slot. A zone whose parts draw nothing is `None` too.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub head: Option<Bounds2>,
    pub face: Option<Bounds2>,
    pub full_body: Option<Bounds2>,
    pub chest: Option<Vec2>,
    pub waist: Option<Vec2>,
}

impl Body {
    /// Measures everything in `geometry`, an evaluation of a puppet of
    /// `model`, so it follows the pose: a marked head moves as it turns.
    pub fn measure(model: &Model, geometry: &EvaluatedGeometry) -> Result<Self, GeometryError> {
        Ok(Self {
            head: Self::zone(model, geometry, Zone::Head)?,
            face: Self::zone(model, geometry, Zone::Face)?,
            full_body: Self::zone(model, geometry, Zone::FullBody)?,
            chest: Self::landmark(model, geometry, Landmark::Chest)?,
            waist: Self::landmark(model, geometry, Landmark::Waist)?,
        })
    }

    /// Measures everything with every param at its default.
    pub fn at_rest(model: &Model) -> Result<Self, GeometryError> {
        let mut puppet = Puppet::new(model);
        puppet.tick(model, 0.0);
        let geometry = EvaluatedGeometry::new(model, &puppet)?;
        Self::measure(model, &geometry)
    }

    /// Measures only `zone`, for a caller that follows one every frame.
    pub fn zone(
        model: &Model,
        geometry: &EvaluatedGeometry,
        zone: Zone,
    ) -> Result<Option<Bounds2>, GeometryError> {
        Self::zone_named(model, geometry, zone.name())
    }

    /// As [`Self::zone`], for any key: a standard one, or an author's own.
    pub fn zone_named(
        model: &Model,
        geometry: &EvaluatedGeometry,
        key: &str,
    ) -> Result<Option<Bounds2>, GeometryError> {
        match humanoid(model).and_then(|h| h.zone(key)) {
            Some(nodes) => drawn_bounds(geometry, &parts_under(model, &nodes)),
            None if key == Zone::FullBody.name() => drawn_bounds(geometry, &all_parts(model)),
            None => Ok(None),
        }
    }

    /// Where `landmark`'s vertex is now.
    pub fn landmark(
        model: &Model,
        geometry: &EvaluatedGeometry,
        landmark: Landmark,
    ) -> Result<Option<Vec2>, GeometryError> {
        Self::landmark_named(model, geometry, landmark.name())
    }

    /// As [`Self::landmark`], for any key: a standard one, or an author's
    /// own.
    pub fn landmark_named(
        model: &Model,
        geometry: &EvaluatedGeometry,
        key: &str,
    ) -> Result<Option<Vec2>, GeometryError> {
        let Some((part, slot)) = humanoid(model).and_then(|h| h.landmark(key)) else {
            return Ok(None);
        };
        let Some(vertex) = model
            .slot(&part, &slot)
            .and_then(catchlight_core::Slot::vertex)
        else {
            return Ok(None);
        };
        if !geometry.is_visible(&part) {
            return Ok(None);
        }
        let mesh = geometry.mesh(&part)?;
        Ok(mesh
            .vertices()
            .find(|v| v.index == vertex as usize)
            .map(|v| v.world.truncate())
            .filter(|p| p.is_finite()))
    }

    /// From the top of the marked head down to `landmark`, as wide as what
    /// the model draws in that band: a bust shot ends at the chest, a
    /// waist-up shot at the waist. `None` unless both are marked and the
    /// landmark lies below the head's top.
    pub fn head_down_to(
        model: &Model,
        geometry: &EvaluatedGeometry,
        landmark: Landmark,
    ) -> Result<Option<Bounds2>, GeometryError> {
        let (Some(head), Some(point)) = (
            Self::zone(model, geometry, Zone::Head)?,
            Self::landmark(model, geometry, landmark)?,
        ) else {
            return Ok(None);
        };
        let (bottom, top) = (point.y, head.max.y);
        if bottom >= top {
            return Ok(None);
        }
        let band = drawn_points(geometry, &all_parts(model))?
            .filter(|p| p.y >= bottom && p.y <= top)
            .fold(head, |b, p| b.union(Bounds2 { min: p, max: p }));
        Ok(Some(Bounds2 {
            min: Vec2::new(band.min.x, bottom.min(head.min.y)),
            max: band.max,
        }))
    }

    /// The band `point` is in, in the pose `geometry` is of. `None` unless
    /// the chest and the waist are both marked, the chest the higher.
    pub fn band(
        model: &Model,
        geometry: &EvaluatedGeometry,
        point: Vec2,
    ) -> Result<Option<Band>, GeometryError> {
        let (Some(chest), Some(waist)) = (
            Self::landmark(model, geometry, Landmark::Chest)?,
            Self::landmark(model, geometry, Landmark::Waist)?,
        ) else {
            return Ok(None);
        };
        if chest.y <= waist.y {
            return Ok(None);
        }
        Ok(Some(if point.y > chest.y {
            Band::AboveChest
        } else if point.y >= waist.y {
            Band::ChestToWaist
        } else {
            Band::BelowWaist
        }))
    }

    /// The keys of the zones each of `parts` is in, in key order: every zone
    /// marked at the part or over it, and the full body for every part while
    /// it is not marked.
    #[must_use]
    pub fn zones_of(model: &Model, parts: &[NodeId]) -> Vec<Vec<String>> {
        let mut zones: Vec<(&str, Option<HashSet<NodeId>>)> = humanoid(model)
            .into_iter()
            .flat_map(Humanoid::zones)
            .map(|(key, nodes)| (key, Some(parts_under(model, &nodes).into_iter().collect())))
            .collect();
        let full_body = Zone::FullBody.name();
        if let Err(at) = zones.binary_search_by_key(&full_body, |(key, _)| key) {
            zones.insert(at, (full_body, None));
        }
        parts
            .iter()
            .map(|part| {
                zones
                    .iter()
                    .filter(|(_, within)| within.as_ref().is_none_or(|w| w.contains(part)))
                    .map(|(key, _)| (*key).to_owned())
                    .collect()
            })
            .collect()
    }

    #[must_use]
    pub const fn get(&self, zone: Zone) -> Option<Bounds2> {
        match zone {
            Zone::Head => self.head,
            Zone::Face => self.face,
            Zone::FullBody => self.full_body,
        }
    }

    #[must_use]
    pub const fn point(&self, landmark: Landmark) -> Option<Vec2> {
        match landmark {
            Landmark::Chest => self.chest,
            Landmark::Waist => self.waist,
        }
    }
}

fn humanoid(model: &Model) -> Option<&Humanoid> {
    model.extension::<Humanoid>().ok()
}

fn is_part(model: &Model, id: &NodeId) -> bool {
    matches!(
        model.node(id).map(|node| &node.kind),
        Some(ModelNodeKind::Part(_))
    )
}

fn all_parts(model: &Model) -> Vec<NodeId> {
    model
        .nodes_in_order()
        .into_iter()
        .filter(|id| is_part(model, id))
        .collect()
}

/// The parts among `nodes` and their descendants, each once. A node the
/// model lacks contributes nothing.
fn parts_under(model: &Model, nodes: &[NodeId]) -> Vec<NodeId> {
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    let mut stack: Vec<NodeId> = nodes.to_vec();
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(node) = model.node(&id) else {
            continue;
        };
        stack.extend(node.children().iter().cloned());
        if is_part(model, &id) {
            parts.push(id);
        }
    }
    parts
}

/// The world positions of the vertices a triangle of `parts` draws, as in
/// a mesh's own bounds; non-finite ones are skipped, as is a part drawn
/// fully transparent, such as a mask.
fn drawn_points<'a>(
    geometry: &'a EvaluatedGeometry,
    parts: &[NodeId],
) -> Result<impl Iterator<Item = Vec2> + 'a, GeometryError> {
    let mut points = Vec::new();
    for id in parts {
        if !geometry.is_visible(id) || geometry.opacity(id).is_some_and(|o| o <= 0.0) {
            continue;
        }
        let mesh = geometry.mesh(id)?;
        let mut drawn = vec![false; mesh.vertex_count()];
        for (_, triangle) in mesh.triangles() {
            for vertex in triangle {
                if let Some(drawn) = drawn.get_mut(vertex as usize) {
                    *drawn = true;
                }
            }
        }
        points.extend(
            mesh.vertices()
                .filter(|v| drawn[v.index])
                .map(|v| v.world.truncate())
                .filter(|p| p.is_finite()),
        );
    }
    Ok(points.into_iter())
}

fn drawn_bounds(
    geometry: &EvaluatedGeometry,
    parts: &[NodeId],
) -> Result<Option<Bounds2>, GeometryError> {
    Ok(drawn_points(geometry, parts)?.fold(None, |bounds, p| {
        let point = Bounds2 { min: p, max: p };
        Some(bounds.map_or(point, |b: Bounds2| b.union(point)))
    }))
}
