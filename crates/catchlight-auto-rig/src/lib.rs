#![doc = include_str!("../README.md")]

mod clm;
mod drawn_mouth;
mod error;
mod expressions;
mod eye_pieces;
mod eyesheet;
pub mod face_landmarks;
mod facepaint;
mod figure;
pub mod finish;
mod fringe;
pub mod garmentshadow;
pub mod grid;
mod headgraph;
pub mod image_edit;
pub mod images;
mod lashsplit;
mod layer_stack;
pub mod layers;
mod lidcrease;
mod mouthsheet;
mod notes;
mod ops;
mod paint;
mod parts;
mod pictures;
mod pipeline;
mod repair;
mod restholes;
mod rig;
mod rigmeasure;
mod spill;
mod standard;
mod step;
pub mod tags;
mod tuning;

pub use error::{Result, RigError, ServiceFailure};
pub use expressions::{ArtRequest, Drawing};
pub use headgraph::Pose;
pub use notes::notes;
pub use pictures::ExpressionPictures;
pub use pipeline::{Character, ExpressionArt};
pub use repair::{Clothing, Options, repair, with_clothing};
pub use rig::build::Rig;
pub use rig::expression_guides::{ExpressionGuides, MouthName};
pub use rig::fields::{Override, Tuning, TuningKey};
pub use rig::frame::{Anchors, Eye, Outline, Roll};
pub use rig::hair::Strand;
pub use rig::head_fit::{HeadFit, ViewPose};
pub use rig::layers::{Layer, Rect, Stack};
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
