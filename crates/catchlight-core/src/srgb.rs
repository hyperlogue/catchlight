//! The sRGB curve, between stored bytes and linear light.

use std::sync::LazyLock;

fn to_linear(s: f32) -> f32 {
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// The linear light of each byte.
///
/// Hoist this and [`encoder`] out of per-texel loops: getting at them costs
/// several times what using them does.
pub fn decode_table() -> &'static [f32; 256] {
    static TABLE: LazyLock<[f32; 256]> =
        LazyLock::new(|| std::array::from_fn(|byte| to_linear(byte as f32 / 255.0)));
    &TABLE
}

/// Finer than the curve ever steps from byte to byte, so that at most one
/// byte ends within a step.
const STEPS: usize = 4096;

pub struct Encoder {
    /// The byte each step begins in.
    bytes: [u8; STEPS + 1],
    /// Where each byte ends and the next begins.
    ends: [f32; 256],
}

pub fn encoder() -> &'static Encoder {
    static ENCODER: LazyLock<Encoder> = LazyLock::new(|| {
        let mut ends = std::array::from_fn(|byte| to_linear((byte as f32 + 0.5) / 255.0));
        ends[255] = f32::INFINITY;
        let mut byte = 0;
        let bytes = std::array::from_fn(|step| {
            let start = step as f32 / STEPS as f32;
            while start >= ends[usize::from(byte)] {
                byte += 1;
            }
            byte
        });
        Encoder { bytes, ends }
    });
    &ENCODER
}

impl Encoder {
    /// The nearest byte, on the curve.
    #[inline]
    pub fn encode(&self, linear: f32) -> u8 {
        let linear = linear.clamp(0.0, 1.0);
        let byte = self.bytes[(linear * STEPS as f32) as usize];
        byte + u8::from(linear >= self.ends[usize::from(byte)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_rounds_the_curve_to_the_nearest_byte() {
        let encoder = encoder();
        for i in 0..=1_000_000 {
            let linear = i as f32 / 1e6;
            let s = if linear <= 0.003_130_8 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            let error = f32::from(encoder.encode(linear)) - s * 255.0;
            assert!(error.abs() < 0.5001, "{linear}: {error}");
        }
        assert_eq!(encoder.encode(-1.0), 0);
        assert_eq!(encoder.encode(f32::NAN), 0);
        assert_eq!(encoder.encode(2.0), 255);
    }

    #[test]
    fn every_byte_survives_the_round_trip() {
        for byte in 0..=255 {
            let linear = decode_table()[usize::from(byte)];
            assert_eq!(encoder().encode(linear), byte);
        }
    }
}
