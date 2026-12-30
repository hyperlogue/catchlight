use super::*;
use catchlight_core::{BlendMode, Model, ModelNodeKind, rank, sort_by_rank};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout<N = NodeId> {
    pub reference_height: f32,
    pub planes: Vec<Plane<N>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plane<N = NodeId> {
    pub id: String,
    pub depth: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallax_depth: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blur_scale: Option<f32>,
    pub layers: Vec<Layer<N>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer<N = NodeId> {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub items: Vec<Item<N>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    try_from = "WrittenItem<N>",
    bound(deserialize = "N: Deserialize<'de>")
)]
pub enum Item<N = NodeId> {
    Local {
        id: String,
        nodes: Vec<N>,
        #[serde(skip_serializing_if = "normal")]
        blend_mode: BlendMode,
    },
    Remainder {
        id: String,
        remainder: bool,
        #[serde(skip_serializing_if = "normal")]
        blend_mode: BlendMode,
    },
    Slot {
        id: String,
        cast_slot: Box<CastSlot<N>>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "N: Deserialize<'de>"))]
struct WrittenItem<N> {
    id: String,
    nodes: Option<Vec<N>>,
    remainder: Option<bool>,
    cast_slot: Option<Box<CastSlot<N>>>,
    blend_mode: Option<BlendMode>,
}

impl<N> TryFrom<WrittenItem<N>> for Item<N> {
    type Error = &'static str;

    fn try_from(written: WrittenItem<N>) -> std::result::Result<Self, Self::Error> {
        let id = written.id;
        let blend_mode = written.blend_mode.unwrap_or_default();
        match (written.nodes, written.remainder, written.cast_slot) {
            (Some(nodes), None, None) => Ok(Self::Local {
                id,
                nodes,
                blend_mode,
            }),
            (None, Some(remainder), None) => Ok(Self::Remainder {
                id,
                remainder,
                blend_mode,
            }),
            (None, None, Some(cast_slot)) if written.blend_mode.is_none() => {
                Ok(Self::Slot { id, cast_slot })
            }
            _ => Err("an item has nodes, the remainder or a cast slot"),
        }
    }
}

impl<N> Item<N> {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Local { id, .. } | Self::Remainder { id, .. } | Self::Slot { id, .. } => id,
        }
    }
    #[must_use]
    pub const fn blend_mode(&self) -> BlendMode {
        match self {
            Self::Local { blend_mode, .. } | Self::Remainder { blend_mode, .. } => *blend_mode,
            Self::Slot { .. } => BlendMode::Normal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastSlot<N = NodeId> {
    pub name: String,
    pub position: glam::Vec2,
    #[serde(default = "one")]
    pub height: f32,
    #[serde(default)]
    pub anchor: Anchor,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_bindings: Vec<ZoneBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_occupant: Option<Occupant<N>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "N: Deserialize<'de>"))]
pub struct Occupant<N = NodeId> {
    pub node: N,
    #[serde(default)]
    pub bindings: Vec<Binding<N>>,
}

impl<N> Default for Layout<N> {
    fn default() -> Self {
        Self {
            reference_height: 1.,
            planes: vec![Plane {
                id: "stage".into(),
                depth: 0.,
                parallax_depth: None,
                blur_scale: None,
                layers: vec![Layer {
                    id: "characters".into(),
                    name: None,
                    items: vec![Item::Remainder {
                        id: "base".into(),
                        remainder: true,
                        blend_mode: BlendMode::Normal,
                    }],
                }],
            }],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub owner: String,
    pub layer: String,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub layout: Layout,
    pub routes: HashMap<NodeId, Route>,
    pub warnings: Vec<String>,
}

impl Plan {
    fn sorted(mut self) -> Self {
        // Added to zero, a negative one is no longer below it.
        sort_by_rank(&mut self.layout.planes, |plane| {
            rank(plane.depth + 0.0).into()
        });
        self
    }
}

impl Layout {
    pub fn plane_of(&self, layer: &str) -> Result<&Plane> {
        self.planes
            .iter()
            .find(|p| p.layers.iter().any(|l| l.id == layer))
            .ok_or_else(|| Error(format!("unknown layer {layer:?}")))
    }

    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        self.planes.iter().flat_map(|p| &p.layers)
    }

    pub fn slot(&self, key: &str) -> Result<(&Layer, &CastSlot)> {
        for l in self.layers() {
            for item in &l.items {
                if let Item::Slot { id, cast_slot } = item
                    && id == key
                {
                    return Ok((l, cast_slot));
                }
            }
        }
        Err(Error(format!("unknown cast slot {key:?}")))
    }

    pub fn validate(&self, model: &Model) -> Result<Plan> {
        let plan = self.compile(model, true)?;
        self.dependencies(model, &plan.routes, true, &mut vec![])?;
        Ok(plan.sorted())
    }

    /// Recovery is view-only. A caller that cannot obtain a plan should
    /// report the diagnostic and play the unmodified model.
    pub fn resolve(&self, model: &Model) -> Result<Plan> {
        let mut plan = self.compile(model, false)?;
        loop {
            let conflicts =
                plan.layout
                    .dependencies(model, &plan.routes, false, &mut plan.warnings)?;
            if conflicts.is_empty() {
                return Ok(plan.sorted());
            }
            // Drop both conflicting overrides together. Re-evaluating inheritance
            // can expose another conflict one level up the original tree.
            let mut changed = false;
            for item in plan
                .layout
                .planes
                .iter_mut()
                .flat_map(|p| &mut p.layers)
                .flat_map(|l| &mut l.items)
            {
                if !conflicts.contains(item.id()) {
                    continue;
                }
                match item {
                    Item::Local { nodes, .. } => {
                        changed |= !nodes.is_empty();
                        nodes.clear();
                    }
                    Item::Slot { cast_slot, .. } => {
                        changed |= cast_slot.default_occupant.take().is_some();
                    }
                    Item::Remainder { .. } => {}
                }
            }
            if !changed {
                return Err(Error("unresolvable plane dependencies".into()));
            }
            let mut next = plan.layout.compile(model, false)?;
            plan.warnings.append(&mut next.warnings);
            next.warnings = plan.warnings;
            plan = next;
        }
    }

    /// Preserve authored order and assignments. Dependency recovery stays view-only.
    pub fn repair_remainder(&self, model: &Model) -> Result<Self> {
        Ok(self.compile(model, false)?.layout)
    }

    fn compile(&self, model: &Model, strict: bool) -> Result<Plan> {
        if !self.reference_height.is_finite() || self.reference_height <= 0. {
            return Err(Error("reference_height must be positive and finite".into()));
        }
        let mut layout = self.clone();
        let mut warnings = vec![];
        let mut planes = HashSet::new();
        let mut layers = HashSet::new();
        let mut items = HashSet::new();
        let mut remainder = None;
        let mut roots = HashMap::new();
        let mut occupants = vec![];
        for plane in &self.planes {
            unique(&mut planes, "plane", &plane.id)?;
            plane.validate_optics()?;
            for layer in &plane.layers {
                unique(&mut layers, "layer", &layer.id)?;
                for item in &layer.items {
                    let id = item.id();
                    unique(&mut items, "item", id)?;
                    let route = Route {
                        owner: id.into(),
                        layer: layer.id.clone(),
                    };
                    let mut assign = |node: &NodeId| -> Result<()> {
                        if model.node(node).is_none() {
                            return issue(
                                strict,
                                &mut warnings,
                                format!("item {id} names missing node {node}"),
                            );
                        }
                        if let Some(previous) = roots.insert(node.clone(), route.clone()) {
                            return Err(Error(format!(
                                "node {node} belongs to both {} and {id}",
                                previous.owner
                            )));
                        }
                        Ok(())
                    };
                    match item {
                        Item::Local { nodes, .. } => {
                            for node in nodes {
                                assign(node)?;
                            }
                        }
                        Item::Remainder {
                            remainder: flag, ..
                        } => {
                            if !flag {
                                return Err(Error(format!("item {id} must set remainder to true")));
                            }
                            if remainder.is_some() {
                                issue(strict, &mut warnings, format!("duplicate remainder {id}"))?;
                            } else {
                                remainder = Some(route);
                            }
                        }
                        Item::Slot {
                            cast_slot: slot, ..
                        } => {
                            slot.transform().validate()?;
                            self.check_defaults(id, &layer.id, &slot.default_bindings)?;
                            if let Some(occupant) = &slot.default_occupant {
                                assign(&occupant.node)?;
                                occupants.push((route, slot, occupant));
                            }
                        }
                    }
                }
            }
        }
        let remainder = if let Some(r) = remainder {
            r
        } else {
            issue(
                strict,
                &mut warnings,
                "missing remainder, using a temporary depth-zero item".into(),
            )?;
            let id = unused(&items);
            let layer = unused(&layers);
            let implicit = Layer {
                id: layer.clone(),
                name: None,
                items: vec![Item::Remainder {
                    id: id.clone(),
                    remainder: true,
                    blend_mode: BlendMode::Normal,
                }],
            };
            if let Some(plane) = layout.planes.iter_mut().find(|p| p.depth == 0.) {
                plane.layers.insert(0, implicit);
            } else {
                layout.planes.push(Plane {
                    id: unused(&planes),
                    depth: 0.,
                    parallax_depth: None,
                    blur_scale: None,
                    layers: vec![implicit],
                });
            }
            Route { owner: id, layer }
        };
        let mut routes = HashMap::new();
        let mut stack: Vec<_> = model
            .roots()
            .iter()
            .map(|id| (id, &remainder, None))
            .collect();
        while let Some((id, parent, locked)) = stack.pop() {
            let Some(node) = model.node(id) else { continue };
            let mut route = roots.get(id).unwrap_or(parent);
            if route != parent
                && let Some(block) = locked
            {
                issue(
                    strict,
                    &mut warnings,
                    format!("item {} splits {block} at node {id}", route.owner),
                )?;
                route = parent;
            }
            let locked = locked.or_else(|| {
                (matches!(node.kind, ModelNodeKind::Composite(_))
                    || layout.slot(&route.owner).is_ok())
                .then_some(id)
            });
            routes.insert(id.clone(), route.clone());
            stack.extend(node.children().iter().map(|child| (child, route, locked)));
        }
        for (route, slot, occupant) in occupants {
            if !routes
                .get(&occupant.node)
                .is_some_and(|r| r.owner == route.owner)
            {
                continue;
            }
            let bound = layout.bindings(
                model,
                bindings::Request {
                    owner: &route.owner,
                    layer: &route.layer,
                    root: Some(&occupant.node),
                    defaults: &slot.default_bindings,
                    explicit: &occupant.bindings,
                },
                strict,
                &mut warnings,
            )?;
            for (id, layer) in bound.layers {
                if let Some(r) = routes.get_mut(&id) {
                    r.layer = layer;
                }
            }
        }
        if !strict {
            for layer in layout.planes.iter_mut().flat_map(|p| &mut p.layers) {
                layer.items.retain(|item| {
                    !matches!(item, Item::Remainder { .. }) || item.id() == remainder.owner
                });
            }
        }
        Ok(Plan {
            layout,
            routes,
            warnings,
        })
    }

    fn dependencies<'a>(
        &self,
        model: &Model,
        routes: &'a HashMap<NodeId, Route>,
        strict: bool,
        warnings: &mut Vec<String>,
    ) -> Result<HashSet<&'a str>> {
        let mut conflicts = HashSet::new();
        let mut same = |a: &NodeId, b: &NodeId, what: &str| -> Result<()> {
            if let (Some(x), Some(y)) = (routes.get(a), routes.get(b))
                && self.plane_of(&x.layer)?.id != self.plane_of(&y.layer)?.id
            {
                issue(
                    strict,
                    warnings,
                    format!("{what} crosses planes between {a} and {b}"),
                )?;
                conflicts.extend([x.owner.as_str(), y.owner.as_str()]);
            }
            Ok(())
        };
        for id in model.node_ids() {
            let Some(node) = model.node(id) else { continue };
            let masks = match &node.kind {
                ModelNodeKind::Part(p) => p.masks(),
                ModelNodeKind::Composite(c) => c.masks(),
                _ => &[],
            };
            for mask in masks {
                same(id, mask.source(), "mask")?;
            }
            let mut parent = node.parent();
            while let Some(p) = parent.and_then(|k| model.node(k).map(|v| (k, v))) {
                if !matches!(p.1.kind, ModelNodeKind::Group) {
                    same(id, p.0, p.1.kind.name())?;
                }
                parent = p.1.parent();
            }
        }
        for weld in model.welds() {
            same(weld.a(), weld.b(), "weld")?;
        }
        Ok(conflicts)
    }
}
fn unique<'a>(set: &mut HashSet<&'a str>, kind: &str, id: &'a str) -> Result<()> {
    check_id(kind, id)?;
    if !set.insert(id) {
        return Err(Error(format!("duplicate {kind} ID {id}")));
    }
    Ok(())
}
fn unused(set: &HashSet<&str>) -> String {
    let mut s = "implicit".to_owned();
    while set.contains(s.as_str()) {
        s.push('_');
    }
    s
}
pub fn issue(strict: bool, warnings: &mut Vec<String>, message: String) -> Result<()> {
    if strict {
        return Err(Error(message));
    }
    warnings.push(message);
    Ok(())
}
