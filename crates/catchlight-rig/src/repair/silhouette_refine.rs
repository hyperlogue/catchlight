use crate::figure::{PAGE_TOLERANCE, figure_mask};
use crate::grid::{Gray, Mask, Rgb8};
use crate::layers::Layers;
use crate::ops::morph::{cross, erode};
use crate::ops::sample::nearest;

const CORE_ERODE: usize = 2;
const FIGURE_MIN: f64 = 0.01;
const FIGURE_MAX: f64 = 0.95;

fn silhouette_matte(drawing: &Rgb8) -> Option<(Gray, Mask)> {
    let (figure, distance) = figure_mask(drawing);
    let share = figure.count() as f64 / figure.data().len().max(1) as f64;
    if !(FIGURE_MIN..=FIGURE_MAX).contains(&share) {
        return None;
    }
    let core = erode(&figure, &cross(), CORE_ERODE);
    if !core.any() {
        return None;
    }
    let (_, inside) = nearest(&core.not());
    let mut matte = distance.zip(&inside, |&own, &cell| {
        (own / distance[cell].max(f32::from(PAGE_TOLERANCE))).clamp(0.0, 1.0)
    });
    matte.fill_where(&core, 1.0);
    Some((matte, core))
}

pub fn silhouette_refine(layers: &mut Layers) {
    let Some((matte, core)) = layers.source.as_ref().and_then(silhouette_matte) else {
        return;
    };
    let core = core.to_gray();
    for part in &mut layers.parts {
        let mut limit = part.sample_canvas(&matte);
        limit.fill_where(&part.sample_canvas(&core).map(|&core| core > 0.5), 1.0);
        part.image.zip_apply(&limit, |pixel, &limit| {
            pixel[3] = f32::from(pixel[3]).min(limit * 255.0) as u8;
        });
    }
}
