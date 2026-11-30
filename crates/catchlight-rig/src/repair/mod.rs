mod back_hair_deghost;
mod blush_split;
mod cheek_paint;
mod clothing_shadows;
mod collar_cut;
mod dropped_restore;
mod ears;
mod eyewhite_recover;
mod eyewhite_shape;
mod face_clean;
mod face_rebuild;
mod face_shadow_split;
mod feature_underpaint;
mod fringe_shadow;
mod garment_project;
mod hair_edge_unmatte;
mod hair_under;
mod hair_underlay;
mod hole_fill;
mod iris_gloss;
mod iris_shape;
mod legwear_deshadow;
mod lid_crease;
mod mouth_shadow;
mod mouth_split;
mod mouth_underpaint;
mod neck_join_clean;
mod neck_join_contour;
mod neck_shadow_split;
mod neckline_repair;
mod nose_cut;
mod sclera_clean;
pub mod shadows;
mod silhouette_refine;
mod skin_tone;
mod unclaimed_adopt;

use crate::lashsplit::eyelash_split;
use crate::layers::Layers;

type Repair = fn(&mut Layers);

const REPAIRS: &[Repair] = &[
    silhouette_refine::silhouette_refine,
    back_hair_deghost::back_hair_deghost,
    eyewhite_recover::eyewhite_recover,
    eyewhite_shape::eyewhite_shape,
    sclera_clean::sclera_clean,
    iris_shape::iris_shape,
    iris_gloss::iris_gloss,
    eyelash_split,
    lid_crease::lid_crease,
    face_clean::face_clean,
    feature_underpaint::feature_underpaint,
    blush_split::blush_split,
    face_shadow_split::face_shadow_split,
    nose_cut::nose_cut,
    mouth_underpaint::mouth_underpaint,
    face_rebuild::face_rebuild,
    skin_tone::skin_tone,
    mouth_split::mouth_split,
    mouth_shadow::mouth_shadow,
    legwear_deshadow::legwear_deshadow,
    collar_cut::collar_cut,
    neck_shadow_split::neck_shadow_split,
    shadows::shadows,
    garment_project::garment_project,
    neck_join_clean::neck_join_clean,
    neck_join_contour::neck_join_contour,
    unclaimed_adopt::unclaimed_adopt,
    hair_underlay::hair_underlay,
    hole_fill::hole_fill,
    neckline_repair::neckline_repair,
    hair_edge_unmatte::hair_edge_unmatte,
    dropped_restore::dropped_restore,
];

const FINISHES: &[Repair] = &[
    ears::restore_ears,
    cheek_paint::cheek_paint,
    fringe_shadow::fringe_shadow,
    clothing_shadows::clothing_shadows,
    hair_under::paint_under_front_hair,
];

pub fn repair(layers: &mut Layers) {
    for repair in REPAIRS {
        let original = layers.parts.len();
        repair(layers);
        layers.place_additions(original);
    }
    for finish in FINISHES {
        finish(layers);
    }
}

#[cfg(test)]
mod drawn {
    use std::collections::BTreeMap;

    use crate::grid::{Grid, Rgba8};
    use crate::layers::{Layers, Part, Place};

    pub const SKIN: [u8; 3] = [236, 200, 182];
    pub const DARK: [u8; 3] = [60, 40, 40];

    pub fn oval((y, x): (usize, usize), (cy, cx): (f64, f64), (ry, rx): (f64, f64)) -> bool {
        ((y as f64 - cy) / ry).powi(2) + ((x as f64 - cx) / rx).powi(2) <= 1.0
    }

    pub fn paint(h: usize, w: usize, f: impl Fn(usize, usize) -> ([u8; 3], bool)) -> Rgba8 {
        Grid::from_fn(h, w, |y, x| {
            let ([r, g, b], shown) = f(y, x);
            let grain = ((x * 7 + y * 3) % 5) as u8;
            [r, g + grain, b, if shown { 255 } else { 0 }]
        })
    }

    pub fn layers<const N: usize>(parts: [(&str, Place, Rgba8); N]) -> Layers {
        let part = |(name, place, image)| Part::new(name, place, image);
        Layers {
            width: 200,
            height: 200,
            parts: parts.map(part).into(),
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        }
    }

    pub fn assert_sums(layers: &Layers, name: &str, wanted: [u64; 4]) {
        let pixels = layers.get(name).unwrap().image.data();
        let sums = [0, 1, 2, 3].map(|c| pixels.iter().map(|p| u64::from(p[c])).sum::<u64>());
        let near = |c: usize| sums[c].abs_diff(wanted[c]) <= pixels.len() as u64 / 50;
        assert!((0..4).all(near), "{name}: {sums:?} against {wanted:?}");
    }
}
