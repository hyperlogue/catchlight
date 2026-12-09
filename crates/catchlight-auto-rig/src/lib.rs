#![doc = include_str!("../README.md")]

pub mod clm;
mod error;
pub mod expressions;
mod eyesheet;
pub mod face_landmarks;
mod facepaint;
pub mod figure;
mod fringe;
pub mod garmentshadow;
pub mod grid;
mod headgraph;
pub mod image_edit;
mod lashsplit;
pub mod layers;
mod lidcrease;
mod mouthsheet;
pub mod ops;
pub mod paint;
mod pipeline;
mod psd;
mod repair;
pub mod restholes;
pub mod rig;
pub mod rigmeasure;
pub mod see_through;
pub mod split;
mod standard;
pub mod tags;

pub use error::{Result, RigError, ServiceFailure};
pub use expressions::{ArtRequest, Drawing};
pub use pipeline::{Character, ExpressionArt, build_model};
pub use repair::{Options, repair};
pub use rig::fields::{Override, Tuning, TuningKey};
pub use rig::head_fit::HeadFit;
pub use see_through::{Export, SeeThrough};
