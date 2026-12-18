pub(super) const MAX_SIGMA: usize = 6;
// Radius 2σ gives at most (radius + 1)² tiles, each needing at most two taps.
pub(super) const MAX_TAPS: usize = 2 * (2 * MAX_SIGMA + 1).pow(2);

// WGSL uniform layout: a crop and count header, then (du, dv, weight, padding).
pub(super) type Uniform = [[f32; 4]; 1 + MAX_TAPS];

pub(super) fn kernel(sigma: f32, size: (u32, u32), crop: [f32; 2]) -> Uniform {
    let mut data = [[0.; 4]; 1 + MAX_TAPS];
    let mut count = 0;
    let mut total = 0.;
    let mut add = |x: f32, y: f32, weight: f32| {
        count += 1;
        data[count] = [x / size.0 as f32, y / size.1 as f32, weight, 0.];
        total += weight;
    };

    // Fractional coverage at the rim avoids stepping during a focus pull.
    let edge = 2. * sigma + 0.5;
    let radius = edge.floor() as i32;
    let coverage = |x: i32, y: i32| (edge - ((x * x + y * y) as f32).sqrt()).clamp(0., 1.);
    for y in (-radius..=radius).step_by(2) {
        for x in (-radius..=radius).step_by(2) {
            let a = coverage(x, y);
            let b = coverage(x + 1, y);
            let c = coverage(x, y + 1);
            let d = coverage(x + 1, y + 1);
            let sum = a + b + c + d;
            if sum == 0. {
                continue;
            }
            let (x, y) = (x as f32, y as f32);
            // One bilinear lookup represents a 2×2 tile exactly when the
            // weights are separable. Otherwise both rows have nonzero mass.
            if a * d == b * c {
                add(x + (b + d) / sum, y + (c + d) / sum, sum);
            } else {
                add(x + b / (a + b), y, a + b);
                add(x + d / (c + d), y + 1., c + d);
            }
        }
    }
    data[0] = [crop[0], crop[1], count as f32, 0.];
    for tap in &mut data[1..=count] {
        tap[2] /= total;
    }
    data
}

#[test]
fn bilinear_taps_reconstruct_the_disk_including_the_fractional_rim() {
    for sigma in [
        0.,
        0.249,
        0.251,
        0.5,
        1.,
        1.32,
        2.645,
        4.408,
        MAX_SIGMA as f32,
    ] {
        let data = kernel(sigma, (511, 337), [1., 1.]);
        let taps = &data[1..=data[0][2] as usize];
        let radius = (2. * sigma + 0.5).ceil() as i32;
        let coverage =
            |x: i32, y: i32| (2. * sigma + 0.5 - (x as f32).hypot(y as f32)).clamp(0., 1.);
        let pixels = (-radius..=radius).flat_map(|y| (-radius..=radius).map(move |x| (x, y)));
        let mass = pixels.clone().map(|(x, y)| coverage(x, y)).sum::<f32>();
        for (x, y) in pixels {
            let actual: f32 = taps
                .iter()
                .map(|[u, v, weight, _]| {
                    let dx = (u * 511. - x as f32).abs();
                    let dy = (v * 337. - y as f32).abs();
                    weight * (1. - dx).max(0.) * (1. - dy).max(0.)
                })
                .sum();
            assert!(
                (actual - coverage(x, y) / mass).abs() < 1e-6,
                "σ={sigma} at ({x}, {y})"
            );
        }
    }
}
