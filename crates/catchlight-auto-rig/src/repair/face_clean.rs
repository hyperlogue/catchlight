use crate::facepaint::repaint;
use crate::grid::Mask;
use crate::layers::Layers;
use crate::ops::color::luma;
use crate::ops::filter::grey_closing;
use crate::ops::label::touching;
use crate::ops::morph::{cross, dilate, disk};
use crate::ops::sample::distance;
use crate::paint::nc_fill;

const OUTLINE_LUMA: f32 = 140.0;
const OUTLINE_BAND: f64 = 18.0;
const FRINGE_RELIEF: f32 = 18.0;
const FRINGE_DISC: usize = 4;
const FRINGE_FLOOR: f64 = 8.0;

pub fn face_clean(layers: &mut Layers) {
    let Some(face) = layers.get_mut("face") else {
        return;
    };
    let (h, w) = face.image.shape();
    let rgb = face.image.rgb();
    let luma = rgb.map(|&p| luma(p));
    let inside = face.image.map(|p| p[3] > 128);
    let edge = distance(&inside);
    let dark = Mask::from_fn(h, w, |y, x| {
        inside[(y, x)] && luma[(y, x)] < OUTLINE_LUMA && edge[(y, x)] < OUTLINE_BAND
    });
    let contour = touching(&dark, &edge.map(|&d| d < 3.0));
    let closed = grey_closing(&luma, &disk(FRINGE_DISC));
    let fringe = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        let thin = closed[i] - luma[i] > FRINGE_RELIEF;
        dark[i] && (!contour[i] || (thin && edge[i] >= FRINGE_FLOOR))
    });
    let upper = Mask::from_fn(h, w, |y, x| y < h / 2 && fringe[(y, x)]);
    if !upper.any() {
        return;
    }
    let grown = dilate(&upper, &cross(), 1);
    let repair = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        y < h / 2 && grown[i] && inside[i] && (!dark[i] || fringe[i])
    });
    let skin = inside.and_not(&dark).and_not(&repair);
    repaint(&mut face.image, &repair, &nc_fill(&rgb, &skin, 6.0));
}

#[cfg(test)]
mod tests {
    use crate::repair::drawn::{DARK, SKIN, assert_sums, layers, oval, paint};

    #[test]
    fn paints_out_dark_marks_by_the_upper_edge() {
        let face = paint(96, 96, |y, x| {
            let loose = (6..14).contains(&y) && (40..44).contains(&x);
            let joined = y < 20 && (60..62).contains(&x);
            let low = (80..88).contains(&y) && (40..44).contains(&x);
            let colour = if loose || joined || low { DARK } else { SKIN };
            (colour, oval((y, x), (48.0, 48.0), (46.0, 44.0)))
        });
        let mut layers = layers([("face", [0.0, 0.0, 96.0, 96.0], face)]);
        super::face_clean(&mut layers);
        let face = [2_164_944, 1_852_508, 1_669_218, 1_616_955];
        assert_sums(&layers, "face", face);
    }
}
