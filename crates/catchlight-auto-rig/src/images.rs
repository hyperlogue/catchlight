//! What splitting a drawing into layers shares with the rig: images read,
//! written and resampled, and the numeric helpers that go with them.

pub use crate::ops::color::{linear, srgb};
pub use crate::ops::label::{Labels, label};
pub use crate::ops::math::{convolve_valid, interp, median};
pub use crate::ops::par::map as par_map;
pub use crate::ops::pil::{
    Filter, alpha_composite, decode_rgba, encode_png, encode_rgb_png, on_white, resize, shape,
    thumbnail, thumbnail_size,
};
pub use crate::ops::sample::nearest;

use crate::error::Result;
use crate::expressions::{self, decode, small_enough};
use crate::grid::{Grid, Real, Rgb8, Rgba8};
use crate::ops::resample;

/// The picture in a PNG or JPEG that errors call `name`. One too large to rig
/// is refused before it is decoded.
pub fn read(bytes: &[u8], name: &str) -> Result<Rgba8> {
    decode(bytes, name, small_enough, decode_rgba)
}

/// [`read`], laid on white.
pub fn read_on_white(bytes: &[u8], name: &str) -> Result<Rgb8> {
    decode(bytes, name, small_enough, expressions::on_white)
}

/// `grid` blurred by a Gaussian of `sigma` cells. Past its edges it is mirrored.
#[must_use]
pub fn gaussian<T: Real>(grid: &Grid<T>, sigma: f64) -> Grid<T> {
    let soft = resample::gaussian(&grid.map(|v| v.to_f64() as f32), sigma);
    soft.map(|&v| T::from_f64(f64::from(v)))
}
