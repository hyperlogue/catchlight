//! The numbers the checks judge by. Lengths are in thousandths of the
//! character's height, about a pixel when a person sees the whole
//! character on screen; areas are in squares of those.
//!
//! The levels were calibrated on the AI bench's reviewed rounds, so that no
//! round its reviewers called clean fails.

macro_rules! tuning {
    ($($(#[doc = $doc:literal])* $field:ident: $default:expr,)*) => {
        /// What the checks pass, warn about and fail.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Tuning {
            $($(#[doc = $doc])* pub $field: f32,)*
        }

        impl Default for Tuning {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }
    };
}

tuning! {
    /// Percent of the character's pixels that differ from the drawing
    /// after a 1 px allowance, above which the rest pose warns: the bench
    /// rubric's top band.
    rest_warn: 1.0,
    /// Above this the rest pose fails, as does a part differing over this
    /// much alone: the rubric's lowest passing band.
    rest_fail: 8.0,
    /// The same over the face alone, and over each of its eyes, brows and
    /// mouth: a feature drawn again differs over much of its own pixels
    /// while it is a small share of the whole body's. Thin lines make up
    /// most of the eyes and brows, so faithful faces differ too. On the
    /// bench's 37 reviewed rounds, above 8.5 % held 11 of the 21 faces
    /// marked down for a feature off the drawing and 3 of the other 16.
    /// An accepted face reached 19 %, above both rest poses scored
    /// lowest, so none fails short of far more.
    face_warn: 8.5,
    face_fail: 30.0,

    /// A gap or tear smaller than this is not told.
    seam_least_area: 5.0,
    /// A crack open to the outside shorter than this is the point of a vee
    /// between two parts swinging apart, not a tear.
    seam_least_length: 6.0,
    /// A seam fails from this area and this width, where it is at least
    /// as long as it is wide; a rounder hole between two parts is a limb
    /// moving off another, and warns.
    seam_fail_area: 10.0,
    seam_fail_width: 1.0,
    /// A tear between two parts a motion response moves, as between layers
    /// of hair, warns from this area and this length and never fails. Any
    /// other seam beside such a part is not told: locks parting from what
    /// they lay on, and from each other, is their motion.
    free_least_area: 4.0,
    free_least_length: 10.0,
    /// A piece cut off smaller than this is not told; from the next, it
    /// fails.
    piece_least_area: 4.0,
    piece_fail_area: 25.0,
    /// What the rest pose shows is told again where it is this many times
    /// as big.
    seam_grown: 2.0,
    /// Frames a second of a clip that seams are looked for in: one open
    /// for a single frame at 60 a second goes unseen.
    seam_rate: 30.0,
    /// Of those, a frame is looked at only where some part moved this far
    /// since the last one looked at.
    seam_moved: 1.0,

    /// A change of direction this sharp in a frame shakes, for this many
    /// frames in a row and each at least this share of the one before or
    /// after it, whichever is sharper: a clip that throws a part over turns
    /// it hard twice, with a ripple between. Shaking this far fails.
    shake: 0.4,
    shake_frames: 3.0,
    shake_even: 0.25,
    shake_fail: 1.0,
    /// A part moving this far in one frame, and this many times as far as
    /// in the frames around it, jumps; this far fails.
    jump: 15.0,
    jump_ratio: 6.0,
    jump_fail: 40.0,
    /// Moving this far over a quarter second is not settled.
    moving: 1.0,
    /// A part still moving when the held frames end fails where a point of
    /// it moves this fast over the last second, in lengths a second; a
    /// slower sway warns.
    sway_fail: 20.0,
    /// Seconds after a clip ends that a part may take to settle before it
    /// warns.
    settle_warn: 2.5,
}
