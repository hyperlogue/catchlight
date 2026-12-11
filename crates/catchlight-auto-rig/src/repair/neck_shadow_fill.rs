use crate::grid::{Mask, Rgba8};
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d, median_1d};
use crate::ops::math::{interp, quantile, smoothstep};
use crate::ops::sample::inset;

/// Complete the cast where the receiver is hidden by the face or clothing.
/// Samples at equal depth below the jaw follow the same band of light.
pub(super) fn complete(
    image: &mut Rgba8,
    visible: &Mask,
    neck: &Rgba8,
    jaw: &[i64],
    left: usize,
    top: usize,
) {
    let width = visible.w() as f64;
    let (h, w) = image.shape();
    let origin: Vec<_> = gaussian_1d(
        &jaw.iter()
            .map(|&y| y as f64 + top as f64)
            .collect::<Vec<_>>(),
        0.25 + 0.009 * width,
        Edge::Nearest,
    );
    let observed = inset(visible);
    let interior = inset(&neck.map(|p| p[3] >= 240));
    let receiver = |y: usize, x: usize| {
        x.checked_sub(left)
            .zip(y.checked_sub(top))
            .filter(|&(x, y)| x < visible.w() && y < visible.h())
            .map(|(x, y)| (y, x))
    };
    let near = -(0.2 * width).round() as i64;
    let far = (0.85 * width).round() as i64;
    let mut rows = Vec::new();
    let mut profiles = Vec::new();
    let mut levels = Vec::new();
    for depth in near..=far {
        let mut xs = Vec::new();
        let mut colours = Vec::new();
        for (x, &jaw) in origin.iter().enumerate().skip(left).take(visible.w()) {
            let y = (jaw + depth as f64).round() as i64;
            if (0..h as i64).contains(&y)
                && receiver(y as usize, x).is_some_and(|at| observed[at] > 1.0)
            {
                xs.push(x as f64);
                colours.push(image[(y as usize, x)]);
            }
        }
        if (xs.len() as f64) < (0.06 * width).max(6.0) {
            continue;
        }
        let light: Vec<_> = colours
            .iter()
            .map(|&[r, g, b, _]| f64::from(luma([r, g, b].map(f32::from))))
            .collect();
        levels.push(quantile(&light, 0.5));
        let window = (0.045 * width).round() as usize | 1;
        let channels = [0, 1, 2].map(|c| {
            let samples: Vec<_> = colours.iter().map(|p| f64::from(p[c])).collect();
            let mut tone = median_1d(&samples, window, Edge::Nearest);
            // Single tendons and remnants of shirt ink should not spread
            // across newly revealed skin on the far side of the neck.
            let (low, high) = (quantile(&tone, 0.2), quantile(&tone, 0.8));
            for value in &mut tone {
                *value = value.clamp(low, high);
            }
            let line: Vec<_> = (0..w).map(|x| interp(x as f64, &xs, &tone)).collect();
            gaussian_1d(&line, (0.018 * width).max(0.75), Edge::Nearest)
        });
        rows.push(depth as f64);
        profiles.push(channels);
    }
    if rows.len() < 4 {
        return;
    }
    let flank = (levels.len() / 4).max(1);
    if quantile(&levels[levels.len() - flank..], 0.65) - quantile(&levels[..flank], 0.35) < 12.0 {
        return;
    }
    let last = rows.len() - 1;
    for y in 0..h {
        for (x, &jaw) in origin.iter().enumerate() {
            // The tip is often fully painted on the separated neck but
            // covered by a high collar. Keep its shape as the jaw turns.
            let keep = receiver(y, x).map_or(0.0, |at| {
                let seen = smoothstep(observed[at] / (0.065 * width).max(1.0));
                let own = smoothstep((interior[at] - 0.04 * width) / (0.10 * width).max(1.0));
                seen.max(own)
            });
            if keep >= 1.0 {
                continue;
            }
            let depth = y as f64 - jaw;
            let hi = rows.partition_point(|&d| d < depth).min(last);
            let lo = hi.saturating_sub(1);
            let t = ((depth - rows[lo]) / (rows[hi] - rows[lo]).max(1.0)).clamp(0.0, 1.0);
            let release = 255.0 * (depth - rows[last]).max(0.0) / (0.08 * width).max(1.0);
            for (c, value) in image[(y, x)][..3].iter_mut().enumerate() {
                let shade =
                    (profiles[lo][c][x] * (1.0 - t) + profiles[hi][c][x] * t + release).min(255.0);
                *value = (f64::from(*value) * keep + shade * (1.0 - keep)).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_flank_continues_the_drawn_shadow_at_its_depth_below_the_jaw() {
        let (h, w) = (74, 96);
        let edge: Vec<_> = (0..w).map(|x| 28 - (x as i64 - 48).abs() / 4).collect();
        let visible = Mask::from_fn(60, 66, |y, x| (4..48).contains(&x) && y > 7);
        let shadow = |depth| match depth {
            ..5 => [30, 24, 26, 255],
            5..13 => [161, 119, 107, 255],
            _ => [255; 4],
        };
        let mut sheet = Rgba8::from_fn(h, w, |y, x| {
            if x > 64 {
                [255; 4]
            } else {
                shadow(y as i64 - edge[x])
            }
        });
        let before = sheet.clone();
        let neck = Rgba8::from_fn(60, 66, |_, x| [200, 170, 141, if x < 48 { 255 } else { 0 }]);
        complete(&mut sheet, &visible, &neck, &edge, 12, 8);
        for depth in [2, 9, 19] {
            assert_eq!(sheet[((edge[78] + depth) as usize, 78)], shadow(depth));
            let observed = ((edge[40] + depth) as usize, 40);
            assert_eq!(sheet[observed], before[observed]);
        }
    }

    #[test]
    fn a_hidden_neck_or_a_single_tone_does_not_invent_a_cast() {
        let mut paint = Rgba8::from_fn(
            48,
            48,
            |_, x| if x < 35 { [62, 46, 40, 255] } else { [255; 4] },
        );
        let original = paint.clone();
        for shown in [false, true] {
            let mask = Mask::from_fn(44, 44, |_, x| shown && (2..29).contains(&x));
            complete(
                &mut paint,
                &mask,
                &Rgba8::new(44, 44, [255; 4]),
                &[12; 48],
                2,
                2,
            );
            assert_eq!(paint, original);
        }
    }
}
