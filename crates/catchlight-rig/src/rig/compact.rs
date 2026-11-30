use catchlight_core::InterpolateMode;
use catchlight_core::formats::clm::{ClmBinding, ClmBindingValues};

use crate::error::Result;
use crate::grid::Rgba8;
use crate::ops::pil;

const OFFSET_ERROR: f64 = 0.01;
const HALF_MAX: f64 = 65504.0;

pub fn png(image: &Rgba8) -> Result<Vec<u8>> {
    let clean = |&pixel: &[u8; 4]| if pixel[3] == 0 { [0; 4] } else { pixel };
    pil::encode_small_png(&image.map(clean))
}

fn half(value: f32) -> f32 {
    let value = f64::from(value);
    let exponent = value.abs().log2().floor().max(-14.0);
    let unit = (exponent - 10.0).exp2();
    let rounded = (value / unit).round_ties_even() * unit;
    if rounded.abs() > HALF_MAX {
        return f32::INFINITY.copysign(rounded as f32);
    }
    rounded as f32
}

pub fn bindings(bindings: &mut [ClmBinding]) {
    for binding in bindings {
        let size: usize = binding.key_positions.iter().map(Vec::len).product();
        let ClmBindingValues::Deform(deform) = &mut binding.values else {
            continue;
        };
        if binding.interpolate_mode != InterpolateMode::Linear || deform.cells.len() != size {
            continue;
        }
        let values = deform.cells.iter_mut().map(|cell| &mut cell.value);
        for offset in values.flat_map(|value| value.as_chunks_mut::<2>().0) {
            let short = [half(offset[0]), half(offset[1])];
            let gap = |i: usize| f64::from(short[i]) - f64::from(offset[i]);
            if gap(0).hypot(gap(1)) <= OFFSET_ERROR {
                offset.copy_from_slice(&short);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::formats::clm::{ClmCell, ClmCells};
    use catchlight_core::{NodeId, ParamId};

    #[test]
    fn halves_match_ieee() {
        for (value, want) in [
            (0.0, 0.0),
            (0.1, 0.099_975_586),
            (1.000_488_3, 1.0),
            (1.001_464_8, 1.001_953_1),
            (-33.33, -33.343_75),
            (1e-7, 1.192_092_9e-7),
            (2e-8, 0.0),
            (6.1e-5, 6.097_555e-5),
            (65_519.0, 65_504.0),
            (-65_520.0, f32::NEG_INFINITY),
        ] {
            assert_eq!(half(value), want, "{value}");
        }
        assert!(half(-0.0).is_sign_negative());
    }

    #[test]
    fn only_small_rounding_is_taken() {
        let values = vec![0.1, 33.33, 20.005, 0.25];
        let binding = |cells: usize| ClmBinding {
            params: vec![ParamId::new("open").unwrap()],
            key_positions: vec![vec![0.0, 1.0]],
            node: NodeId::new("mouth").unwrap(),
            interpolate_mode: InterpolateMode::Linear,
            values: ClmBindingValues::Deform(ClmCells {
                cells: (0..cells as u32)
                    .map(|x| ClmCell {
                        x,
                        y: 0,
                        value: values.clone(),
                    })
                    .collect(),
            }),
        };
        let mut rows = [binding(2), binding(1)];
        bindings(&mut rows);
        let ClmBindingValues::Deform(deform) = &rows[0].values else {
            unreachable!()
        };
        assert_eq!(deform.cells[1].value, [0.1, 33.33, 20.0, 0.25]);
        assert_eq!(rows[1], binding(1));
    }

    #[test]
    fn hidden_colours_are_dropped() {
        let mut image = Rgba8::new(2, 2, [1, 2, 3, 4]);
        image[(0, 1)] = [9, 9, 9, 0];
        let small = pil::decode_rgba(&png(&image).unwrap()).unwrap();
        image[(0, 1)] = [0; 4];
        assert_eq!(small, image);
    }
}
