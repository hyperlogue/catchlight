pub mod arm_front;
mod body;
pub mod build;
pub mod cloth;
mod collar;
pub mod compact;
mod ear;
pub mod ear_pieces;
pub mod expr;
pub mod expression_art;
pub mod expression_guides;
mod eyelid;
pub mod fields;
#[cfg(test)]
pub mod fixture;
#[expect(clippy::redundant_pub_crate, reason = "until the new head turn")]
pub mod frame;
mod gaze_rotation;
pub mod hair;
mod hair_backing;
pub mod hair_depth;
pub mod hair_sway;
#[cfg_attr(
    test,
    expect(clippy::redundant_pub_crate, reason = "until the new head turn")
)]
pub mod head_fit;
#[cfg_attr(not(test), expect(dead_code, reason = "until the new head turn"))]
pub mod head_track;
pub mod jaw_shadow;
#[expect(clippy::redundant_pub_crate, reason = "until the new head turn")]
pub mod layers;
mod legs;
pub mod limbs;
pub mod material;
mod meshing;
mod mouth;
mod mouth_art;
mod mouth_contact;
mod mouth_draw;
pub mod mouth_follow;
mod mouth_ribbon;
mod neck;
pub mod parts;
mod pitch;
pub mod posture;
mod sampling;
mod scalp;
mod seam;
pub mod speech;
pub mod thin;
pub mod tree;
pub mod whole_limb;
