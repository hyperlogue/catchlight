use crate::layers::Layers;
use crate::ops::filter::Edge;
use crate::ops::resample::gaussian;

pub fn paint_under_front_hair(layers: &mut Layers) {
    let Some(front) = layers.get("front hair") else {
        return;
    };
    let paint = front.image.map(|&[r, g, b, alpha]| {
        let alpha = f32::from(alpha) / 255.0;
        [r, g, b].map(|v| f32::from(v) * alpha)
    });
    let (place, alpha) = (front.place, front.image.alpha_unit());
    let Some(back) = layers.get_mut("back hair") else {
        return;
    };
    let inside = back.image.map(|pixel| pixel[3] > 0);
    let outside = inside.not();
    let mut colour = back.sample_grid_rgb(place, &paint, Edge::Constant);
    let mut cover = back.sample_grid(place, &alpha, Edge::Constant);
    colour.fill_where(&outside, [0.0; 3]);
    cover.fill_where(&outside, 0.0);
    let colour = gaussian(&colour, 2.0);
    let weight = gaussian(&cover, 2.0);
    for (y, x, &cover) in cover.cells() {
        let pixel = &mut back.image[(y, x)];
        for c in 0..3 {
            let under = colour[(y, x)][c] / weight[(y, x)].max(1e-3);
            let mixed = f32::from(pixel[c]) * (1.0 - cover) + 0.82 * under * cover;
            pixel[c] = mixed.clamp(0.0, 255.0) as u8;
        }
    }
}
