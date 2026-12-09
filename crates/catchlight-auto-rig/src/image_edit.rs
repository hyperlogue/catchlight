#[cfg(all(feature = "gemini", not(target_arch = "wasm32")))]
mod gemini;
#[cfg(all(feature = "gpt", not(target_arch = "wasm32")))]
mod gpt;
#[cfg(all(any(feature = "gpt", feature = "gemini"), not(target_arch = "wasm32")))]
mod service;

#[cfg(all(feature = "gemini", not(target_arch = "wasm32")))]
pub use gemini::GeminiEditor;
#[cfg(all(feature = "gpt", not(target_arch = "wasm32")))]
pub use gpt::GptEditor;

use crate::error::Result;
use crate::grid::{Rgb8, Rgba8};

pub const DEFAULT_MODEL: &str = "gpt-image-2.6-sunburst";
pub const GEMINI_DEFAULT_MODEL: &str = "gemini-nano-banana-3";

const MAX_EDGE: f64 = 3840.0;
const BUDGET: f64 = 3840.0 * 2160.0;
const MIN_BUDGET: f64 = 655_360.0;
const MAX_ASPECT: f64 = 3.0;

pub trait ImageEditor: std::fmt::Debug {
    fn edit(&self, reference: &Rgb8, prompt: &str, size: (usize, usize)) -> Result<Rgb8>;
}

/// An image model that takes a picture apart into registered layers.
pub trait LayerSplitter: std::fmt::Debug {
    /// The layers `prompt` asks for of `pictures[0]`, in the order it lists
    /// them; later pictures are references in the same framing. `size` is
    /// the width and height the pictures are sent at. The layers all have
    /// one shape, as large as the model drew them, and cover what was sent.
    fn layers(&self, pictures: &[&Rgb8], prompt: &str, size: (usize, usize)) -> Result<Vec<Rgba8>>;
}

#[must_use]
pub fn legal_size(w: f64, h: f64) -> (usize, usize) {
    let (w, h) = (w.max(h / MAX_ASPECT), h.max(w / MAX_ASPECT));
    let s = (MAX_EDGE / w.max(h)).min(1.0);
    let (w, h) = (w * s, h * s);
    let s = (BUDGET / (w * h)).sqrt().min(1.0);
    let step = |v: f64| ((v / 16.0).floor() * 16.0).max(16.0);
    let (w, h) = (step(w * s), step(h * s));
    let (w, h) = (w.min(h * MAX_ASPECT), h.min(w * MAX_ASPECT));
    if w * h >= MIN_BUDGET {
        return (w as usize, h as usize);
    }
    let scale = (MIN_BUDGET / (w * h)).sqrt();
    let grow = |v: f64| (v * scale / 16.0).ceil() as usize * 16;
    (grow(w), grow(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_ones_the_service_takes() {
        for ((w, h), wanted) in [
            ((1232.0, 816.5), (1232, 816)),
            ((5000.0, 5000.0), (2880, 2880)),
            ((9000.0, 1000.0), (3840, 1280)),
            ((100.0, 1000.0), (480, 1408)),
            ((20.0, 20.0), (816, 816)),
        ] {
            assert_eq!(legal_size(w, h), wanted, "{w} {h}");
        }
    }
}
