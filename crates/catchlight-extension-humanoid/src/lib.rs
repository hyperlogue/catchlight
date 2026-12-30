//! The official `catchlight.humanoid` extension: the standard humanoid
//! controls, and the mappings that link each one to a model's param, so one
//! source of face and body tracking can pose any model that maps them; and
//! the author's description of the body for a camera to frame it: its
//! **zones**, stretches such as the head marked as lists of nodes, and its
//! **landmarks**, points such as the chest pinned to vertex slots. [`Body`]
//! measures both in any pose.
//!
//! ```no_run
//! # use catchlight_core::{Model, Puppet};
//! # use catchlight_extension_humanoid::{controls_from_arkit, Humanoid};
//! # fn frame(model: &Model, puppet: &mut Puppet, arkit: impl Fn(&str) -> f32, head_yaw: f32) {
//! let mut controls = controls_from_arkit(arkit);
//! controls.set("head_yaw", head_yaw);
//! if let Ok(humanoid) = model.extension::<Humanoid>() {
//!     humanoid.aim_tracked(&mut controls);
//!     humanoid.pose(&controls, puppet);
//! }
//! puppet.tick(model, 1.0 / 60.0);
//! # }
//! ```

mod arkit;
pub mod authoring;
mod blink;
mod body;
mod controls;
mod gaze;
mod keys;
pub mod names;

pub use arkit::{ARKIT_BLEND_SHAPES, controls_from_arkit};
pub use blink::Blink;
pub use body::{Band, Body, Landmark, Zone};
pub use controls::{
    CONTROLS, Control, ControlValues, Travel, TravelUnit, clamp_control, control, control_range,
};
pub use gaze::{Gaze, HeadGaze};
pub use keys::{is_custom_key, is_well_formed_key};

use std::collections::BTreeMap;

use catchlight_core::extension::{
    DecodeError, Extension, IdRef, MigrationError, Payload, RawExtension, RefTable, Warning,
};
use catchlight_core::{Model, NodeId, ParamId, Puppet, SlotId};

/// The warning codes [`Humanoid`] raises from its check.
pub mod codes {
    pub const SHARED_PARAM: &str = "catchlight.humanoid/shared-param";
    pub const NONSTANDARD_CONTROL: &str = "catchlight.humanoid/nonstandard-control";
    pub const DRIVEN_PARAM: &str = "catchlight.humanoid/driven-param";
    pub const NON_FINITE_STOP: &str = "catchlight.humanoid/non-finite-stop";
    pub const NONSTANDARD_ZONE: &str = "catchlight.humanoid/nonstandard-zone";
    pub const NONSTANDARD_LANDMARK: &str = "catchlight.humanoid/nonstandard-landmark";
    pub const UNFILLED_LANDMARK: &str = "catchlight.humanoid/unfilled-landmark";
}

/// Links one control to one param: `stops` are the param values the control's
/// -1, 0 and +1 land on, linear between neighbours. A stop may lie outside
/// the param's range, and the stops may descend.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlMapping {
    pub param: ParamId,
    pub stops: [f32; 3],
    /// How far -1 and +1 take this model from how it is drawn, in the unit of
    /// the control's [`Travel`]. A mapping of a standard control has this if
    /// and only if the control does, once it is [set](Humanoid::set).
    pub travel: Option<[f32; 2]>,
}

impl ControlMapping {
    /// The param value for a control value, clamped to -1..1 first.
    #[must_use]
    pub fn value_at(&self, control: f32) -> f32 {
        value_at(self.stops, control)
    }
}

/// The control value in `min..=max` that `stops` land on `value`, checked
/// by mapping it back, so f32 rounding in the inversion is tolerated.
fn reach(stops: [f32; 3], value: f32, (min, max): (f32, f32)) -> Option<f32> {
    let [low, mid, high] = stops;
    if !value.is_finite() {
        return None;
    }
    let candidates = [
        (value == mid).then_some(0.0),
        (high != mid)
            .then(|| (value - mid) / (high - mid))
            .filter(|c| *c >= 0.0),
        (low != mid)
            .then(|| (mid - value) / (low - mid))
            .filter(|c| *c <= 0.0),
    ];
    candidates
        .into_iter()
        .flatten()
        .map(|c| c.clamp(min, max))
        .find(|&c| {
            let back = value_at(stops, c);
            (back - value).abs() <= 1e-5 * back.abs().max(value.abs()).max(1.0)
        })
}

fn usual_travel(name: &str) -> Option<[f32; 2]> {
    Some(control(name)?.travel?.usual)
}

/// Gives each mapping that needs a travel the usual one, but the head's turn
/// and nod what the data says of them.
fn add_travel(payload: &mut serde_json::Value) {
    let head = payload.get("head_gaze").cloned();
    let Some(controls) = payload.get_mut("controls").and_then(|c| c.as_object_mut()) else {
        return;
    };
    for (name, mapping) in controls {
        let (Some(usual), Some(mapping)) = (usual_travel(name), mapping.as_object_mut()) else {
            continue;
        };
        let turned = name
            .strip_prefix("head_")
            .and_then(|axis| {
                serde_json::from_value::<[f32; 2]>(head.as_ref()?.get(axis)?.clone()).ok()
            })
            .map(|ends| ends.map(|end| end * HeadGaze::FULL));
        mapping.insert("travel".into(), serde_json::json!(turned.unwrap_or(usual)));
    }
}

fn value_at([low, mid, high]: [f32; 3], control: f32) -> f32 {
    let t = control.clamp(-1.0, 1.0);
    if t < 0.0 {
        mid + (low - mid) * -t
    } else {
        mid + (high - mid) * t
    }
}

/// A model's control mappings, at most one per control; its marked
/// zones, each a list of nodes; its landmarks, each a vertex slot; and what a
/// gaze counts from.
/// Names are plain strings, so ones from a newer standard survive a round
/// trip.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Humanoid {
    refs: RefTable,
    controls: BTreeMap<String, stored::Mapping>,
    zones: BTreeMap<String, Vec<u32>>,
    landmarks: BTreeMap<String, u32>,
    head_gaze: Option<HeadGaze>,
}

mod stored {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Humanoid {
        pub(crate) controls: BTreeMap<String, Mapping>,
        /// Zone name to indices into the reference table, each a node.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub(crate) zones: BTreeMap<String, Vec<u32>>,
        /// Landmark name to an index into the reference table, a slot.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub(crate) landmarks: BTreeMap<String, u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub(crate) head_gaze: Option<crate::HeadGaze>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Mapping {
        /// An index into the reference table.
        pub(crate) param: u32,
        #[serde(deserialize_with = "stops")]
        pub(crate) stops: [f32; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub(crate) travel: Option<[f32; 2]>,
    }

    /// JSON has no NaN or infinity: `serde_json` writes them as null, which
    /// reads back as NaN so the data still loads.
    fn stops<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; 3], D::Error> {
        let stops = <[Option<f32>; 3]>::deserialize(d)?;
        Ok(stops.map(|s| s.unwrap_or(f32::NAN)))
    }
}

impl Humanoid {
    /// How many controls are mapped.
    #[must_use]
    pub fn len(&self) -> usize {
        self.controls.len()
    }

    /// Whether nothing is mapped or marked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.controls.is_empty()
            && self.zones.is_empty()
            && self.landmarks.is_empty()
            && self.head_gaze.is_none()
    }

    /// Where the head points as it turns, if the eyes hold their aim.
    #[must_use]
    pub const fn head_gaze(&self) -> Option<HeadGaze> {
        self.head_gaze
    }

    /// Says whether the eyes hold their aim as the head turns, by where that
    /// points. One that is not finite is taken as `None`.
    pub fn set_head_gaze(&mut self, gaze: Option<HeadGaze>) {
        self.head_gaze = gaze.filter(HeadGaze::is_finite);
    }

    /// The gaze that looks as far as a 1 of a tracker or of [`Gaze::look`]: 1, or
    /// 30 degrees of [`HeadGaze::FULL`] where the eyes hold their aim.
    #[must_use]
    pub const fn full_look(&self) -> f32 {
        if self.head_gaze.is_some() {
            HeadGaze::LOOK
        } else {
            1.0
        }
    }

    /// Makes the gaze in `tracked` count as this model takes it. A tracker
    /// reads how the eyes lie in the performer's head, so where the model's eyes
    /// hold their aim, the turn of the performer's head adds to it. It counts a
    /// turn of 30 degrees as 1.
    pub fn aim_tracked(&self, tracked: &mut ControlValues) {
        if self.head_gaze.is_some() {
            gaze::add_head(tracked);
        }
    }

    /// The nodes marked as `name`, without any removed and not yet
    /// reconciled. `None` when it is not marked.
    #[must_use]
    pub fn zone(&self, name: &str) -> Option<Vec<NodeId>> {
        let nodes = self.zones.get(name)?;
        Some(self.resolve_nodes(nodes))
    }

    /// Every marked zone by name, in name order.
    pub fn zones(&self) -> impl Iterator<Item = (&str, Vec<NodeId>)> {
        self.zones
            .iter()
            .map(|(name, nodes)| (name.as_str(), self.resolve_nodes(nodes)))
    }

    /// The part and slot landmark `name` is pinned to; `None` when it is
    /// not marked or its slot is removed.
    #[must_use]
    pub fn landmark(&self, name: &str) -> Option<(NodeId, SlotId)> {
        let (part, slot) = self.refs.slot(*self.landmarks.get(name)?)?;
        Some((part.clone(), slot.clone()))
    }

    /// Every landmark by name, in name order, with its slot while it has one.
    pub fn landmarks(&self) -> impl Iterator<Item = (&str, Option<(NodeId, SlotId)>)> {
        self.landmarks.iter().map(|(name, &index)| {
            let slot = self
                .refs
                .slot(index)
                .map(|(part, slot)| (part.clone(), slot.clone()));
            (name.as_str(), slot)
        })
    }

    /// Pins landmark `name` to `slot` on `part`, replacing and returning
    /// what it was. A name outside the standard list is kept; check
    /// reports it.
    pub fn set_landmark(
        &mut self,
        name: impl Into<String>,
        part: NodeId,
        slot: SlotId,
    ) -> Option<(NodeId, SlotId)> {
        let index = self.refs.intern(IdRef::Slot(part, slot));
        let previous = self.landmarks.insert(name.into(), index);
        let out = previous
            .and_then(|i| self.refs.slot(i))
            .map(|(p, s)| (p.clone(), s.clone()));
        self.compact();
        out
    }

    pub fn remove_landmark(&mut self, name: &str) -> Option<Option<(NodeId, SlotId)>> {
        let removed = self.landmarks.remove(name)?;
        let out = self.refs.slot(removed).map(|(p, s)| (p.clone(), s.clone()));
        self.compact();
        Some(out)
    }

    /// Marks `nodes` as zone `name`, replacing and returning what it was.
    /// An empty list removes it. A name outside the standard list is kept;
    /// check reports it.
    pub fn set_zone(
        &mut self,
        name: impl Into<String>,
        nodes: impl IntoIterator<Item = NodeId>,
    ) -> Option<Vec<NodeId>> {
        let mut indices: Vec<u32> = Vec::new();
        for node in nodes {
            let index = self.refs.intern(IdRef::Node(node));
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
        let name = name.into();
        let previous = if indices.is_empty() {
            self.zones.remove(&name)
        } else {
            self.zones.insert(name, indices)
        };
        let out = previous.map(|nodes| self.resolve_nodes(&nodes));
        self.compact();
        out
    }

    pub fn remove_zone(&mut self, name: &str) -> Option<Vec<NodeId>> {
        let removed = self.zones.remove(name)?;
        let out = self.resolve_nodes(&removed);
        self.compact();
        Some(out)
    }

    fn resolve_nodes(&self, nodes: &[u32]) -> Vec<NodeId> {
        nodes
            .iter()
            .filter_map(|&index| self.refs.node(index).cloned())
            .collect()
    }

    /// `None` also while the mapped param is removed and not yet reconciled.
    #[must_use]
    pub fn mapping(&self, control: &str) -> Option<ControlMapping> {
        self.resolve(self.controls.get(control)?)
    }

    /// Every mapping by control name, in name order.
    pub fn mappings(&self) -> impl Iterator<Item = (&str, ControlMapping)> {
        self.controls
            .iter()
            .filter_map(|(name, m)| Some((name.as_str(), self.resolve(m)?)))
    }

    /// The controls mapped onto `param`.
    pub fn controls_for<'a>(&'a self, param: &'a ParamId) -> impl Iterator<Item = &'a str> + 'a {
        self.controls
            .iter()
            .filter(move |(_, m)| self.refs.param(m.param) == Some(param))
            .map(|(name, _)| name.as_str())
    }

    /// The value of `control`, within its range (a standard control's own,
    /// -1..1 for any other name), that poses its mapped param to `value`;
    /// `None` when `control` is unmapped or no value in range reaches it.
    #[must_use]
    pub fn reach(&self, control: &str, value: f32) -> Option<f32> {
        let stops = self.controls.get(control)?.stops;
        let range = crate::control(control).map_or((-1.0, 1.0), |c| (c.min(), c.max()));
        reach(stops, value, range)
    }

    /// How far `value` of `control` moves the model from how it is drawn, in
    /// the unit of the control's [`Travel`]; `None` for a control that is not
    /// mapped or has no travel.
    #[must_use]
    pub fn travel_at(&self, control: &str, value: f32) -> Option<f32> {
        let [low, high] = self.controls.get(control)?.travel?;
        Some(value_at([low, 0.0, high], value))
    }

    /// The value of `control` that moves the model by `travel`, so that one
    /// gesture looks alike on every model. One that goes less far gives its end
    /// of that way.
    #[must_use]
    pub fn value_for(&self, control: &str, travel: f32) -> Option<f32> {
        let [low, high] = self.controls.get(control)?.travel?;
        let share = |end: f32| (end * travel > 0.0).then(|| (travel / end).min(1.0));
        Some(match (share(low), share(high)) {
            (_, Some(share)) => share,
            (Some(share), None) => -share,
            (None, None) => 0.0,
        })
    }

    /// Maps `control`, replacing and returning its previous mapping. A name
    /// outside the standard list is kept; check reports it. Without a finite
    /// travel, a control that needs one takes the [usual](Travel::usual).
    pub fn set(
        &mut self,
        control: impl Into<String>,
        mapping: ControlMapping,
    ) -> Option<ControlMapping> {
        let control = control.into();
        let given = mapping.travel.filter(|t| t.iter().all(|v| v.is_finite()));
        let stored = stored::Mapping {
            param: self.refs.intern(IdRef::Param(mapping.param)),
            stops: mapping.stops,
            travel: match crate::control(&control) {
                Some(standard) => standard.travel.map(|t| given.unwrap_or(t.usual)),
                None => given,
            },
        };
        let previous = self.controls.insert(control, stored);
        let out = previous.and_then(|m| self.resolve(&m));
        self.compact();
        out
    }

    pub fn remove(&mut self, control: &str) -> Option<ControlMapping> {
        let removed = self.controls.remove(control)?;
        let out = self.resolve(&removed);
        self.compact();
        out
    }

    /// Sets each mapped param from its control's value. A control without a
    /// value leaves its param alone, and a param a motion response drives is
    /// skipped, as is a non-finite result. The puppet clamps to the param's range when it evaluates.
    pub fn pose(&self, controls: &ControlValues, puppet: &mut Puppet) {
        for (name, m) in &self.controls {
            let Some(value) = controls.get(name) else {
                continue;
            };
            let Some(param) = self.refs.param(m.param) else {
                continue;
            };
            if puppet.is_driven(param) {
                continue;
            }
            let value = value_at(m.stops, value);
            if value.is_finite() {
                puppet.set_param_value(param, value);
            }
        }
    }

    fn resolve(&self, m: &stored::Mapping) -> Option<ControlMapping> {
        let param = self.refs.param(m.param)?;
        Some(ControlMapping {
            param: param.clone(),
            stops: m.stops,
            travel: m.travel,
        })
    }

    /// Keeps exactly the references some mapping, zone or landmark uses,
    /// in first-use order.
    fn compact(&mut self) {
        self.refs.compact(
            self.controls
                .values_mut()
                .map(|m| &mut m.param)
                .chain(self.zones.values_mut().flatten())
                .chain(self.landmarks.values_mut()),
        );
    }
}

impl catchlight_core::extension::sealed::Sealed for Humanoid {}
impl catchlight_core::extension::Official for Humanoid {}

impl Extension for Humanoid {
    const KEY: &'static str = "catchlight.humanoid";
    /// Version 2 adds zones and landmarks, version 3 where the head points, and
    /// version 4 how far each control moves the model.
    const VERSION: u32 = 4;

    fn migrate(from: u32, mut raw: RawExtension) -> Result<RawExtension, MigrationError> {
        match from {
            // What versions 2 and 3 add reads as none.
            1..=3 => {
                if let Payload::Json(json) = &mut raw.payload {
                    add_travel(json);
                }
                Ok(raw)
            }
            _ => Err(MigrationError::Unknown(from)),
        }
    }

    fn decode(raw: RawExtension) -> Result<Self, DecodeError> {
        let Payload::Json(value) = raw.payload else {
            return Err(DecodeError::new("the payload is bytes, not JSON"));
        };
        let stored: stored::Humanoid = serde_json::from_value(value).map_err(DecodeError::new)?;
        let refs = RefTable::from(raw.refs);
        for (name, m) in &stored.controls {
            if !refs.names_param(m.param) {
                return Err(DecodeError::new(format!(
                    "control {name:?} names reference {}, which is not a param",
                    m.param
                )));
            }
        }
        for (name, m) in &stored.controls {
            if usual_travel(name).is_some() && m.travel.is_none() {
                return Err(DecodeError::new(format!(
                    "control {name:?} must say how far it moves the model"
                )));
            }
        }
        for (name, nodes) in &stored.zones {
            if let Some(index) = nodes.iter().find(|&&index| !refs.names_node(index)) {
                return Err(DecodeError::new(format!(
                    "zone {name:?} names reference {index}, which is not a node"
                )));
            }
        }
        for (name, &index) in &stored.landmarks {
            if !refs.names_slot(index) {
                return Err(DecodeError::new(format!(
                    "landmark {name:?} names reference {index}, which is not a vertex slot"
                )));
            }
        }
        Ok(Self {
            refs,
            controls: stored.controls,
            zones: stored.zones,
            landmarks: stored.landmarks,
            head_gaze: stored.head_gaze,
        })
    }

    fn encode(&self) -> RawExtension {
        let stored = stored::Humanoid {
            controls: self.controls.clone(),
            zones: self.zones.clone(),
            landmarks: self.landmarks.clone(),
            head_gaze: self.head_gaze,
        };
        RawExtension {
            version: Self::VERSION,
            refs: self.refs.to_vec(),
            // Every field is a string, an integer or a float.
            payload: Payload::Json(serde_json::to_value(stored).unwrap_or_default()),
        }
    }

    fn refs(&self) -> &[IdRef] {
        &self.refs
    }

    fn refs_mut(&mut self) -> &mut [IdRef] {
        &mut self.refs
    }

    fn check(&self, model: &Model) -> Vec<Warning> {
        let mut out = Vec::new();
        for (name, m) in &self.controls {
            let Some(r) = self.refs.get(m.param) else {
                continue;
            };
            if control(name).is_none() {
                out.push(Warning::new(
                    codes::NONSTANDARD_CONTROL,
                    format!("{name:?} is not a standard humanoid control"),
                ));
            }
            if m.stops.iter().any(|s| !s.is_finite()) {
                out.push(
                    Warning::new(
                        codes::NON_FINITE_STOP,
                        format!("control {name:?} maps onto {r} with a stop that is not finite"),
                    )
                    .with_subjects(vec![r.clone()]),
                );
            }
            if let IdRef::Param(param) = r
                && model.response_owner(param).is_some()
            {
                out.push(
                    Warning::new(
                        codes::DRIVEN_PARAM,
                        format!(
                            "control {name:?} maps onto {r}, which a motion response \
                                 drives, so the control never moves it"
                        ),
                    )
                    .with_subjects(vec![r.clone()]),
                );
            }
        }
        for name in self.zones.keys() {
            if Zone::named(name).is_none() && !is_custom_key(name) {
                out.push(Warning::new(
                    codes::NONSTANDARD_ZONE,
                    format!(
                        "{name:?} is neither a standard humanoid zone nor a custom \
                         one, whose key has a dot"
                    ),
                ));
            }
        }
        for (name, &index) in &self.landmarks {
            if Landmark::named(name).is_none() && !is_custom_key(name) {
                out.push(Warning::new(
                    codes::NONSTANDARD_LANDMARK,
                    format!(
                        "{name:?} is neither a standard humanoid landmark nor a custom \
                         one, whose key has a dot"
                    ),
                ));
            }
            if let (Some((part, slot)), Some(r)) = (self.refs.slot(index), self.refs.get(index))
                && model.slot(part, slot).is_some_and(|s| s.vertex().is_none())
            {
                out.push(
                    Warning::new(
                        codes::UNFILLED_LANDMARK,
                        format!(
                            "landmark {name:?} is pinned to {r}, which no vertex fills, \
                             so it is nowhere until the slot is filled again"
                        ),
                    )
                    .with_subjects(vec![r.clone()]),
                );
            }
        }
        for (index, r) in self.refs.iter().enumerate() {
            let IdRef::Param(_) = r else { continue };
            let names: Vec<&str> = self
                .controls
                .iter()
                .filter(|(_, m)| m.param as usize == index)
                .map(|(name, _)| name.as_str())
                .collect();
            if names.len() > 1 {
                out.push(
                    Warning::new(
                        codes::SHARED_PARAM,
                        format!(
                            "controls {} all map onto {r}, so only one of them takes effect",
                            names.join(", ")
                        ),
                    )
                    .with_subjects(vec![r.clone()]),
                );
            }
        }
        out
    }

    fn reconcile(&mut self, _model: &Model) {
        let refs = &self.refs;
        self.controls
            .retain(|_, m| refs.get(m.param).is_some_and(|r| !r.is_removed()));
        for nodes in self.zones.values_mut() {
            nodes.retain(|&index| refs.get(index).is_some_and(|r| !r.is_removed()));
        }
        self.zones.retain(|_, nodes| !nodes.is_empty());
        self.landmarks
            .retain(|_, index| refs.get(*index).is_some_and(|r| !r.is_removed()));
        self.compact();
    }
}
