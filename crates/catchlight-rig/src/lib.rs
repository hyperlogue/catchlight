#![doc = include_str!("../README.md")]

mod error;
pub mod figure;
pub mod grid;
pub mod layers;
pub mod ops;
pub mod paint;
mod psd;
mod repair;
mod see_through;
pub mod tags;

pub use error::{Result, RigError};
pub use repair::repair;
pub use see_through::{Export, SeeThrough};
