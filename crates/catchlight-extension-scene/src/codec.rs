use super::*;
use catchlight_core::{
    Model,
    extension::{DecodeError, Extension, IdRef, Payload, RawExtension, RefTable, Warning},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    refs: RefTable,
    data: Layout<u32>,
}

impl Scene {
    pub fn new(model: &Model, layout: Layout) -> Result<Self> {
        layout.validate(model)?;
        let mut refs = RefTable::default();
        let data = map(layout, |node| Some(refs.intern(IdRef::Node(node))));
        Ok(Self { refs, data })
    }

    #[must_use]
    pub fn layout(&self) -> Layout {
        map(self.data.clone(), |i| self.refs.node(i).cloned())
    }

    pub fn resolve(&self, model: &Model) -> Result<Plan> {
        self.layout().resolve(model)
    }
}

impl catchlight_core::extension::sealed::Sealed for Scene {}
impl catchlight_core::extension::Official for Scene {}

impl Extension for Scene {
    const KEY: &'static str = "catchlight.scene";
    const VERSION: u32 = 1;
    fn decode(raw: RawExtension) -> std::result::Result<Self, DecodeError> {
        let Payload::Json(payload) = raw.payload else {
            return Err(DecodeError::new("expected scene JSON"));
        };
        let data: Layout<u32> = serde_json::from_value(payload).map_err(DecodeError::new)?;
        let refs = RefTable::from(raw.refs);
        let mut bad = None;
        map(data.clone(), |i| {
            if !refs.names_node(i) {
                bad = Some(i);
            }
            Some(i)
        });
        if let Some(i) = bad {
            return Err(DecodeError::new(format!(
                "scene reference {i} does not name a node"
            )));
        }
        Ok(Self { data, refs })
    }
    fn encode(&self) -> RawExtension {
        RawExtension {
            version: Self::VERSION,
            refs: self.refs.to_vec(),
            payload: Payload::Json(serde_json::to_value(&self.data).unwrap_or_default()),
        }
    }
    fn refs(&self) -> &[IdRef] {
        &self.refs
    }
    fn refs_mut(&mut self) -> &mut [IdRef] {
        &mut self.refs
    }
    fn reconcile(&mut self, _: &Model) {
        let layout = self.layout();
        self.refs = RefTable::default();
        self.data = map(layout, |id| Some(self.refs.intern(IdRef::Node(id))));
    }
    fn check(&self, model: &Model) -> Vec<Warning> {
        let messages = match self.resolve(model) {
            Ok(mut plan) => {
                for (slot, t) in plan.mismatched_slots(model) {
                    plan.warnings.push(format!(
                        "Cast slot {slot} differs from its embedded occupant at {} with height {}",
                        t.position, t.height
                    ));
                }
                plan.warnings
            }
            Err(e) => vec![e.0],
        };
        messages
            .into_iter()
            .map(|s| Warning::new("catchlight.scene/layout", s))
            .collect()
    }
}

// The only translation between author-facing node IDs and maintained indices.
// A removed occupant takes its own bindings with it, leaving the slot usable.
fn map<A, B>(from: Layout<A>, mut node: impl FnMut(A) -> Option<B>) -> Layout<B> {
    let mut planes = Vec::new();
    for plane in from.planes {
        let mut layers = Vec::new();
        for layer in plane.layers {
            let mut items = Vec::new();
            for item in layer.items {
                items.push(match item {
                    Item::Local {
                        id,
                        nodes,
                        blend_mode,
                    } => Item::Local {
                        id,
                        nodes: nodes.into_iter().filter_map(&mut node).collect(),
                        blend_mode,
                    },
                    Item::Remainder {
                        id,
                        remainder,
                        blend_mode,
                    } => Item::Remainder {
                        id,
                        remainder,
                        blend_mode,
                    },
                    Item::Slot { id, cast_slot } => {
                        let CastSlot {
                            name,
                            position,
                            height,
                            anchor,
                            flip_x,
                            default_bindings,
                            default_occupant,
                        } = *cast_slot;
                        let default_occupant = default_occupant.and_then(|occupant| {
                            let root = node(occupant.node)?;
                            let bindings = occupant
                                .bindings
                                .into_iter()
                                .filter_map(|b| match b {
                                    Binding::Node { node: n, layer } => Some(Binding::Node {
                                        node: node(n)?,
                                        layer,
                                    }),
                                    Binding::Zone { zone, layer } => {
                                        Some(Binding::Zone { zone, layer })
                                    }
                                })
                                .collect();
                            Some(Occupant {
                                node: root,
                                bindings,
                            })
                        });
                        Item::Slot {
                            id,
                            cast_slot: Box::new(CastSlot {
                                name,
                                position,
                                height,
                                anchor,
                                flip_x,
                                default_bindings,
                                default_occupant,
                            }),
                        }
                    }
                });
            }
            layers.push(Layer {
                id: layer.id,
                name: layer.name,
                items,
            });
        }
        planes.push(Plane {
            id: plane.id,
            depth: plane.depth,
            parallax_depth: plane.parallax_depth,
            blur_scale: plane.blur_scale,
            layers,
        });
    }
    Layout {
        reference_height: from.reference_height,
        planes,
    }
}
