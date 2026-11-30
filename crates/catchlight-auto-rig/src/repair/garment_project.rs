use crate::grid::{Gray, Grid, Mask, Rgb};
use crate::layers::{Layers, Part};
use crate::ops::color::{srgb_to_lab, srgb_to_lab_grid};
use crate::ops::filter::{blur, gaussian};
use crate::ops::label::touching;
use crate::ops::math::median_rgb;
use crate::ops::morph::fill_holes;
use crate::ops::sample::distance;
use crate::tags;

const SEAM_FEATHER_PX: f64 = 12.0;
const ERODE_MARGIN_PX: f64 = 3.0;

const HARMONIZE_RADIUS_PX: f64 = 48.0;
const HARMONIZE_CAP: f64 = 15.0;

const OWNERSHIP_ALPHA: f32 = 0.95;
const FRONT_STRICT_EPS: f32 = 0.02;
const OCCLUSION_EPS: f32 = 0.1;
const OCCLUSION_BLUR_PX: f64 = 8.0;

const MATTE_OCCLUSION_THRESH: f32 = 0.1;

fn chest_skin(part: &Part, neck: &Part) -> Option<Mask> {
    let opaque: Vec<[f32; 3]> = neck
        .image
        .data()
        .iter()
        .filter(|pixel| pixel[3] > 250)
        .map(|pixel| [0, 1, 2].map(|c| f32::from(pixel[c])))
        .collect();
    if opaque.is_empty() {
        return None;
    }
    let tone = srgb_to_lab(median_rgb(&opaque));
    let lab = srgb_to_lab_grid(&part.image.rgb());
    let like = |[l, a, b]: [f32; 3], tone: [f32; 3], reach: f32| {
        ((a - tone[1]).powi(2) + (b - tone[2]).powi(2)).sqrt() < reach && (l - tone[0]).abs() < 30.0
    };
    let solid = part.image.map(|pixel| pixel[3] > 128);
    let [nx, ny, nw, nh] = neck.place;
    let seed = Grid::from_fn(lab.h(), lab.w(), |row, column| {
        let (y, x) = (part.texel_y(row), part.texel_x(column));
        solid[(row, column)]
            && x > nx + 0.2 * nw
            && x < nx + 0.8 * nw
            && y < ny + nh
            && y < part.place[1] + 0.15 * nh
            && like(lab[(row, column)], tone, 20.0)
    });
    if !seed.any() {
        return None;
    }
    let tone = median_rgb(&lab.select(&seed));
    let similar = solid.zip(&lab, |&solid, &lab| solid && like(lab, tone, 12.0));
    Some(fill_holes(&touching(&similar, &seed.and(&similar))))
}

fn raise_blurred(front: &mut Gray, signal: &Gray) {
    let Some(support) = signal.map(|&v| v > 0.0).bounds() else {
        return;
    };
    let radius = (4.0 * OCCLUSION_BLUR_PX + 0.5) as usize;
    let window = support.grown(radius, signal.shape());
    let blurred = gaussian(&signal.crop(window), OCCLUSION_BLUR_PX);
    for (y, x, &value) in blurred.cells() {
        let out = &mut front[(window.y0 + y, window.x0 + x)];
        *out = out.max(value);
    }
}

pub fn garment_project(layers: &mut Layers) {
    let garments: Vec<usize> = (0..layers.parts.len())
        .filter(|&index| tags::is_body_garment(&tags::norm(&layers.parts[index].name)))
        .collect();
    if layers.source.is_none() || garments.is_empty() {
        return;
    }
    let alphas: Vec<Gray> = layers
        .parts
        .iter()
        .map(|part| layers.own_canvas_alpha(part))
        .collect();
    let mut owner: Grid<Option<usize>> = Grid::new(layers.height, layers.width, None);
    for (index, alpha) in alphas.iter().enumerate() {
        owner.zip_apply(alpha, |owner, &alpha| {
            if alpha >= OWNERSHIP_ALPHA {
                *owner = Some(index);
            }
        });
    }
    let mut front_strict = Gray::new(layers.height, layers.width, 0.0);
    let mut front_blurred = front_strict.clone();
    for (index, mut alpha) in alphas.into_iter().enumerate().rev() {
        let fronts = front_strict.data_mut().iter_mut().zip(front_blurred.data());
        for ((owner, &alpha), (strict, &blurred)) in
            owner.data_mut().iter_mut().zip(alpha.data()).zip(fronts)
        {
            if *owner == Some(index) && (*strict > FRONT_STRICT_EPS || blurred > OCCLUSION_EPS) {
                *owner = None;
            }
            *strict = strict.max(alpha);
        }
        if let Some(matte) = layers.mattes.get(&layers.parts[index].name) {
            alpha.zip_apply(matte, |alpha, &matte| {
                if matte > MATTE_OCCLUSION_THRESH {
                    *alpha = 1.0;
                }
            });
        }
        raise_blurred(&mut front_blurred, &alpha);
    }

    for index in garments {
        let part = &layers.parts[index];
        let Some(source) = layers.sample_source(part) else {
            continue;
        };
        let mine = owner.map(|&owner| f32::from(u8::from(owner == Some(index))));
        let mut owned = part.sample_canvas(&mine).map(|&share| share > 0.5);
        let skin = layers
            .get("neck")
            .filter(|_| part.name == "topwear")
            .and_then(|neck| chest_skin(part, neck));
        if let Some(skin) = &skin {
            owned = owned.and_not(skin);
        }
        if owned.any() {
            project(&mut layers.parts[index], &source, &owned, skin.as_ref());
        }
    }
}

fn project(part: &mut Part, source: &Rgb, owned: &Mask, skin: Option<&Mask>) {
    let (h, w) = part.image.shape();
    let [_, _, pw, ph] = part.place;
    let scale = f64::midpoint(w as f64 / pw.max(1e-6), h as f64 / ph.max(1e-6));
    let band = (SEAM_FEATHER_PX * scale).max(1.0);
    let margin = (ERODE_MARGIN_PX * scale).max(1.0);
    let radius = (HARMONIZE_RADIUS_PX * scale).max(1.0);
    let depth = distance(&distance(owned).map(|&depth| depth > margin));
    let mut shift = [0.0; 3];
    for (y, x) in owned.points() {
        for (c, shift) in shift.iter_mut().enumerate() {
            *shift += f64::from(source[(y, x)][c] - f32::from(part.image[(y, x)][c]));
        }
    }
    let count = owned.count() as f64;
    let shift = shift.map(|sum| (sum / count).clamp(-HARMONIZE_CAP, HARMONIZE_CAP) as f32);
    let near = blur(&owned.to_gray(), radius);
    for y in 0..h {
        for x in 0..w {
            let at = (y, x);
            if skin.is_some_and(|skin| skin[at]) {
                continue;
            }
            let weight = (depth[at] / band).clamp(0.0, 1.0) as f32;
            let blend = if owned[at] {
                0.0
            } else {
                near[at].clamp(0.0, 1.0)
            };
            let pixel = &mut part.image[at];
            for c in 0..3 {
                let regen = f32::from(pixel[c]) + shift[c] * blend;
                let out = weight * source[at][c] + (1.0 - weight) * regen;
                pixel[c] = out.clamp(0.0, 255.0) as u8;
            }
        }
    }
}
