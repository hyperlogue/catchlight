//! The maintained catchlight.scene extension. A scene assigns existing artwork
//! to depth planes. Each occupant can contribute to several layers of one plane.

mod bindings;
mod codec;
mod layout;
mod optics;
mod placement;

pub use bindings::{Binding, Routes, ZoneBinding};
pub use codec::Scene;
pub use layout::{CastSlot, Item, Layer, Layout, Occupant, Plan, Plane, Route};
pub use optics::{Camera, Effects};
pub use placement::{
    Anchor, CameraMove, Cast, CastMember, Placement, Recipe, ResolvedPlacement, Shot, Transform,
    character_bounds,
};

use catchlight_core::NodeId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

type Result<T> = std::result::Result<T, Error>;

const fn one() -> f32 {
    1.0
}
fn normal(mode: &catchlight_core::BlendMode) -> bool {
    *mode == catchlight_core::BlendMode::Normal
}
fn check_id(kind: &str, id: &str) -> Result<()> {
    catchlight_core::id::validate_id(id).map_err(|e| Error(format!("invalid {kind} {id:?}: {e}")))
}
