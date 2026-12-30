use super::*;
use catchlight_core::{
    Model, ModelNodeKind, Puppet, SortedMap,
    geometry::{Bounds2, EvaluatedGeometry},
};
use catchlight_extension_humanoid::{Body, Humanoid};
use glam::{Mat4, Vec2};
use serde::{
    Deserializer,
    de::{
        self,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Anchor {
    Named(String),
    Point(Vec2),
    Landmark { landmark: String, fallback: Vec2 },
}

impl<'de> Deserialize<'de> for Anchor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Landmark {
            landmark: String,
            fallback: Vec2,
        }

        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Anchor;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the name of an anchor, a point or a landmark")
            }

            fn visit_str<E>(self, name: &str) -> std::result::Result<Anchor, E> {
                Ok(Anchor::Named(name.to_owned()))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                seq: A,
            ) -> std::result::Result<Anchor, A::Error> {
                Vec2::deserialize(SeqAccessDeserializer::new(seq)).map(Anchor::Point)
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<Anchor, A::Error> {
                let Landmark { landmark, fallback } =
                    Landmark::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Anchor::Landmark { landmark, fallback })
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

impl Default for Anchor {
    fn default() -> Self {
        Self::Point(Vec2::new(0.5, 0.))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    pub position: Vec2,
    pub height: f32,
    pub anchor: Anchor,
    pub flip_x: bool,
}

impl Transform {
    pub fn validate(&self) -> Result<()> {
        if !(self.height.is_finite() && self.height > 0. && self.position.is_finite()) {
            return Err(Error("invalid placement height or position".into()));
        }
        let p = match &self.anchor {
            Anchor::Point(p) | Anchor::Landmark { fallback: p, .. } => *p,
            Anchor::Named(s) if matches!(s.as_str(), "origin" | "center" | "bottom_center") => {
                return Ok(());
            }
            Anchor::Named(s) => return Err(Error(format!("unknown anchor {s}"))),
        };
        if !p.is_finite() || p.min_element() < 0. || p.max_element() > 1. {
            return Err(Error("anchor must be in the unit square".into()));
        }
        Ok(())
    }

    fn anchor_point(&self, bounds: Bounds2, landmark: Option<Vec2>) -> Vec2 {
        let size = bounds.max - bounds.min;
        match &self.anchor {
            Anchor::Named(s) if s == "origin" => Vec2::ZERO,
            Anchor::Named(s) if s == "center" => bounds.min + size * 0.5,
            Anchor::Named(_) => bounds.min + size * Vec2::new(0.5, 0.),
            Anchor::Point(p) => bounds.min + size * *p,
            Anchor::Landmark { fallback, .. } => landmark.unwrap_or(bounds.min + size * *fallback),
        }
    }

    pub fn matrix(
        &self,
        reference_height: f32,
        bounds: Bounds2,
        landmark: Option<Vec2>,
    ) -> Result<Mat4> {
        self.validate()?;
        let size = bounds.max - bounds.min;
        let scale = reference_height * self.height / size.y;
        let anchor = self.anchor_point(bounds, landmark);
        let sx = if self.flip_x { -scale } else { scale };
        let m = Mat4::from_translation(self.position.extend(0.))
            * Mat4::from_scale(glam::Vec3::new(sx, scale, 1.))
            * Mat4::from_translation(-anchor.extend(0.));
        if !m.is_finite() || scale <= 0. || !m.inverse().is_finite() {
            return Err(Error("unusable character rest height or placement".into()));
        }
        Ok(m)
    }
}
impl CastSlot {
    #[must_use]
    pub fn transform(&self) -> Transform {
        Transform {
            position: self.position,
            height: self.height,
            anchor: self.anchor.clone(),
            flip_x: self.flip_x,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Placement {
    pub cast_slot: Option<String>,
    pub layer: Option<String>,
    pub before: Option<String>,
    pub character: Option<NodeId>,
    pub position: Option<Vec2>,
    pub height: Option<f32>,
    pub anchor: Option<Anchor>,
    pub flip_x: Option<bool>,
    pub default_bindings: Vec<ZoneBinding>,
    pub bindings: Vec<Binding>,
    pub enabled: SortedMap<NodeId, bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "WrittenMember")]
pub struct CastMember {
    pub id: String,
    pub model: String,
    #[serde(flatten)]
    pub placement: Placement,
}

/// `flatten` would hold every value back to read it, at the cost that
/// `catchlight_core::formats::clm::read` tells of.
#[derive(Deserialize)]
struct WrittenMember {
    id: String,
    model: String,
    cast_slot: Option<String>,
    layer: Option<String>,
    before: Option<String>,
    character: Option<NodeId>,
    position: Option<Vec2>,
    height: Option<f32>,
    anchor: Option<Anchor>,
    flip_x: Option<bool>,
    #[serde(default)]
    default_bindings: Vec<ZoneBinding>,
    #[serde(default)]
    bindings: Vec<Binding>,
    #[serde(default)]
    enabled: SortedMap<NodeId, bool>,
}

impl From<WrittenMember> for CastMember {
    fn from(written: WrittenMember) -> Self {
        Self {
            id: written.id,
            model: written.model,
            placement: Placement {
                cast_slot: written.cast_slot,
                layer: written.layer,
                before: written.before,
                character: written.character,
                position: written.position,
                height: written.height,
                anchor: written.anchor,
                flip_x: written.flip_x,
                default_bindings: written.default_bindings,
                bindings: written.bindings,
                enabled: written.enabled,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraMove {
    pub start: f64,
    pub center: Vec2,
    pub height: f32,
    /// Omission keeps the magnification at the start of the move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dolly: Option<f32>,
    #[serde(default = "duration")]
    pub duration: f64,
    #[serde(default = "easing")]
    pub easing: String,
}
impl CameraMove {
    pub fn validate(&self) -> Result<()> {
        if !self.start.is_finite() || self.start < 0. {
            return Err(Error("invalid camera move start".into()));
        }
        Camera {
            center: self.center,
            height: self.height,
            dolly: self.dolly.unwrap_or_default(),
            ..Camera::default()
        }
        .validate()
    }
}

const fn duration() -> f64 {
    1.2
}
fn easing() -> String {
    "ease_in_out".into()
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "WrittenShot")]
pub struct Shot {
    pub frame_all: bool,
    pub frame: Vec<String>,
    pub moves: Vec<CameraMove>,
    #[serde(flatten)]
    pub camera: Camera,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WrittenShot {
    frame_all: bool,
    frame: Vec<String>,
    moves: Vec<CameraMove>,
    center: Option<Vec2>,
    height: Option<f32>,
    dolly: Option<f32>,
    focus_depth: Option<f32>,
    defocus_strength: Option<f32>,
    parallax: Option<f32>,
    observer: Option<Vec2>,
}

impl From<WrittenShot> for Shot {
    fn from(written: WrittenShot) -> Self {
        let camera = Camera::default();
        Self {
            frame_all: written.frame_all,
            frame: written.frame,
            moves: written.moves,
            camera: Camera {
                center: written.center.unwrap_or(camera.center),
                height: written.height.unwrap_or(camera.height),
                dolly: written.dolly.unwrap_or(camera.dolly),
                focus_depth: written.focus_depth.unwrap_or(camera.focus_depth),
                defocus_strength: written.defocus_strength.unwrap_or(camera.defocus_strength),
                parallax: written.parallax.unwrap_or(camera.parallax),
                observer: written.observer.unwrap_or(camera.observer),
            },
        }
    }
}

impl Shot {
    fn frame_all() -> Self {
        Self {
            frame_all: true,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cast {
    pub scene: String,
    #[serde(default)]
    pub placements: Vec<CastMember>,
    #[serde(default)]
    pub enabled: SortedMap<NodeId, bool>,
    #[serde(default)]
    pub cleared: Vec<String>,
    #[serde(default = "Shot::frame_all")]
    pub shot: Shot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub version: u32,
    pub assets: SortedMap<String, String>,
    #[serde(flatten)]
    pub cast: Cast,
}

#[derive(Clone, Debug)]
pub struct ResolvedPlacement {
    pub layer: String,
    pub root: Option<NodeId>,
    pub routes: Routes,
    pub transform: Transform,
}

impl Layout {
    pub fn place(
        &self,
        model: &Model,
        id: &str,
        placement: &Placement,
    ) -> Result<ResolvedPlacement> {
        self.place_with(model, id, placement, true, &mut Vec::new())
    }

    /// Re-evaluate a previously valid Project placement after a rig edit.
    /// A broken binding inherits its parent until the author repairs it.
    pub fn preview_placement(
        &self,
        model: &Model,
        id: &str,
        placement: &Placement,
        warnings: &mut Vec<String>,
    ) -> Result<ResolvedPlacement> {
        self.place_with(model, id, placement, false, warnings)
    }

    fn place_with(
        &self,
        model: &Model,
        id: &str,
        placement: &Placement,
        strict: bool,
        warnings: &mut Vec<String>,
    ) -> Result<ResolvedPlacement> {
        check_id("placement", id)?;
        let mut defaults = vec![];
        let (layer, mut transform) = match (&placement.cast_slot, &placement.layer) {
            (Some(slot), None) => {
                let (layer, s) = self.slot(slot)?;
                if placement.before.is_some() {
                    return Err(Error("a cast slot has a fixed insertion point".into()));
                }
                defaults.clone_from(&s.default_bindings);
                (layer.id.clone(), s.transform())
            }
            (None, Some(layer)) => {
                let plane = self.plane_of(layer)?;
                if let Some(before) = &placement.before
                    && !plane
                        .layers
                        .iter()
                        .any(|l| l.id == *layer && l.items.iter().any(|i| i.id() == before))
                {
                    return Err(Error(format!(
                        "unknown insertion point {before} on {layer}"
                    )));
                }
                (
                    layer.clone(),
                    Transform {
                        position: Vec2::ZERO,
                        height: 1.,
                        anchor: Anchor::default(),
                        flip_x: false,
                    },
                )
            }
            _ => return Err(Error("choose either cast_slot or layer".into())),
        };
        if let Some(v) = placement.position {
            transform.position = v;
        }
        if let Some(v) = placement.height {
            transform.height = v;
        }
        if let Some(v) = placement.flip_x {
            transform.flip_x = v;
        }
        if let Some(v) = &placement.anchor {
            transform.anchor = v.clone();
        }
        transform.validate()?;
        self.check_defaults(id, &layer, &placement.default_bindings)?;
        defaults.extend(placement.default_bindings.iter().cloned());
        let mut root = placement.character.clone();
        if root.is_none()
            && let Ok(scene) = model.extension::<Scene>()
        {
            let source = scene.layout();
            let mut candidates = source
                .layers()
                .flat_map(|l| &l.items)
                .filter_map(|i| match i {
                    Item::Slot { cast_slot, .. } => {
                        cast_slot.default_occupant.as_ref().map(|o| &o.node)
                    }
                    _ => None,
                });
            match (candidates.next(), candidates.next()) {
                (Some(one), None) => root = Some(one.clone()),
                _ => return Err(Error(format!("select a character subtree for {id}"))),
            }
        }
        if let Some(n) = &root {
            let mut parent = model
                .node(n)
                .ok_or_else(|| Error(format!("missing character {n}")))?
                .parent();
            while let Some((p, node)) = parent.and_then(|p| model.node(p).map(|v| (p, v))) {
                if matches!(node.kind, ModelNodeKind::Composite(_)) {
                    return Err(Error(format!("character {n} splits Composite {p}")));
                }
                parent = node.parent();
            }
        }
        let routes = self.bindings(
            model,
            bindings::Request {
                owner: id,
                layer: &layer,
                root: root.as_ref(),
                defaults: &defaults,
                explicit: &placement.bindings,
            },
            strict,
            warnings,
        )?;
        Ok(ResolvedPlacement {
            layer,
            root,
            routes,
            transform,
        })
    }
}

impl ResolvedPlacement {
    fn landmark(&self, model: &Model, rest: &Puppet) -> Result<Option<Vec2>> {
        Ok(
            if let Anchor::Landmark { landmark, .. } = &self.transform.anchor
                && let Some((part, _)) = model
                    .extension::<Humanoid>()
                    .ok()
                    .and_then(|h| h.landmark(landmark))
                && self.routes.layers.contains_key(&part)
            {
                let g = EvaluatedGeometry::new(model, rest).map_err(|e| Error(e.to_string()))?;
                Body::landmark_named(model, &g, landmark).map_err(|e| Error(e.to_string()))?
            } else {
                None
            },
        )
    }

    pub fn matrix(&self, model: &Model, rest: &Puppet, reference_height: f32) -> Result<Mat4> {
        let bounds = character_bounds(model, rest, &self.routes, None)?
            .ok_or_else(|| Error("character has no visible artwork".into()))?;
        let landmark = self.landmark(model, rest)?;
        self.transform.matrix(reference_height, bounds, landmark)
    }
}

impl Plan {
    /// Rest measurements for the editor and model checker. Embedded artwork
    /// keeps its authored transform even when it disagrees with the preset.
    pub fn mismatched_slots(&self, model: &Model) -> SortedMap<String, Transform> {
        let mut rest = None;
        let mut mismatches = SortedMap::new();
        let height = self.layout.reference_height;
        for layer in self.layout.layers() {
            for item in &layer.items {
                let Item::Slot { id, cast_slot } = item else {
                    continue;
                };
                let Some(occupant) = &cast_slot.default_occupant else {
                    continue;
                };
                let rest = rest.get_or_insert_with(|| {
                    let mut p = Puppet::new(model);
                    p.tick(model, 0.);
                    p
                });
                let placement = ResolvedPlacement {
                    layer: layer.id.clone(),
                    root: Some(occupant.node.clone()),
                    transform: cast_slot.transform(),
                    routes: Routes {
                        layers: self
                            .routes
                            .iter()
                            .filter(|(_, r)| r.owner == *id)
                            .map(|(n, r)| (n.clone(), r.layer.clone()))
                            .collect(),
                    },
                };
                let Ok(Some(bounds)) = character_bounds(model, rest, &placement.routes, None)
                else {
                    continue;
                };
                let Ok(landmark) = placement.landmark(model, rest) else {
                    continue;
                };
                let position = placement.transform.anchor_point(bounds, landmark);
                let ratio = (bounds.max.y - bounds.min.y) / height;
                if (position.distance(cast_slot.position) > 0.001 * height
                    || (ratio - cast_slot.height).abs() > 0.001)
                    && ratio.is_finite()
                    && ratio > 0.
                    && position.is_finite()
                {
                    mismatches.insert(
                        id.clone(),
                        Transform {
                            position,
                            height: ratio,
                            ..placement.transform
                        },
                    );
                }
            }
        }
        mismatches
    }
}

pub fn character_bounds(
    model: &Model,
    puppet: &Puppet,
    routes: &Routes,
    zone: Option<&str>,
) -> Result<Option<Bounds2>> {
    let geom = EvaluatedGeometry::new(model, puppet).map_err(|e| Error(e.to_string()))?;
    let marked = model
        .extension::<Humanoid>()
        .ok()
        .and_then(|h| h.zone(zone.unwrap_or("full_body")))
        .unwrap_or_default();
    let mut within = HashSet::new();
    let mut todo: Vec<_> = marked.iter().collect();
    while let Some(id) = todo.pop() {
        if let Some(node) = model.node(id)
            && within.insert(id.as_str())
        {
            todo.extend(node.children());
        }
    }
    let mut all = None;
    let mut inside = None;
    for id in routes.layers.keys() {
        if !geom.is_visible(id) {
            continue;
        }
        if !matches!(
            model.node(id).map(|n| &n.kind),
            Some(ModelNodeKind::Part(_))
        ) {
            continue;
        }
        if let Some(b) = geom
            .mesh(id)
            .and_then(|m| m.world_bounds())
            .map_err(|e| Error(e.to_string()))?
        {
            all = Some(all.map_or(b, |a| Bounds2::union(a, b)));
            if within.contains(id.as_str()) {
                inside = Some(inside.map_or(b, |a| Bounds2::union(a, b)));
            }
        }
    }
    Ok(if zone.is_some() {
        inside
    } else {
        inside.or(all)
    })
}

impl Cast {
    /// Validate against the exact model revisions the author edited.
    pub fn validate<'a>(&self, mut model: impl FnMut(&str) -> Option<&'a Model>) -> Result<()> {
        let scene =
            model(&self.scene).ok_or_else(|| Error(format!("missing scene {}", self.scene)))?;
        let layout = match scene.extension::<Scene>() {
            Ok(data) => data.layout(),
            Err(catchlight_core::extension::ExtensionError::Missing) => Layout::default(),
            Err(e) => return Err(Error(e.to_string())),
        };
        layout.validate(scene)?;
        let enabled = |m: &Model, map: &SortedMap<NodeId, bool>| -> Result<()> {
            for id in map.keys() {
                if m.node(id).is_none() {
                    return Err(Error(format!("unknown node {id}")));
                }
            }
            Ok(())
        };
        enabled(scene, &self.enabled)?;
        let mut items: HashSet<_> = layout
            .layers()
            .flat_map(|l| l.items.iter().map(Item::id))
            .collect();
        let mut occupied: HashSet<&str> = HashSet::new();
        for slot in self.cleared.iter().chain(
            self.placements
                .iter()
                .filter_map(|p| p.placement.cast_slot.as_ref()),
        ) {
            layout.slot(slot)?;
            if !occupied.insert(slot) {
                return Err(Error(format!("conflicting occupancy of {slot}")));
            }
        }
        for p in &self.placements {
            if !items.insert(&p.id) {
                return Err(Error(format!("duplicate placement {}", p.id)));
            }
            let m =
                model(&p.model).ok_or_else(|| Error(format!("missing character {}", p.model)))?;
            enabled(m, &p.placement.enabled)?;
            let placed = layout.place(m, &p.id, &p.placement)?;
            let mut puppet = Puppet::new(m);
            puppet.set_enabled_overrides(m, p.placement.enabled.clone());
            puppet.tick(m, 0.);
            placed.matrix(m, &puppet, layout.reference_height)?;
        }
        self.shot.camera.validate()?;
        for id in &self.shot.frame {
            if !self.placements.iter().any(|p| p.id == *id) && layout.slot(id).is_err() {
                return Err(Error(format!("unknown frame subject {id}")));
            }
        }
        for m in &self.shot.moves {
            m.validate()?;
            if std::time::Duration::try_from_secs_f64(m.duration).is_err()
                || !matches!(
                    m.easing.as_str(),
                    "linear" | "ease_in" | "ease_out" | "ease_in_out"
                )
            {
                return Err(Error("invalid shot camera move".into()));
            }
        }
        Ok(())
    }
}
