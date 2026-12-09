//! The jobs the binary does without a window: they touch neither gpui nor
//! the GPU, so they run on a machine with no display.

pub mod config;
pub mod gc;
pub mod rig;
pub mod split;

const NAME: &str = "catchlight-editor";
