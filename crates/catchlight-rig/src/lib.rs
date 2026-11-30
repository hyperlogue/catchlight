#![doc = include_str!("../README.md")]

pub mod clm;
mod error;
mod facepaint;
pub mod figure;
mod fringe;
pub mod garmentshadow;
pub mod grid;
mod lashsplit;
pub mod layers;
mod lidcrease;
pub mod ops;
pub mod paint;
mod psd;
mod repair;
pub mod restholes;
pub mod rig;
mod see_through;
pub mod tags;

pub use error::{Result, RigError};
pub use repair::repair;
pub use see_through::{Export, SeeThrough};
