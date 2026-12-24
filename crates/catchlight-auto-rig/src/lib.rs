#![doc = include_str!("../README.md")]

pub mod clm;
mod drawn_mouth;
mod error;
pub mod expressions;
mod eye_pieces;
mod eyesheet;
pub mod face_landmarks;
mod facepaint;
pub mod figure;
pub mod finish;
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
mod notes;
pub mod ops;
pub mod paint;
pub mod parts;
mod pictures;
mod pipeline;
pub use pictures::ExpressionPictures;
pub use rig::expression_guides::MouthName;
mod repair;
pub mod restholes;
pub mod rig;
pub mod rigmeasure;
mod spill;
mod standard;
mod step;
pub mod tags;
mod tuning;

pub use error::{Result, RigError, ServiceFailure};
pub use expressions::{ArtRequest, Drawing};
pub use headgraph::Pose;
pub use notes::notes;
pub use pipeline::{Character, ExpressionArt};
pub use repair::{Clothing, Options, repair, with_clothing};
pub use rig::build::Rig;
pub use rig::fields::{Override, Tuning, TuningKey};
pub use rig::hair::Strand;
pub use rig::head_fit::{HeadFit, ViewPose};
pub use step::Step;

struct Timings(Option<std::time::Instant>);

impl Timings {
    fn start() -> Self {
        Self(std::env::var_os("CATCHLIGHT_RIG_TIMINGS").map(|_| std::time::Instant::now()))
    }

    fn stage(&mut self, name: &str) {
        if let Some(start) = &mut self.0 {
            eprintln!("rig {name}: {:.3}s", start.elapsed().as_secs_f64());
            *start = std::time::Instant::now();
        }
    }
}
