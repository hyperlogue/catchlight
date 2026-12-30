//! Resolved, independently playable instances in a single ordered scene.
#[cfg(feature = "wgpu")]
mod render;

use crate::{HitTester, Playback, playback::Head};
use catchlight_core::{
    BlendMode, Mat4, Model, NodeId, NodeKind, Puppet, SortedMap, Vec2,
    camera::{CameraEasing, CameraMotion, CameraTransition, Framing},
    extension::ExtensionError,
    geometry::Bounds2,
    sort_by_rank,
};
use catchlight_extension_scene::{
    Binding, Camera, CameraMove, Cast, CastMember, CastSlot, Effects, Error, Item, Layout,
    Placement, Plan, Recipe, Routes, Scene, character_bounds,
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize)]
pub struct Contribution {
    pub instance: usize,
    pub owner: String,
    pub plane: usize,
    pub layer: String,
    pub blend_mode: BlendMode,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub owner: String,
    pub layer: String,
    pub node: NodeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Occupancy {
    Empty,
    Embedded,
    External,
}

#[derive(Debug)]
struct Instance {
    id: String,
    playback: Playback,
    root: Mat4,
    enabled: SortedMap<NodeId, bool>,
    routes: Routes,
    parts: HashMap<NodeId, usize>,
    hit: Option<HitTester>,
    heads: SortedMap<String, Option<Head>>,
}

fn check_enabled(model: &Model, enabled: &SortedMap<NodeId, bool>) -> Result<()> {
    if let Some(id) = enabled.keys().find(|id| model.node(id).is_none()) {
        return Err(Error(format!("unknown enabled override {id}")));
    }
    Ok(())
}

impl Instance {
    fn new(
        id: String,
        model: Model,
        enabled: SortedMap<NodeId, bool>,
        routes: Routes,
        root: Mat4,
    ) -> Self {
        let mut playback = Playback::from_model(model);
        playback.configure(root, enabled.clone());
        Self {
            id,
            playback,
            root,
            enabled,
            routes,
            parts: HashMap::new(),
            hit: None,
            heads: SortedMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct Composition {
    plan: Plan,
    cast: Cast,
    instances: Vec<Instance>,
    contributions: Vec<Contribution>,
    occupants: SortedMap<String, Option<usize>>,
    pub view: View,
}

impl Composition {
    pub fn from_recipe(
        recipe: &Recipe,
        models: &SortedMap<String, Model>,
        aspect: f32,
    ) -> Result<Self> {
        if recipe.version != 1 {
            return Err(Error(format!(
                "unsupported scene recipe version {}",
                recipe.version
            )));
        }
        Self::new(
            recipe.cast.clone(),
            |key| {
                recipe
                    .assets
                    .contains_key(key)
                    .then(|| models.get(key))
                    .flatten()
                    .cloned()
            },
            aspect,
        )
    }

    /// Construct a complete candidate before changing a live cast.
    pub fn new(
        cast: Cast,
        mut model: impl FnMut(&str) -> Option<Model>,
        aspect: f32,
    ) -> Result<Self> {
        Self::build(cast, &mut model, aspect, false)
    }

    /// View-only recovery of a Project cast while its source rigs are edited.
    pub fn preview(
        cast: Cast,
        mut model: impl FnMut(&str) -> Option<Model>,
        aspect: f32,
    ) -> Result<Self> {
        Self::build(cast, &mut model, aspect, true)
    }

    fn build(
        cast: Cast,
        model: &mut dyn FnMut(&str) -> Option<Model>,
        aspect: f32,
        preview: bool,
    ) -> Result<Self> {
        let mut load = |key: &str| model(key).ok_or_else(|| Error(format!("missing model {key}")));
        let set = load(&cast.scene)?;
        let mut plan = match set.extension::<Scene>() {
            Ok(s) => s.resolve(&set),
            Err(ExtensionError::Missing) => Layout::default().resolve(&set),
            Err(e) => Err(Error(e.to_string())),
        }
        .or_else(|e| {
            let mut fallback = Layout::default().resolve(&set)?;
            fallback
                .warnings
                .push(format!("Using ordinary model ordering. {e}"));
            Ok::<_, Error>(fallback)
        })?;
        check_enabled(&set, &cast.enabled)?;
        cast.shot.camera.validate()?;
        let mut enabled = cast.enabled.clone();
        let mut occupants = SortedMap::new();
        let mut ids: HashSet<&str> = HashSet::new();
        let mut taken: HashSet<&str> = HashSet::new();
        let mut members = Vec::new();
        for item in plan.layout.layers().flat_map(|l| &l.items) {
            ids.insert(item.id());
            if let Item::Slot { id, cast_slot } = item {
                let own = cast_slot.default_occupant.as_ref().map(|_| 0);
                occupants.insert(id.clone(), own);
            }
        }
        for id in &cast.cleared {
            plan.layout.slot(id)?;
            if !taken.insert(id) {
                return Err(Error(format!("duplicate cleared cast slot {id}")));
            }
            occupants.insert(id.clone(), None);
        }
        for member in &cast.placements {
            let id = &member.id;
            if !ids.insert(id) {
                return Err(Error(format!("duplicate placement or item {id}")));
            }
            let place = &member.placement;
            let model = load(&member.model)?;
            check_enabled(&model, &place.enabled)?;
            let resolved = if preview {
                plan.layout
                    .preview_placement(&model, id, place, &mut plan.warnings)?
            } else {
                plan.layout.place(&model, id, place)?
            };
            if let Some(slot) = &place.cast_slot {
                if !taken.insert(slot) {
                    return Err(Error(format!("duplicate occupant of {slot}")));
                }
                occupants.insert(slot.clone(), Some(members.len() + 1));
            }
            let mut overrides = place.enabled.clone();
            if let Some(root) = &resolved.root {
                let mut child = root;
                while let Some(parent) = model.node(child).and_then(|n| n.parent()) {
                    if let Some(n) = model.node(parent) {
                        for sibling in n.children().iter().filter(|s| *s != child) {
                            overrides.insert(sibling.clone(), false);
                        }
                    }
                    child = parent;
                }
            }
            let mut rest = Puppet::new(&model);
            rest.set_enabled_overrides(&model, overrides.clone());
            rest.tick(&model, 0.);
            let matrix = resolved.matrix(&model, &rest, plan.layout.reference_height)?;
            members.push(Instance::new(
                id.clone(),
                model,
                overrides,
                resolved.routes,
                matrix,
            ));
        }
        for slot in taken {
            if let (
                _,
                CastSlot {
                    default_occupant: Some(own),
                    ..
                },
            ) = plan.layout.slot(slot)?
            {
                enabled.insert(own.node.clone(), false);
            }
        }
        let mut instances = vec![Instance::new(
            String::new(),
            set,
            enabled,
            Routes::default(),
            Mat4::IDENTITY,
        )];
        instances.extend(members);
        for instance in &instances {
            let name = if instance.id.is_empty() {
                &cast.scene
            } else {
                &instance.id
            };
            for id in instance.playback.puppet().hidden_dependencies() {
                plan.warnings.push(format!(
                    "{name} still evaluates hidden node {id} for an active dependency"
                ));
            }
        }
        let view = View::new(cast.shot.camera);
        let mut out = Self {
            plan,
            cast,
            instances,
            contributions: Vec::new(),
            occupants,
            view,
        };
        out.order()?;
        let mut initial = out.cast.shot.camera;
        if (out.cast.shot.frame_all || !out.cast.shot.frame.is_empty())
            && let Some(f) = out.framing(&out.cast.shot.frame, None, aspect)?
        {
            initial.center = f.center;
            initial.height = f.height;
        }
        out.view = View::timeline(initial, &out.cast.shot.moves)?;
        Ok(out)
    }

    fn order(&mut self) -> Result<()> {
        let mut owners = Vec::new();
        let mut routes: SortedMap<(usize, &str, &str), Vec<NodeId>> = SortedMap::new();
        let mut parts = vec![HashMap::new(); self.instances.len()];
        // Keep the complete authored plan for subsequent overrides. Only
        // visible drawables need a contribution, camera effects or hit tests.
        for (idx, actor) in self.instances.iter().enumerate() {
            let puppet = actor.playback.puppet();
            for &index in puppet.visible_nodes() {
                if !matches!(
                    puppet.get(index).map(|n| &n.kind),
                    Some(NodeKind::Part(_) | NodeKind::Composite(_))
                ) {
                    continue;
                }
                let Some(node) = puppet.node_id(index) else {
                    continue;
                };
                let (owner, layer) = if idx == 0 {
                    let Some(r) = self.plan.routes.get(node) else {
                        continue;
                    };
                    (&r.owner, &r.layer)
                } else {
                    let Some(layer) = actor.routes.layers.get(node) else {
                        continue;
                    };
                    (&actor.id, layer)
                };
                routes
                    .get_or_insert_with((idx, owner, layer), Vec::new)
                    .push(node.clone());
            }
        }
        for layer in self.plan.layout.layers() {
            let free = |before: Option<&str>| {
                self.cast
                    .placements
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        (p.placement.layer.as_deref() == Some(&layer.id)
                            && p.placement.before.as_deref() == before)
                            .then_some((i + 1, p.id.clone(), layer.id.clone(), BlendMode::Normal))
                    })
                    .collect::<Vec<_>>()
            };
            for item in &layer.items {
                owners.extend(free(Some(item.id())));
                let idx = match self.occupants.get(item.id()) {
                    Some(None) => continue,
                    Some(Some(idx)) => *idx,
                    None => 0,
                };
                let id = if idx == 0 {
                    item.id().to_owned()
                } else {
                    self.instances[idx].id.clone()
                };
                owners.push((idx, id, layer.id.clone(), item.blend_mode()));
            }
            owners.extend(free(None));
        }
        for (plane, p) in self.plan.layout.planes.iter().enumerate() {
            for l in &p.layers {
                for (idx, owner, base, mode) in owners
                    .iter()
                    .filter(|o| o.2 == l.id)
                    .chain(owners.iter().filter(|o| o.2 != l.id))
                {
                    let Some(nodes) = routes.remove(&(*idx, owner.as_str(), l.id.as_str())) else {
                        continue;
                    };
                    let piece = self.contributions.len();
                    parts[*idx].extend(nodes.into_iter().map(|node| (node, piece)));
                    self.contributions.push(Contribution {
                        instance: *idx,
                        owner: owner.clone(),
                        plane,
                        layer: l.id.clone(),
                        blend_mode: if base == &l.id {
                            *mode
                        } else {
                            BlendMode::Normal
                        },
                    });
                }
            }
        }
        if let Some(((_, id, layer), _)) = routes
            .iter()
            .find(|((idx, id, _), _)| *idx != 0 || !self.occupants.contains_key(*id))
        {
            return Err(Error(format!("unassigned item {id} on {layer}")));
        }
        for (instance, parts) in self.instances.iter_mut().zip(parts) {
            instance.parts = parts;
        }
        Ok(())
    }

    #[must_use]
    pub const fn plan(&self) -> &Plan {
        &self.plan
    }
    #[must_use]
    pub const fn cast(&self) -> &Cast {
        &self.cast
    }
    #[must_use]
    pub fn contributions(&self) -> &[Contribution] {
        &self.contributions
    }
    pub fn instances(&self) -> impl ExactSizeIterator<Item = (&Playback, &HashMap<NodeId, usize>)> {
        self.instances.iter().map(|a| (&a.playback, &a.parts))
    }
    pub fn occupancy(&self, slot: &str) -> Result<Occupancy> {
        Ok(
            match self
                .occupants
                .get(slot)
                .ok_or_else(|| Error(format!("unknown cast slot {slot}")))?
            {
                None => Occupancy::Empty,
                Some(0) => Occupancy::Embedded,
                Some(_) => Occupancy::External,
            },
        )
    }
    fn index(&self, id: &str) -> Result<Option<usize>> {
        if let Some(o) = self.occupants.get(id) {
            return Ok(*o);
        }
        self.instances
            .iter()
            .position(|a| a.id == id)
            .map(Some)
            .ok_or_else(|| Error(format!("unknown subject {id}")))
    }
    pub fn playback_mut(&mut self, id: &str) -> Result<&mut Playback> {
        let idx = self
            .index(id)?
            .ok_or_else(|| Error(format!("empty cast slot {id}")))?;
        if idx == 0 && !id.is_empty() {
            return Err(Error(format!(
                "{id} is embedded and shares the scene timeline"
            )));
        }
        Ok(&mut self.instances[idx].playback)
    }
    pub fn frame_at(&mut self, now_ms: f64, elapsed: f64) -> bool {
        let mut moving = self.view.advance(elapsed);
        for actor in &mut self.instances {
            moving |= actor.playback.frame(now_ms);
        }
        moving
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        let mut moving = self.view.advance(f64::from(dt));
        for actor in &mut self.instances {
            moving |= actor.playback.tick(dt);
        }
        moving
    }
    pub fn candidate(
        &self,
        cast: Cast,
        models: &SortedMap<String, Model>,
        aspect: f32,
    ) -> Result<Self> {
        let mut cast = cast;
        let keep_camera = cast.shot == self.cast.shot;
        if keep_camera {
            // An initial shot may name an actor being cleared or replaced.
            cast.shot.frame.retain(|id| {
                self.occupants.contains_key(id) || cast.placements.iter().any(|p| p.id == *id)
            });
        }
        let mut next = Self::new(cast, |key| models.get(key).cloned(), aspect)?;
        if keep_camera {
            next.view = self.view.clone();
        }
        Ok(next)
    }
    /// Swap only after the caller has prepared the candidate on its device.
    pub fn install(&mut self, mut next: Self) {
        for a in &mut next.instances {
            if let Some(prev) = self.instances.iter_mut().find(|p| {
                a.id == p.id
                    && a.playback.model().identity() == p.playback.model().identity()
                    && a.playback.model().generation() == p.playback.model().generation()
            }) {
                std::mem::swap(&mut a.playback, &mut prev.playback);
                a.playback.configure(a.root, a.enabled.clone());
                if prev.enabled == a.enabled {
                    a.hit = prev.hit.take();
                }
            }
        }
        *self = next;
    }
    #[must_use]
    pub fn placing(&self, id: String, model: String, placement: Placement) -> Cast {
        let mut cast = self.cast.clone();
        if let Some(slot) = &placement.cast_slot {
            cast.cleared.retain(|s| s != slot);
            cast.placements
                .retain(|m| m.placement.cast_slot.as_ref() != Some(slot));
        }
        cast.placements.push(CastMember {
            id,
            model,
            placement,
        });
        cast
    }
    pub fn slot_change(&self, slot: &str, reset: bool) -> Result<Cast> {
        self.plan.layout.slot(slot)?;
        let mut cast = self.cast.clone();
        cast.placements
            .retain(|p| p.placement.cast_slot.as_deref() != Some(slot));
        cast.cleared.retain(|s| s != slot);
        if !reset {
            cast.cleared.push(slot.into());
        }
        Ok(cast)
    }
    pub fn binding(&self, id: &str, binding: Binding, remove: bool) -> Result<Cast> {
        let mut cast = self.cast.clone();
        let p = cast
            .placements
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| Error(format!("unknown external placement {id}")))?;
        p.placement.bindings.retain(|old| match (old, &binding) {
            (Binding::Node { node: a, .. }, Binding::Node { node: b, .. }) => a != b,
            (Binding::Zone { zone: a, .. }, Binding::Zone { zone: b, .. }) => a != b,
            _ => true,
        });
        if !remove {
            p.placement.bindings.push(binding);
        }
        Ok(cast)
    }
    fn subject(&self, i: usize, id: &str) -> std::borrow::Cow<'_, Routes> {
        if i != 0 {
            return std::borrow::Cow::Borrowed(&self.instances[i].routes);
        }
        std::borrow::Cow::Owned(Routes {
            layers: self
                .plan
                .routes
                .iter()
                .filter(|(_, r)| r.owner == id)
                .map(|(n, r)| (n.clone(), r.layer.clone()))
                .collect(),
        })
    }

    pub fn framing(
        &self,
        ids: &[String],
        zone: Option<&str>,
        aspect: f32,
    ) -> Result<Option<Framing>> {
        if !aspect.is_finite() || aspect <= 0. {
            return Err(Error("invalid viewport aspect".into()));
        }
        let mut planes = vec![None; self.plan.layout.planes.len()];
        let mut include = |plane: usize, b: Bounds2| {
            let slot = &mut planes[plane];
            *slot = Some(slot.map_or(b, |prior| Bounds2::union(prior, b)));
        };
        for id in ids {
            let Some(i) = self.index(id)? else { continue };
            let a = &self.instances[i];
            let subset = self.subject(i, id);
            let mut rest = Puppet::new(a.playback.model());
            rest.set_enabled_overrides(a.playback.model(), a.enabled.clone());
            rest.tick_with_root(a.playback.model(), a.root, 0.);
            if let Some(bounds) = character_bounds(a.playback.model(), &rest, &subset, zone)?
                && let Some(c) = self
                    .contributions
                    .iter()
                    .find(|c| c.instance == i && (i != 0 || c.owner == *id))
            {
                include(c.plane, bounds);
            }
        }
        if ids.is_empty() {
            for a in &self.instances {
                let puppet = a.playback.puppet();
                crate::readout::drawables(a.playback.model(), puppet, |_, idx, part| {
                    let Some(part) = part else { return };
                    let Some(slot) = puppet.node_id(idx).and_then(|node| a.parts.get(node)) else {
                        return;
                    };
                    let plane = self.contributions[*slot].plane;
                    for point in crate::readout::posed(part, puppet.transforms().get(idx)) {
                        include(
                            plane,
                            Bounds2 {
                                min: point,
                                max: point,
                            },
                        );
                    }
                });
            }
        }
        // The camera center is in world units. Find it before scaling each
        // plane about that center, then fit the furthest projected edge.
        let mut projected = Vec::new();
        for (i, bounds) in planes.into_iter().enumerate() {
            let Some(b) = bounds else { continue };
            let effect = self.effects(i, 1.)?;
            projected.push((
                Bounds2 {
                    min: b.min + effect.offset,
                    max: b.max + effect.offset,
                },
                effect.scale,
            ));
        }
        let Some(union) = projected.iter().map(|(b, _)| *b).reduce(Bounds2::union) else {
            return Ok(None);
        };
        let center = (union.min + union.max) * 0.5;
        let half = projected
            .into_iter()
            .fold(Vec2::ZERO, |extent, (b, scale)| {
                extent.max((center - b.min).max(b.max - center) * scale)
            });
        let height = half.y.max(half.x / aspect) * 2. * 1.05;
        Ok((height > 0. && height.is_finite()).then_some(Framing { center, height }))
    }
    pub fn effects(&self, plane: usize, viewport_height: f32) -> Result<Effects> {
        let p = self
            .plan
            .layout
            .planes
            .get(plane)
            .ok_or_else(|| Error("unknown plane".into()))?;
        self.view
            .camera()
            .effects(p, self.plan.layout.reference_height, viewport_height)
    }
    pub fn coordinates(
        &self,
        plane: Option<&str>,
        point: Vec2,
        size: Vec2,
        inverse: bool,
    ) -> Result<Vec2> {
        if !size.is_finite() || size.min_element() <= 0. || !point.is_finite() {
            return Err(Error("invalid viewport or point".into()));
        }
        let camera = self.view.camera();
        let e = if let Some(id) = plane {
            let i = self
                .plan
                .layout
                .planes
                .iter()
                .position(|p| p.id == id)
                .ok_or_else(|| Error(format!("unknown plane {id}")))?;
            self.effects(i, size.y)?
        } else {
            Effects {
                offset: -camera.observer * self.plan.layout.reference_height,
                scale: 1. + camera.dolly,
                sigma: 0.,
            }
        };
        Ok(if inverse {
            camera.world_at(point, size, e)
        } else {
            camera.canvas_at(point, size, e)
        })
    }
    pub fn look_at(&mut self, id: &str, point: Option<Vec2>, size: Vec2) -> Result<()> {
        let i = self
            .index(id)?
            .ok_or_else(|| Error(format!("empty cast slot {id}")))?;
        let c = self
            .contributions
            .iter()
            .find(|c| c.instance == i && (i != 0 || id.is_empty() || c.owner == id))
            .ok_or_else(|| Error(format!("no character plane for {id}")))?;
        let plane = &self.plan.layout.planes[c.plane].id;
        let target = point
            .map(|p| self.coordinates(Some(plane), p, size, true))
            .transpose()?;
        let owner = &c.owner;
        let head = if let Some(head) = self.instances[i].heads.get(owner) {
            *head
        } else {
            let a = &self.instances[i];
            let subset = self.subject(i, owner);
            let m = a.playback.model();
            let mut rest = Puppet::new(m);
            rest.set_enabled_overrides(m, a.enabled.clone());
            rest.tick(m, 0.);
            let head = Head::measure(
                character_bounds(m, &rest, &subset, Some("head"))?,
                character_bounds(m, &rest, &subset, None)?,
            );
            self.instances[i].heads.insert(owner.clone(), head);
            head
        };
        let a = &mut self.instances[i];
        a.playback.look_from(
            target.map(|p| a.root.inverse().transform_point3(p.extend(0.)).truncate()),
            head,
        );
        Ok(())
    }
    pub fn pick(&mut self, point: Vec2, size: Vec2) -> Result<Option<Hit>> {
        for (index, c) in self.contributions.iter().enumerate().rev() {
            let p = self.coordinates(
                Some(&self.plan.layout.planes[c.plane].id),
                point,
                size,
                true,
            )?;
            let a = &mut self.instances[c.instance];
            let (m, puppet) = a.playback.model_and_puppet();
            let tester = a.hit.get_or_insert_with(|| {
                let mut h = HitTester::new(1, 1);
                for t in puppet.render_textures() {
                    h.prepare(m, t.0 as usize);
                }
                h
            });
            let parts = tester.parts_in(m, puppet, p, |idx| {
                puppet.node_id(idx).and_then(|id| a.parts.get(id)) == Some(&index)
            });
            if let Some(node) = parts.first().and_then(|idx| puppet.node_id(*idx)) {
                return Ok(Some(Hit {
                    owner: c.owner.clone(),
                    layer: c.layer.clone(),
                    node: node.clone(),
                }));
            }
        }
        Ok(None)
    }
}

#[derive(Debug, Clone)]
pub struct View {
    initial: Camera,
    motion: CameraMotion,
    moves: Vec<TimedMove>,
    dolly: Option<DollyMove>,
    time: f64,
    pub paused: bool,
}
#[derive(Debug, Clone, Copy)]
struct TimedMove {
    start: f64,
    target: Framing,
    dolly: Option<f32>,
    curve: CameraTransition,
}

#[derive(Debug, Clone, Copy)]
struct DollyMove {
    start: f64,
    from: f32,
    to: f32,
    curve: CameraTransition,
}

impl DollyMove {
    fn at(self, time: f64) -> f32 {
        let t = self.curve.progress(time - self.start);
        (f64::from(self.from) * (1. - t) + f64::from(self.to) * t) as f32
    }
}

const fn frame(c: Camera) -> Framing {
    Framing {
        center: c.center,
        height: c.height,
    }
}

pub fn transition(duration: f64, easing: &str) -> Result<CameraTransition> {
    let duration = Duration::try_from_secs_f64(duration)
        .map_err(|_| Error("invalid camera duration".into()))?;
    let easing = match easing {
        "linear" => CameraEasing::Linear,
        "ease_in" => CameraEasing::EaseIn,
        "ease_out" => CameraEasing::EaseOut,
        "ease_in_out" => CameraEasing::EaseInOut,
        _ => return Err(Error(format!("unknown camera easing {easing}"))),
    };
    Ok(CameraTransition { duration, easing })
}
impl View {
    #[must_use]
    pub const fn new(c: Camera) -> Self {
        Self {
            initial: c,
            motion: CameraMotion::new(Framing {
                center: c.center,
                height: c.height,
            }),
            moves: Vec::new(),
            dolly: None,
            time: 0.,
            paused: false,
        }
    }
    pub fn timeline(camera: Camera, moves: &[CameraMove]) -> Result<Self> {
        camera.validate()?;
        let mut view = Self::new(camera);
        for m in moves {
            m.validate()?;
            view.moves.push(TimedMove {
                start: m.start,
                target: Framing {
                    center: m.center,
                    height: m.height,
                },
                dolly: m.dolly,
                curve: transition(m.duration, &m.easing)?,
            });
        }
        // No start is negative, but it can be a zero with that sign.
        sort_by_rank(&mut view.moves, |timed| (timed.start + 0.0).to_bits());
        view.seek(0.)?;
        Ok(view)
    }
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        if !seconds.is_finite() || seconds < 0. {
            return Err(Error("invalid camera time".into()));
        }
        self.time = seconds;
        self.motion = CameraMotion::new(frame(self.initial));
        self.dolly = None;
        let mut elapsed = 0.;
        for m in self.moves.iter().take_while(|m| m.start <= seconds) {
            self.motion.advance(m.start - elapsed);
            self.motion.move_to(m.target, m.curve);
            let from = self.dolly.map_or(self.initial.dolly, |d| d.at(m.start));
            self.dolly = Some(DollyMove {
                start: m.start,
                from,
                to: m.dolly.unwrap_or(from),
                curve: m.curve,
            });
            elapsed = m.start;
        }
        self.motion.advance(seconds - elapsed);
        Ok(())
    }
    #[must_use]
    pub fn camera(&self) -> Camera {
        let current = self.motion.framing();
        Camera {
            center: current.center,
            height: current.height,
            dolly: self.dolly.map_or(self.initial.dolly, |d| d.at(self.time)),
            ..self.initial
        }
    }
    pub fn set_camera(&mut self, c: Camera) -> Result<()> {
        c.validate()?;
        if frame(c) == self.motion.framing() {
            // An observer update must not interrupt an in-flight dolly.
            if c.dolly != self.camera().dolly {
                self.dolly = None;
                self.initial.dolly = c.dolly;
            }
            self.initial = Camera {
                center: self.initial.center,
                height: self.initial.height,
                dolly: self.initial.dolly,
                ..c
            };
        } else {
            self.moves.clear();
            self.dolly = None;
            self.motion = CameraMotion::new(frame(c));
            self.initial = c;
        }
        Ok(())
    }
    pub fn move_to(&mut self, target: Framing, curve: CameraTransition) -> Result<()> {
        self.move_to_with_dolly(target, None, curve)
    }
    pub fn move_to_with_dolly(
        &mut self,
        target: Framing,
        dolly: Option<f32>,
        curve: CameraTransition,
    ) -> Result<()> {
        let from = self.camera();
        Camera {
            center: target.center,
            height: target.height,
            dolly: dolly.unwrap_or(from.dolly),
            ..from
        }
        .validate()?;
        self.initial = from;
        self.moves = vec![TimedMove {
            start: 0.,
            target,
            dolly,
            curve,
        }];
        self.seek(0.)
    }
    pub fn advance(&mut self, dt: f64) -> bool {
        if self.paused || !dt.is_finite() || self.moves.is_empty() {
            return false;
        }
        let time = self.time + dt.max(0.);
        if self
            .moves
            .iter()
            .any(|m| m.start > self.time && m.start <= time)
        {
            let _ = self.seek(time);
        } else {
            self.time = time;
            self.motion.advance(dt);
        }
        self.motion.moving()
            || self
                .dolly
                .is_some_and(|d| d.from != d.to && d.curve.progress(time - d.start) < 1.)
            || self.moves.last().is_some_and(|m| m.start > time)
    }
}
