use super::*;
use catchlight_core::{Model, ModelNodeKind, SortedMap};
use catchlight_extension_humanoid::{Humanoid, is_well_formed_key};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    untagged,
    try_from = "WrittenBinding<N>",
    bound(deserialize = "N: Deserialize<'de>")
)]
pub enum Binding<N = NodeId> {
    Node { node: N, layer: String },
    Zone { zone: String, layer: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenBinding<N> {
    node: Option<N>,
    zone: Option<String>,
    layer: String,
}

impl<N> TryFrom<WrittenBinding<N>> for Binding<N> {
    type Error = &'static str;

    fn try_from(written: WrittenBinding<N>) -> std::result::Result<Self, Self::Error> {
        let layer = written.layer;
        match (written.node, written.zone) {
            (Some(node), None) => Ok(Self::Node { node, layer }),
            (None, Some(zone)) => Ok(Self::Zone { zone, layer }),
            _ => Err("a binding is of a node or of a zone"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneBinding {
    pub zone: String,
    pub layer: String,
}

#[derive(Clone, Debug, Default)]
pub struct Routes {
    pub layers: HashMap<NodeId, String>,
}

pub struct Request<'a> {
    pub owner: &'a str,
    pub layer: &'a str,
    pub root: Option<&'a NodeId>,
    pub defaults: &'a [ZoneBinding],
    pub explicit: &'a [Binding],
}

impl Layout {
    pub(crate) fn check_defaults(
        &self,
        owner: &str,
        layer: &str,
        defaults: &[ZoneBinding],
    ) -> Result<()> {
        let mut keys = HashMap::new();
        for b in defaults {
            if !is_well_formed_key(&b.zone)
                || self.plane_of(&b.layer)?.id != self.plane_of(layer)?.id
            {
                return Err(Error(format!(
                    "{owner} cannot route zone {} to layer {}",
                    b.zone, b.layer
                )));
            }
            if let Some(old) = keys.insert(&b.zone, &b.layer)
                && old != &b.layer
            {
                return Err(Error(format!(
                    "{owner} has conflicting defaults for {}",
                    b.zone
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn bindings(
        &self,
        model: &Model,
        request: Request,
        strict: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Routes> {
        let Request {
            owner,
            layer,
            root,
            defaults,
            explicit,
        } = request;
        let base = self.plane_of(layer)?;
        let mut zone_keys = SortedMap::new();
        let mut nodes = HashMap::new();
        for b in defaults {
            zone_keys.insert(&b.zone, (false, &b.layer));
        }
        for b in explicit {
            match b {
                Binding::Node { node, layer } => {
                    if let Some(old) = nodes.insert(node, layer)
                        && old != layer
                    {
                        return Err(Error(format!(
                            "{owner}: conflicting layers for node {node}"
                        )));
                    }
                }
                Binding::Zone { zone, layer } => {
                    if let Some((true, old)) = zone_keys.insert(zone, (true, layer))
                        && old != layer
                    {
                        return Err(Error(format!(
                            "{owner}: conflicting layers for zone {zone}"
                        )));
                    }
                }
            }
        }
        let validate = |node: &NodeId, dest: &str| -> Result<()> {
            let target = self.plane_of(dest)?;
            if target.id != base.id {
                return Err(Error(format!(
                    "node {node} cannot cross from {} to {} on layer {dest}",
                    base.id, target.id
                )));
            }
            let mut current = node;
            loop {
                let entry = model
                    .node(current)
                    .ok_or_else(|| Error(format!("missing node {current}")))?;
                if root == Some(current) {
                    break;
                }
                let Some(parent) = entry.parent() else {
                    if let Some(root) = root {
                        return Err(Error(format!("node {node} is outside character {root}")));
                    }
                    break;
                };
                if matches!(
                    model.node(parent).map(|n| &n.kind),
                    Some(ModelNodeKind::Composite(_))
                ) {
                    return Err(Error(format!("node {node} would split Composite {parent}")));
                }
                current = parent;
            }
            Ok(())
        };
        let mut overrides = HashMap::new();
        for (node, dest) in nodes {
            if let Err(e) = validate(node, dest) {
                layout::issue(strict, warnings, format!("{owner}: {e}"))?;
            } else {
                overrides.insert(node, dest);
            }
        }
        let mut zones: HashMap<NodeId, (bool, &String, &String)> = HashMap::new();
        let humanoid = model.extension::<Humanoid>().ok();
        'zone: for (key, (required, dest)) in zone_keys {
            let Some(members) = humanoid.and_then(|h| h.zone(key)).filter(|v| !v.is_empty()) else {
                if required {
                    layout::issue(strict, warnings, format!("{owner} has no zone {key}"))?;
                }
                continue;
            };
            for id in &members {
                if let Err(e) = validate(id, dest) {
                    layout::issue(strict, warnings, format!("{owner} zone {key}: {e}"))?;
                    continue 'zone;
                }
                if let Some(&(priority, prior, old)) = zones.get(id)
                    && priority == required
                    && old != dest
                {
                    layout::issue(
                        strict,
                        warnings,
                        format!("{owner} zones {prior} and {key} conflict on node {id}"),
                    )?;
                    continue 'zone;
                }
            }
            for id in members {
                if required || !zones.contains_key(&id) {
                    zones.insert(id, (required, key, dest));
                }
            }
        }
        let mut out = Routes::default();
        let mut stack = Vec::new();
        if let Some(id) = root {
            stack.push((id, None, layer));
        } else {
            stack.extend(model.roots().iter().map(|id| (id, None, layer)));
        }
        while let Some((id, inherited, zone)) = stack.pop() {
            let node = model
                .node(id)
                .ok_or_else(|| Error(format!("{owner}: missing root {id}")))?;
            let chosen = overrides.get(id).map(|s| s.as_str()).or(inherited);
            let zone = zones.get(id).map_or(zone, |(_, _, s)| s.as_str());
            out.layers.insert(id.clone(), chosen.unwrap_or(zone).into());
            stack.extend(node.children().iter().map(|child| (child, chosen, zone)));
        }
        Ok(out)
    }
}
