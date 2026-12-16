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
mod layer_stack;
pub mod layers;
mod lidcrease;
mod mouthsheet;
pub mod ops;
pub mod paint;
mod pictures;
mod pipeline;
pub use pictures::ExpressionPictures;
pub use rig::expression_guides::MouthName;
mod repair;
pub mod restholes;
pub mod rig;
pub mod rigmeasure;
mod standard;
pub mod tags;
mod tuning;

pub use error::{Result, RigError, ServiceFailure};
pub use expressions::{ArtRequest, Drawing};
pub use headgraph::Placement;
pub use pipeline::{Character, ExpressionArt, HeadFit};
pub use repair::{Clothing, Options, repair, with_clothing};
pub use rig::fields::{Override, Tuning, TuningKey};
