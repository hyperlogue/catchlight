use crate::grid::{Real, Rgb};
use std::sync::OnceLock;

#[must_use]
pub fn linear<T: Real>(v: T) -> T {
    let v = v.to_f64();
    T::from_f64(if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    })
}

#[must_use]
pub fn srgb<T: Real>(v: T) -> T {
    let v = v.to_f64();
    T::from_f64(if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    })
}

#[must_use]
pub fn linear_u8(v: u8) -> f64 {
    static TABLE: OnceLock<Vec<f64>> = OnceLock::new();
    TABLE.get_or_init(|| (0..=255).map(|v| linear(f64::from(v) / 255.0)).collect())[usize::from(v)]
}

#[must_use]
pub fn srgb_u8(light: f64) -> u8 {
    (255.0 * srgb(light.clamp(0.0, 1.0))).round_ties_even() as u8
}

/// The colour of a pixel times its alpha, and that, both up to 1.
#[must_use]
pub fn premultiplied(pixel: [u8; 4]) -> [f32; 4] {
    let [r, g, b, a] = pixel.map(|v| f32::from(v) / 255.0);
    [r * a, g * a, b * a, a]
}

/// The pixel of a colour times its alpha, and that.
#[must_use]
pub fn straight([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let full = a.max(1e-4);
    [r / full, g / full, b / full, a].map(|v| (255.0 * v + 0.5).clamp(0.0, 255.0) as u8)
}

#[must_use]
pub fn luminance([r, g, b]: [f64; 3]) -> f64 {
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

// Single precision summed in this order is what numpy does; callers truncate the result.
#[must_use]
pub fn luma([r, g, b]: [f32; 3]) -> f32 {
    r * 0.299 + g * 0.587 + b * 0.114
}

#[must_use]
pub const fn max_channel([r, g, b]: [f32; 3]) -> f32 {
    r.max(g).max(b)
}

#[must_use]
pub const fn min_channel([r, g, b]: [f32; 3]) -> f32 {
    r.min(g).min(b)
}

#[must_use]
pub fn srgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|v| {
        let v = v / 255.0;
        if v > 0.04045 {
            ((v + 0.055) / 1.055).powf(2.4)
        } else {
            v / 12.92
        }
    });
    let [x, y, z] = [
        (r * 0.4124 + g * 0.3576 + b * 0.1805) / 0.95047,
        r * 0.2126 + g * 0.7152 + b * 0.0722,
        (r * 0.0193 + g * 0.1192 + b * 0.9505) / 1.08883,
    ]
    .map(|v| {
        if v > 0.008_856 {
            v.cbrt()
        } else {
            7.787 * v + 16.0 / 116.0
        }
    });
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

#[must_use]
pub fn lab_to_srgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let y = (l + 16.0) / 116.0;
    let [x, y, z] = [y + a / 500.0, y, y - b / 200.0].map(|v| {
        let cube = v.powi(3);
        if cube > 0.008_856 {
            cube
        } else {
            (v - 16.0 / 116.0) / 7.787
        }
    });
    let (x, z) = (x * 0.95047, z * 1.08883);
    [
        x * 3.2406 + y * -1.5372 + z * -0.4986,
        x * -0.9689 + y * 1.8758 + z * 0.0415,
        x * 0.0557 + y * -0.2040 + z * 1.0570,
    ]
    .map(|v| {
        let v = if v > 0.003_130_8 {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        } else {
            12.92 * v
        };
        (v * 255.0).clamp(0.0, 255.0)
    })
}

#[must_use]
pub fn srgb_to_lab_grid(rgb: &Rgb) -> Rgb {
    rgb.map(|&p| srgb_to_lab(p))
}

#[must_use]
pub fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [l, u, v]: [f32; 3] = std::array::from_fn(|c| (a[c] - b[c]) * (a[c] - b[c]));
    (l + u + v).sqrt()
}

const LAB_ONE: f64 = 16384.0;
const LAB_SIDE: usize = 33;

fn lab_table() -> &'static [[i32; 3]] {
    static TABLE: OnceLock<Vec<[i32; 3]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let level = |i: usize| linear(i as f64 / (LAB_SIDE - 1) as f64);
        let curve = |v: f64| {
            if v > 216.0 / 24389.0 {
                v.cbrt()
            } else {
                v * 841.0 / 108.0 + 16.0 / 116.0
            }
        };
        (0..LAB_SIDE.pow(3))
            .map(|i| {
                let r = level(i / (LAB_SIDE * LAB_SIDE));
                let g = level(i / LAB_SIDE % LAB_SIDE);
                let b = level(i % LAB_SIDE);
                let x = (r * 0.412_453 + g * 0.357_580 + b * 0.180_423) / 0.950_456;
                let y = r * 0.212_671 + g * 0.715_160 + b * 0.072_169;
                let z = (r * 0.019_334 + g * 0.119_193 + b * 0.950_227) / 1.088_754;
                let [fx, fy, fz] = [x, y, z].map(curve);
                [
                    (116.0 * fy - 16.0) / 100.0,
                    (500.0 * (fx - fy) + 128.0) / 256.0,
                    (200.0 * (fy - fz) + 128.0) / 256.0,
                ]
                .map(|v| (LAB_ONE * v).round_ties_even() as i32)
            })
            .collect()
    })
}

// OpenCV converts float RGB through a 33-step table blended with 4-bit weights,
// which is up to 0.6 away from the exact formula.
#[must_use]
pub fn cv_lab(rgb: &Rgb) -> Rgb {
    let table = lab_table();
    rgb.map(|p| {
        let level = p.map(|v| (f64::from(v.clamp(0.0, 1.0)) * LAB_ONE).round_ties_even() as usize);
        let base = level.map(|v| v >> 9);
        let part = level.map(|v| (v >> 5 & 15) as i32);
        let mut sum = [1 << 11; 3];
        for corner in 0..8 {
            let (mut weight, mut index) = (1, 0);
            for c in 0..3 {
                let up = corner >> c & 1;
                weight *= if up == 1 { part[c] } else { 16 - part[c] };
                index = index * LAB_SIDE + (base[c] + up).min(LAB_SIDE - 1);
            }
            for (total, value) in sum.iter_mut().zip(table[index]) {
                *total += weight * value;
            }
        }
        let [l, a, b] = sum.map(|v| (v >> 12) as f32 / LAB_ONE as f32);
        [l * 100.0, a * 256.0 - 128.0, b * 256.0 - 128.0]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn assert_close(found: &[f32], wanted: &[f32], by: f32) {
        assert_eq!(found.len(), wanted.len());
        for (a, b) in found.iter().zip(wanted) {
            assert!((a - b).abs() < by, "{found:?} != {wanted:?}");
        }
    }

    #[test]
    fn transfer_curves_match() {
        let levels = [0.0f32, 0.02, 0.5, 1.0];
        assert_close(&levels.map(linear), &[0.0, 0.001_548, 0.214_041, 1.0], 1e-6);
        assert_close(&levels.map(srgb), &[0.0, 0.151_704, 0.735_357, 1.0], 1e-6);
    }

    #[test]
    fn bytes_survive_linear_light() {
        for v in 0..=255 {
            assert_eq!(srgb_u8(linear_u8(v)), v);
        }
        assert_eq!([-1.0, 2.0, f64::NAN].map(srgb_u8), [0, 255, 0]);
    }

    #[test]
    fn channels_have_extremes() {
        for rgb in [[1.0, 2.0, 3.0], [2.0, 3.0, 1.0], [3.0, 1.0, 2.0]] {
            assert_eq!((min_channel(rgb), max_channel(rgb)), (1.0, 3.0));
        }
    }

    #[test]
    fn luma_keeps_greys_exact() {
        for v in [1.0, 85.0, 255.0] {
            assert_eq!(luma([v; 3]), v);
        }
    }

    #[test]
    fn lab_formula_matches() {
        let colors = [[255.0, 128.0, 0.0], [10.0; 3]];
        let found = srgb_to_lab_grid(&Grid::from_fn(1, 2, |_, x| colors[x]));
        let wanted = [
            [67.050_095, 42.832_375, 74.025_98],
            [2.741_734, 0.000_38, -0.000_739],
        ];
        assert_close(found.data().as_flattened(), wanted.as_flattened(), 1e-4);
    }

    #[test]
    fn lab_comes_back_as_srgb() {
        for rgb in [[255.0, 128.0, 0.0], [2.0, 3.0, 1.0]] {
            assert_close(&lab_to_srgb(srgb_to_lab(rgb)), &rgb, 0.1);
        }
        assert_eq!(lab_to_srgb([120.0, 0.0, 0.0]), [255.0; 3]);
    }

    #[test]
    fn cv_lab_follows_the_interpolated_table() {
        let colors = [[1.0, 0.5, 0.0], [0.03, 0.2, 0.9], [0.5; 3]];
        let found = cv_lab(&Grid::from_fn(1, 3, |_, x| colors[x]));
        let wanted = [
            [66.955_57, 43.078_125, 73.953_125],
            [34.124_756, 56.671_875, -90.156_25],
            [53.387_45, 0.0, 0.0],
        ];
        assert_close(found.data().as_flattened(), wanted.as_flattened(), 1e-5);
    }
}
