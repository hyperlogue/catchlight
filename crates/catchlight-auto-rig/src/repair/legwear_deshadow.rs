use crate::grid::Mask;
use crate::layers::Layers;
use crate::ops::color::{delta_e, lab_to_srgb, luma, srgb_to_lab_grid};
use crate::ops::filter::{Edge, median, per_channel};
use crate::ops::math::{kmeans2, median_f32};
use crate::ops::morph::{dilate, disk};
use crate::ops::resample::gaussian;
use crate::paint::nc_fill;

const LEG_SKIN_CHROMA: f32 = 10.0;
const LEG_LINE_L: f32 = 15.0;

fn deviation(lab: &[[f64; 3]]) -> [f64; 3] {
    let count = lab.len() as f64;
    [0, 1, 2].map(|c| {
        let mean = lab.iter().map(|p| p[c]).sum::<f64>() / count;
        let squares: f64 = lab.iter().map(|p| (p[c] - mean).powi(2)).sum();
        (squares / count).sqrt() + 1e-3
    })
}

pub fn legwear_deshadow(layers: &mut Layers) {
    let Some(part) = layers.get_mut("legwear") else {
        return;
    };
    let img = &mut part.image;
    let (h, w) = img.shape();
    let lab = srgb_to_lab_grid(&img.rgb());
    let skin = img.zip(&lab, |&[r, g, b, alpha], &[_, p, q]| {
        alpha > 128 && r.max(g).max(b) > 120 && p.hypot(q) > LEG_SKIN_CHROMA
    });
    if skin.count() < 500 {
        return;
    }
    let lightness: Vec<f32> = lab.select(&skin).iter().map(|p| p[0]).collect();
    let floor = median_f32(&lightness) - LEG_LINE_L;
    let body = skin.zip(&lab, |&skin, p| skin && p[0] > floor);
    let points: Vec<[f64; 3]> = lab.select(&body).iter().map(|p| p.map(f64::from)).collect();
    let (centres, labels) = kmeans2(&points, 2);
    let shadow = usize::from(centres[1][0] < centres[0][0]);
    let mut groups = [Vec::new(), Vec::new()];
    let mut rows = [0.0, 0.0];
    for ((point, label), (y, _)) in points.into_iter().zip(labels).zip(body.points()) {
        let side = usize::from(label != shadow);
        groups[side].push(point);
        rows[side] += y as f64;
    }
    let [dark, light] = groups;
    if dark.is_empty()
        || light.is_empty()
        || rows[0] / dark.len() as f64 >= rows[1] / light.len() as f64
    {
        return;
    }
    let (dark, light) = (deviation(&dark), deviation(&light));
    let gain = [0, 1, 2].map(|c| (light[c] / dark[c]).clamp(0.5, 2.0) as f32);
    let dark = centres[shadow].map(|v| v as f32);
    let light = centres[1 - shadow].map(|v| v as f32);
    let between = delta_e(light, dark).max(1e-3);

    let shade = skin.zip(&lab, |&skin, &p| {
        if skin {
            ((delta_e(p, light) - delta_e(p, dark)) / (2.0 * between) + 0.5).clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    let mut shade = gaussian(&shade, 4.0);
    shade.fill_where(&skin.not(), 0.0);
    let mut fixed = lab.zip(&shade, |p, &m| {
        lab_to_srgb(std::array::from_fn(|c| {
            m * ((p[c] - dark[c]) * gain[c] + light[c]) + (1.0 - m) * p[c]
        }))
    });

    if let Some(bounds) = skin.bounds() {
        let inked = fixed.map(|&[r, g, b]| r.max(g).max(b) < 115.0);
        let protect = dilate(&inked, &disk(4), 1);
        let window = bounds.grown(16, (h, w));
        let local = per_channel(&fixed.crop(window), |plane| {
            median(plane, (31, 31), Edge::Reflect)
        });
        let mut line = Mask::new(h, w, false);
        for (y, x, &smooth) in local.cells() {
            let at = window.at((y, x));
            line[at] = skin[at] && !protect[at] && (luma(smooth) - luma(fixed[at])).abs() > 5.0;
        }
        let line = dilate(&line, &disk(1), 1).and_not(&protect);
        if line.any() {
            let fill = nc_fill(&fixed, &skin.and_not(&line), 6.0);
            for (y, x) in line.points() {
                fixed[(y, x)] = fill[(y, x)];
            }
        }
    }
    img.set_rgb(&fixed);
}
