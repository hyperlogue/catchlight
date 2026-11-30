use crate::grid::{Grid, Mask, Rgba8};
use crate::layers::{Layers, Order, Place};
use crate::ops::color::{delta_e, srgb_to_lab_grid};
use crate::ops::filter::gaussian;
use crate::ops::label::{label, largest};
use crate::ops::math::{median_f32, median_rgb};
use crate::ops::morph::{cross, dilate, fill_holes};
use crate::ops::sample::distance;
use crate::paint::{corner_line, nc_fill};

fn range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

pub fn mouth_shadow(layers: &mut Layers) {
    if layers.has("mouth-under-shadow") {
        return;
    }
    let (Some(index), Some(ring)) = (layers.position("mouth-lower"), layers.get("mouth")) else {
        return;
    };
    let lower = &layers.parts[index];
    let texel = (ring.place[2] / ring.image.w() as f64).min(ring.place[3] / ring.image.h() as f64);
    let moved = |a: Place, b: Place| (0..4).any(|i| (a[i] - b[i]).abs() > 0.01 * texel);
    if lower.image.shape() != ring.image.shape() || moved(lower.place, ring.place) {
        return;
    }
    let place = lower.place;
    if let Some((skin, shadow)) = split_mark(&lower.image, &ring.image) {
        layers.parts[index].image = skin;
        let after = Order::After("mouth-lower");
        layers.mint("mouth-under-shadow", shadow, place, after, &[]);
    }
}

fn split_mark(image: &Rgba8, ring: &Rgba8) -> Option<(Rgba8, Rgba8)> {
    let (h, w) = image.shape();
    let ink = ring.map(|p| p[3] > 128);
    let aperture = largest(&fill_holes(&ink).and_not(&ink));
    let line = corner_line(&aperture)?;
    let slope = (line[w - 1] - line[0]) / (w - 1).max(1) as f64;
    let turn = slope.hypot(1.0);
    let normal = Grid::from_fn(h, w, |y, x| (y as f64 - line[x]) / turn);
    let along = Grid::from_fn(h, w, |y, x| (x as f64 + slope * y as f64) / turn);
    let (left, right) = range(along.select(&aperture).into_iter());
    let (top, floor) = range(normal.select(&aperture).into_iter());
    let (width, height) = (right - left, floor - top);
    let middle = f64::midpoint(left, right);
    if width.min(height) < 4.0 {
        return None;
    }
    let skin = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        normal[i] > floor
            && normal[i] < floor + 0.8 * height
            && (along[i] - middle).abs() < 0.6 * width
            && image[i][3] > 128
    });
    if skin.count() < 12 {
        return None;
    }
    let rgb = image.rgb();
    let lab = srgb_to_lab_grid(&rgb);
    let baseline = median_rgb(&lab.select(&skin));
    let off = lab.map(|&lab| delta_e(lab, baseline));
    let noise = median_f32(&off.select(&skin));
    let coloured = off.zip(&lab, |&off, lab| {
        off > (3.5 * noise).max(3.0) && lab[0] < baseline[0] + 1.0
    });
    let labels = label(&coloured.zip(image, |&set, p| set && p[3] > 128), false);
    let mut regions = vec![Vec::new(); labels.count];
    for (y, x, &label) in labels.map.cells() {
        if label > 0 {
            regions[label as usize - 1].push((y, x));
        }
    }
    let separation = distance(&aperture.not());
    let smallest = (0.003 * width * height).max(3.0);
    let detached = |region: &Vec<(usize, usize)>| {
        let (t0, t1) = range(region.iter().map(|&i| along[i]));
        let (s0, s1) = range(region.iter().map(|&i| normal[i]));
        let (gap, _) = range(region.iter().map(|&i| separation[i]));
        let centre = region.iter().map(|&i| along[i]).sum::<f64>() / region.len() as f64;
        region.len() as f64 >= smallest
            && s0 > floor + 0.025 * height
            && s1 < floor + 0.8 * height
            && gap > (0.04 * height).max(1.0)
            && t1 - t0 >= 0.12 * width
            && t1 - t0 <= 0.8 * width
            && s1 - s0 <= 0.25 * height
            && (centre - middle).abs() <= 0.3 * width
    };
    let mut found = (0..labels.count).filter(|&region| detached(&regions[region]));
    let (Some(region), None) = (found.next(), found.next()) else {
        return None;
    };
    let reach = (0.025 * width).round_ties_even().max(1.0) as usize;
    let support = dilate(&labels.mask(region + 1), &cross(), reach)
        .and(&skin)
        .and_not(&dilate(&aperture, &cross(), 2));
    let trusted = skin
        .and_not(&dilate(&support, &cross(), 2))
        .and_not(&coloured);
    if trusted.count() < 12 {
        return None;
    }
    let fill = nc_fill(&rgb, &trusted, (0.15 * width).max(1.0));
    let support = support.map(|&set| f64::from(u8::from(set)));
    let cover = gaussian(&support, (0.008 * width).max(0.5));
    let (mut lip, mut shadow) = (image.clone(), image.clone());
    for (y, x, cover) in cover.cells() {
        let i = (y, x);
        let cover = cover * (f64::from(image[i][3]) / 255.0);
        shadow[i][3] = (cover * 255.0).round_ties_even() as u8;
        for c in 0..3 {
            let mixed = f64::from(rgb[i][c]) * (1.0 - cover) + f64::from(fill[i][c]) * cover;
            lip[i][c] = mixed.clamp(0.0, 255.0) as u8;
        }
    }
    Some((lip, shadow))
}

#[cfg(test)]
mod tests {
    use crate::repair::drawn::{SKIN, assert_sums, layers, oval, paint};

    #[test]
    fn lifts_a_mark_below_the_lip() {
        let place = [10.0, 10.0, 120.0, 80.0];
        let ring = paint(80, 120, |y, x| {
            (SKIN, !oval((y, x), (30.0, 60.0), (14.0, 30.0)))
        });
        let lower = paint(80, 120, |y, x| {
            let mark = (52..55).contains(&y) && (45..75).contains(&x);
            (if mark { [200, 140, 130] } else { SKIN }, y >= 30)
        });
        let mut layers = layers([("mouth", place, ring), ("mouth-lower", place, lower)]);
        super::mouth_shadow(&mut layers);
        let lower = [2_265_510, 1_939_009, 1_747_091, 1_530_000];
        assert_sums(&layers, "mouth-lower", lower);
        let shadow = [2_262_360, 1_933_800, 1_742_520, 57_626];
        assert_sums(&layers, "mouth-under-shadow", shadow);
    }
}
