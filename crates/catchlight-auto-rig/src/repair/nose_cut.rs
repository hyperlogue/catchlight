use glam::dvec2;

use crate::facepaint::{UNDERPAINT_WINDOW, eye_opening, repaint};
use crate::grid::{Gray, Grid, Mask};
use crate::layers::{Layers, Part};
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian, grey_closing, median};
use crate::ops::label::touching;
use crate::ops::mesh::convex_hull;
use crate::ops::morph::{cross, dilate, disk, square};
use crate::ops::pil::fill_convex_polygon;
use crate::ops::sample::zoom;
use crate::paint::nc_fill;

const NOSE_RELIEF: f32 = 20.0;
const NOSE_SHADE: f32 = 4.0;
const NOSE_MIN: f64 = 0.005;
const SKIN_STEP: usize = 4;

pub fn nose_cut(layers: &mut Layers) {
    if layers.has("nose") {
        return;
    }
    let (Some(index), Some(left), Some(right), Some(mouth)) = (
        layers.position("face"),
        eye_opening(layers, "l"),
        eye_opening(layers, "r"),
        layers.get("mouth"),
    ) else {
        return;
    };
    let face = &layers.parts[index];
    let [fx, fy, ..] = face.place;
    let (sx, sy) = face.texels_per_unit();
    let (h, w) = face.image.shape();
    let [a, b] = [left, right].map(|eye| (eye.place[0] + eye.place[2] / 2.0 - fx) * sx);
    let top = (left.place[1].min(right.place[1]) - fy) * sy;
    let bottom = (mouth.place[1] - fy) * sy;
    let (middle, half) = (f64::midpoint(a, b), (a - b).abs() / 4.0);
    let inside = face.image.map(|p| p[3] > 128);
    let between = Mask::from_fn(h, w, |y, x| {
        let (row, column) = (y as f64, x as f64);
        inside[(y, x)] && (column - middle).abs() <= half && row >= top && row < bottom
    });

    let rgb = face.image.rgb();
    let luma = rgb.map(|&p| luma(p));
    let k = (UNDERPAINT_WINDOW * h.max(w) as f64).round_ties_even() as usize;
    let k = (k | 1).max(3);
    let closed = grey_closing(&luma, &square(k));
    let strokes = Mask::from_fn(h, w, |y, x| {
        between[(y, x)] && closed[(y, x)] - luma[(y, x)] > NOSE_RELIEF
    });
    if !strokes.any() || (strokes.count() as f64) < NOSE_MIN * between.count() as f64 {
        return;
    }
    let small = Grid::from_fn(h.div_ceil(SKIN_STEP), w.div_ceil(SKIN_STEP), |y, x| {
        luma[(y * SKIN_STEP, x * SKIN_STEP)]
    });
    let size = 6 * k / SKIN_STEP + 1;
    let skin = zoom(&median(&small, (size, size), Edge::Reflect), h, w);
    let marks = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        strokes[i] || (between[i] && skin[i] - luma[i] > NOSE_SHADE)
    });
    let points = touching(&marks, &dilate(&strokes, &cross(), 2)).points();
    let spots: Vec<_> = points
        .iter()
        .map(|&(y, x)| dvec2(x as f64, y as f64))
        .collect();
    let hull: Vec<_> = convex_hull(&spots)
        .into_iter()
        .map(|i| (points[i].1 as i32, points[i].0 as i32))
        .collect();
    let mut nose = Mask::new(h, w, false);
    fill_convex_polygon(&mut nose, &hull, true);
    let nose = dilate(&nose, &disk(k / 2), 1);
    let spread = k as f64 / 3.0;
    let mut alpha: Gray = gaussian(&nose.to_gray(), spread).map(|v| (v * 1.5).clamp(0.0, 1.0));
    alpha.fill_where(&inside.not(), 0.0);

    let under = alpha.map(|&a| a > 0.01);
    let Some(window) = under.bounds() else {
        return;
    };
    let filled = nc_fill(&rgb, &inside.and_not(&under), spread);
    let part = Grid::from_fn(window.h(), window.w(), |y, x| {
        let i = (window.y0 + y, window.x0 + x);
        let a = alpha[i].max(1e-3);
        let [r, g, b] = std::array::from_fn(|c| {
            let own = (rgb[i][c] - (1.0 - a) * filled[i][c]) / a;
            own.clamp(0.0, 255.0).round_ties_even() as u8
        });
        [r, g, b, (alpha[i] * 255.0) as u8]
    });
    let place = [
        fx + window.x0 as f64 / sx,
        fy + window.y0 as f64 / sy,
        window.w() as f64 / sx,
        window.h() as f64 / sy,
    ];
    let mut part = Part::new("nose", place, part);
    part.before = Some("mouth".to_owned());
    repaint(&mut layers.parts[index].image, &under, &filled);
    layers.parts.push(part);
}

#[cfg(test)]
mod tests {
    use crate::repair::drawn::{DARK, SKIN, assert_sums, layers, oval, paint};

    #[test]
    fn lifts_a_nose_drawn_on_the_face() {
        let face = paint(96, 96, |y, x| {
            let stroke = (52..64).contains(&y) && (47..49).contains(&x);
            let colour = if stroke { DARK } else { SKIN };
            (colour, oval((y, x), (48.0, 48.0), (46.0, 44.0)))
        });
        let eye = paint(10, 20, |_, _| (SKIN, true));
        let mut layers = layers([
            ("face", [10.0, 10.0, 96.0, 96.0], face),
            ("eyewhite-r", [25.0, 55.0, 20.0, 10.0], eye.clone()),
            ("eyewhite-l", [71.0, 55.0, 20.0, 10.0], eye.clone()),
            ("mouth", [48.0, 85.0, 20.0, 10.0], eye),
        ]);
        super::nose_cut(&mut layers);
        let face = [2_174_976, 1_861_635, 1_677_312, 1_616_955];
        assert_sums(&layers, "face", face);
        assert_sums(&layers, "nose", [29_760, 24_405, 22_800, 17_328]);
        let nose = layers.get("nose").unwrap();
        assert_eq!(nose.place, [54.0, 59.0, 8.0, 18.0]);
        assert_eq!(nose.before.as_deref(), Some("mouth"));
    }
}
