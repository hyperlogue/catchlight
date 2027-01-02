//! Loads, poses and draws a model in a browser, exported as
//! `@catchlight/player/wasm`. The editor's module links this crate, so it
//! exports the same classes over the model being edited.

pub use catchlight_player::{HeardVoice, LiveInputValues, ParamInfo, Playback, Playing};

#[cfg(target_arch = "wasm32")]
mod gpu;
#[cfg(target_arch = "wasm32")]
pub use gpu::Gpu;

#[cfg(target_arch = "wasm32")]
mod hit;
#[cfg(target_arch = "wasm32")]
pub use hit::HitTester;

#[cfg(target_arch = "wasm32")]
mod player;
#[cfg(target_arch = "wasm32")]
pub use player::{CastPlayer, Drawn, Player, Scene, SharedScene};

#[cfg(target_arch = "wasm32")]
mod textures;
#[cfg(target_arch = "wasm32")]
pub use textures::{places, prepare_texture};

#[cfg(target_arch = "wasm32")]
mod viewport;
#[cfg(target_arch = "wasm32")]
pub use viewport::Viewport;
