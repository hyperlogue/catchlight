#![doc = include_str!("../README.md")]

mod error;
mod facepaint;
pub mod figure;
mod fringe;
pub mod grid;
pub mod layers;
pub mod ops;
pub mod paint;
mod psd;
mod repair;
mod rig;
mod see_through;
pub mod tags;

pub use error::{Result, RigError};
pub use repair::repair;
pub use see_through::{Export, SeeThrough};
