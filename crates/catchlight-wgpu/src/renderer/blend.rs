//! Blend modes as the GPU knows them.

use catchlight_core::BlendMode;
use wgpu::{BlendComponent, BlendFactor as F, BlendOperation as Op, BlendState};

/// Color textures are premultiplied, so a source factor of One is the whole
/// source.
///
/// Modes that scale the source by the destination scale alpha as well: OVER
/// would write alpha where the color is 0, an opaque black halo in a
/// transparent composite slot.
pub(super) const fn blend_state(mode: BlendMode) -> BlendState {
    const fn factors(src_factor: F, dst_factor: F, operation: Op) -> BlendComponent {
        BlendComponent {
            src_factor,
            dst_factor,
            operation,
        }
    }
    const fn both(component: BlendComponent) -> BlendState {
        BlendState {
            color: component,
            alpha: component,
        }
    }
    const OVER: BlendComponent = BlendComponent::OVER;
    match mode {
        BlendMode::Normal => both(OVER),
        BlendMode::Multiply => both(factors(F::Dst, F::OneMinusSrcAlpha, Op::Add)),
        BlendMode::Screen | BlendMode::LinearDodge => BlendState {
            color: factors(F::One, F::OneMinusSrc, Op::Add),
            alpha: OVER,
        },
        BlendMode::ClipToLower => both(factors(F::DstAlpha, F::OneMinusSrcAlpha, Op::Add)),
        BlendMode::SliceFromLower => both(factors(F::Zero, F::OneMinusSrcAlpha, Op::Add)),
        BlendMode::ColorDodge => both(factors(F::Dst, F::One, Op::Add)),
        BlendMode::Add => both(factors(F::One, F::One, Op::Add)),
        BlendMode::Subtract => both(factors(F::One, F::One, Op::ReverseSubtract)),
        BlendMode::Darken => both(factors(F::One, F::One, Op::Min)),
        BlendMode::Lighten => both(factors(F::One, F::One, Op::Max)),
        BlendMode::Inverse => both(factors(F::OneMinusDst, F::OneMinusSrcAlpha, Op::Add)),
        // The shader blends, against a copy of what is behind.
        BlendMode::Overlay | BlendMode::ColorBurn | BlendMode::LinearBurn => BlendState::REPLACE,
    }
}

/// Whether the blend's math reads the destination color, which no
/// fixed-function state can express.
pub(super) const fn reads_behind(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Overlay | BlendMode::ColorBurn | BlendMode::LinearBurn
    )
}

/// Premultiplied OVER is associative, so a composite whose children all blend
/// OVER can draw them straight to its parent.
pub(super) fn renders_as_over(mode: BlendMode) -> bool {
    blend_state(mode) == blend_state(BlendMode::Normal)
}

/// Whether a transparent source leaves the destination as it is, so that only
/// what a drawable covers needs drawing. Darken takes the least of the two.
pub(super) const fn keeps_what_it_misses(mode: BlendMode) -> bool {
    !matches!(mode, BlendMode::Darken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factor(f: F, s: [f32; 4], d: [f32; 4], channel: usize) -> f32 {
        match f {
            F::Zero => 0.0,
            F::One => 1.0,
            F::Src => s[channel],
            F::OneMinusSrc => 1.0 - s[channel],
            F::SrcAlpha => s[3],
            F::OneMinusSrcAlpha => 1.0 - s[3],
            F::Dst => d[channel],
            F::OneMinusDst => 1.0 - d[channel],
            F::DstAlpha => d[3],
            F::OneMinusDstAlpha => 1.0 - d[3],
            other => panic!("unhandled blend factor {other:?}"),
        }
    }

    fn blend(mode: BlendMode, s: [f32; 4], d: [f32; 4]) -> [f32; 4] {
        let state = blend_state(mode);
        std::array::from_fn(|channel| {
            let component = if channel < 3 {
                state.color
            } else {
                state.alpha
            };
            let source = factor(component.src_factor, s, d, channel) * s[channel];
            let behind = factor(component.dst_factor, s, d, channel) * d[channel];
            match component.operation {
                Op::Add => source + behind,
                Op::Subtract => source - behind,
                Op::ReverseSubtract => behind - source,
                // Hardware ignores the factors here; every such mode has One.
                Op::Min => source.min(behind),
                Op::Max => source.max(behind),
            }
        })
    }

    fn fixed() -> impl Iterator<Item = BlendMode> {
        BlendMode::ALL
            .iter()
            .copied()
            .filter(|&mode| !reads_behind(mode))
    }

    #[test]
    fn only_darken_marks_what_a_transparent_source_covers() {
        let behind = [0.3, 0.6, 0.9, 0.5];
        for mode in fixed() {
            let kept = blend(mode, [0.0; 4], behind)
                .iter()
                .zip(behind)
                .all(|(a, b)| (a - b).abs() < 1e-6);
            assert_eq!(kept, keeps_what_it_misses(mode), "{mode:?}");
        }
    }

    /// A blend-table edit that made a mode look like OVER would make
    /// flattening silently wrong.
    #[test]
    fn only_normal_renders_as_over() {
        for &mode in BlendMode::ALL {
            assert_eq!(renders_as_over(mode), mode == BlendMode::Normal, "{mode:?}");
        }
    }

    /// An opaque source over nothing must not leave alpha without color: a
    /// transparent composite slot would show it as black.
    #[test]
    fn modes_scaled_by_the_destination_leave_an_empty_slot_empty() {
        for mode in [
            BlendMode::Multiply,
            BlendMode::ColorDodge,
            BlendMode::ClipToLower,
            BlendMode::SliceFromLower,
        ] {
            assert_eq!(blend(mode, [1.0; 4], [0.0; 4]), [0.0; 4], "{mode:?}");
        }
    }

    #[test]
    fn compared_and_summed_modes_use_the_whole_source() {
        for mode in [
            BlendMode::Add,
            BlendMode::Subtract,
            BlendMode::Darken,
            BlendMode::Lighten,
        ] {
            let state = blend_state(mode);
            for component in [state.color, state.alpha] {
                assert_eq!(component.src_factor, F::One, "{mode:?}");
                assert_eq!(component.dst_factor, F::One, "{mode:?}");
            }
        }
    }
}
