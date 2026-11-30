use crate::facepaint::one_colour;
use crate::grid::Rgba8;

pub const BLUSH_DEEP: &str = "blush-deep";
pub const REST_BLUSH: f64 = 0.2;

#[must_use]
pub fn rest_blush(tag: &str, image: &Rgba8, paint: f64) -> f64 {
    if tag.starts_with(BLUSH_DEEP) {
        0.0
    } else if one_colour(image) {
        paint
    } else {
        1.0
    }
}
