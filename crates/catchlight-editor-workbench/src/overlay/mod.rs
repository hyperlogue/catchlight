//! What a renderer draws each frame besides the model.

mod layout;
mod primitives;

pub use layout::overlay;
pub use primitives::{Backdrop, Background, Color, Content, Look, OverlayStyle, Primitive, Stroke};
