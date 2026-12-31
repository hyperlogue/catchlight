//! The skin behind an open eye. The drawing never shows it, and what was filled in
//! there can have stains of the eye, which lie bare once it shuts.

use glam::{DVec2, dvec2};

use super::layers::{Layer, Rect, SOLID};
use crate::grid::{Grid, Mask, Rgba8, Window};
use crate::layers::Blend;
use crate::ops::math::{lstsq, median};
use crate::ops::sample::distance;

/// What lies over it.
const EYE: [&str; 6] = [
    "eyewhite",
    "irides",
    "eye-corner",
    "eyelash-bottom",
    "eyelid-crease",
    "eyelash",
];
/// How much of the skin these cover at least where it is hidden, and at most where
/// it shows.
const COVER: [f64; 2] = [0.98, 0.03];
/// By how much a change of the skin between these may show, of 255.
const SEEN: f64 = 1.0;
/// How far round the eye the skin that shows gives the tone, and how far that beside
/// the hidden one reaches into it, in widths of the lash.
const ROUND: f64 = 0.12;
const REACH: f64 = 0.03;
/// As many texels are enough to tell the tone from.
const ENOUGH: usize = 4000;

/// Gives the skin behind the eye on that side the tone of what shows around it. The
/// drawing stays as it is.
pub fn even(layers: &mut [Layer], side: &str) {
    let Some(at) = layers.iter().position(|l| l.tag == "face" && l.plain()) else {
        return;
    };
    if let Some(image) = evened(layers, &layers[at], side) {
        layers[at].image = image;
    }
}

fn evened(layers: &[Layer], face: &Layer, side: &str) -> Option<Rgba8> {
    let of = |kind: &str| {
        let tag = format!("{kind}-{side}");
        let own = layers.iter().filter(move |layer| layer.tag == tag);
        own.filter(|layer| layer.blend == Blend::Normal)
    };
    let width = Rect::union_all(of("eyelash").map(|lash| lash.bbox(SOLID)))?.w();
    let eye: Vec<&Layer> = EYE.iter().flat_map(|kind| of(kind)).collect();
    let bounds = Rect::union_all(eye.iter().map(|layer| layer.bbox(SOLID)))?;
    let around = bounds.pad(0.0, 1.5 * ROUND * width);
    let (window, _) = face.window([around.x0, around.y0, around.w(), around.h()])?;
    let patch = face.image.crop(window);
    let place = |(y, x): (usize, usize)| face.centre(y + window.y0, x + window.x0);

    let covers = |layer: &Layer, p: DVec2| {
        let masks = layers
            .iter()
            .filter(|mask| layer.masks.contains(&mask.name));
        let within = masks.map(|mask| mask.sample(p)).reduce(f64::max);
        layer.opacity * within.unwrap_or(1.0) * layer.sample(p)
    };
    let covered = patch.par_like(|at| {
        let p = place(at);
        let bare: f64 = eye.iter().map(|layer| 1.0 - covers(layer, p)).product();
        1.0 - bare
    });
    let solid = |fits: &dyn Fn(f64) -> bool| -> Mask {
        covered.zip(&patch, |&cover, pixel| pixel[3] == 255 && fits(cover))
    };
    if !solid(&|cover| cover >= COVER[0]).any() {
        return None;
    }
    let shows = solid(&|cover| cover <= COVER[1]);
    let behind = solid(&|cover| cover > COVER[1]);
    // Between two texels a hard edge lets some of both through.
    let least = |(y, x): (usize, usize)| {
        let near = Window {
            y0: y,
            y1: y + 1,
            x0: x,
            x1: x + 1,
        }
        .grown(1, covered.shape());
        near.each(|at| covered[at])
            .data()
            .iter()
            .copied()
            .fold(1.0, f64::min)
    };

    let texels = width * face.texels_per_unit().x;
    let away = distance(&behind.not());
    let beside = shows.zip(&away, |&shows, &away| shows && away < ROUND * texels);
    let beside = beside.points();
    let some = beside.iter().step_by(beside.len().div_ceil(ENOUGH).max(1));
    let skin: Vec<(DVec2, [f64; 3])> = some.map(|&at| (place(at), colour(patch[at]))).collect();
    let tone = Tone::of(&skin, dvec2(bounds.cx(), bounds.cy()), width)?;

    let mut off = patch.like(|at| {
        if behind[at] {
            return [0.0; 3];
        }
        let off = tone.off(place(at), colour(patch[at]));
        // A line that is drawn there is no shade of the skin.
        off.map(|v| v * tone.weight(off))
    });
    fade(&mut off, &behind, REACH * texels);

    let mut image = face.image.clone();
    for (y, x) in behind.points() {
        let (tone, off, drawn) = (tone.at(place((y, x))), off[(y, x)], colour(patch[(y, x)]));
        let most = SEEN / (1.0 - least((y, x))).max(1e-3);
        let pixel = &mut image[(y + window.y0, x + window.x0)];
        for c in 0..3 {
            let change = (tone[c] + off[c] - drawn[c]).clamp(-most, most);
            pixel[c] = (drawn[c] + change).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(image)
}

fn colour([r, g, b, _]: [u8; 4]) -> [f64; 3] {
    [r, g, b].map(f64::from)
}

/// The colour that most of the skin around an eye has, which goes over smoothly from
/// side to side.
struct Tone {
    centre: DVec2,
    width: f64,
    fit: [[f64; 3]; 6],
    /// How far the skin is off it at most, but for what is drawn on it.
    usual: f64,
}

impl Tone {
    fn of(skin: &[(DVec2, [f64; 3])], centre: DVec2, width: f64) -> Option<Self> {
        let mut tone = Self {
            centre,
            width,
            fit: [[0.0; 3]; 6],
            usual: f64::INFINITY,
        };
        if skin.len() < 10 * tone.fit.len() {
            return None;
        }
        for _ in 0..10 {
            let rows = skin.iter().map(|&(p, colour)| {
                let weight = tone.weight(tone.off(p, colour)).sqrt();
                (
                    tone.terms(p).map(|t| t * weight),
                    colour.map(|v| v * weight),
                )
            });
            let (terms, colours): (Vec<[f64; 6]>, Vec<[f64; 3]>) = rows.unzip();
            tone.fit = lstsq(&terms, &colours);
            let off = skin.iter().map(|&(p, colour)| most(tone.off(p, colour)));
            tone.usual = (3.0 * median(&off.collect::<Vec<_>>())).max(2.0);
        }
        Some(tone)
    }

    fn terms(&self, p: DVec2) -> [f64; 6] {
        let DVec2 { x, y } = (p - self.centre) / self.width;
        [1.0, x, y, x * x, x * y, y * y]
    }

    fn at(&self, p: DVec2) -> [f64; 3] {
        let terms = self.terms(p);
        std::array::from_fn(|c| terms.iter().zip(&self.fit).map(|(t, fit)| t * fit[c]).sum())
    }

    fn off(&self, p: DVec2, colour: [f64; 3]) -> [f64; 3] {
        let tone = self.at(p);
        std::array::from_fn(|c| colour[c] - tone[c])
    }

    /// How much a colour that is so far off counts as skin.
    fn weight(&self, off: [f64; 3]) -> f64 {
        (1.0 + (most(off) / self.usual).powi(2)).powi(-2)
    }
}

fn most(off: [f64; 3]) -> f64 {
    off.iter().fold(0.0, |most, v| v.abs().max(most))
}

/// Carries `off` on into the cells of `within`, less and less over `reach` of them.
fn fade(off: &mut Grid<[f64; 3]>, within: &Mask, reach: f64) {
    let (h, w) = within.shape();
    let deep = distance(within);
    let mut cells = within.points();
    cells.retain(|&at| deep[at] < 5.0 * reach);
    let share = 1.0 / (4.0 + reach.max(1.0).powi(-2));
    for _ in 0..(3.0 * reach) as usize + 20 {
        for &(y, x) in &cells {
            let beside = [
                (y.saturating_sub(1), x),
                ((y + 1).min(h - 1), x),
                (y, x.saturating_sub(1)),
                (y, (x + 1).min(w - 1)),
            ];
            off[(y, x)] =
                std::array::from_fn(|c| share * beside.iter().map(|&at| off[at][c]).sum::<f64>());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::tests::solid;

    const FACE: [f64; 4] = [80.0, 60.0, 140.0, 90.0];
    const LASH: [f64; 4] = [110.0, 84.0, 30.0, 5.0];
    const WHITE: [f64; 4] = [113.0, 89.0, 24.0, 12.0];

    /// The skin of a face lit from one side.
    fn skin(p: DVec2) -> [u8; 4] {
        let light = 0.1 * (p.x - 150.0) - 0.05 * (p.y - 100.0);
        [240.0 + light, 215.0 + light, 200.0 + 0.5 * light, 255.0].map(|v: f64| v.round() as u8)
    }

    fn painted(layer: &mut Layer, paint: impl Fn(DVec2) -> [u8; 4]) {
        layer.image = layer.image.like(|(y, x)| paint(layer.centre(y, x)));
        layer.alpha = layer.image.alpha_unit();
    }

    fn eye() -> Vec<Layer> {
        let mut layers: Vec<Layer> = [("face", FACE), ("eyewhite-r", WHITE), ("eyelash-r", LASH)]
            .map(|(name, place)| solid(name, place))
            .into();
        painted(&mut layers[0], skin);
        layers
    }

    #[test]
    fn stains_behind_an_open_eye_go_and_all_that_shows_stays() {
        let mut layers = eye();
        // A blot behind the eye, and a line that is drawn right under it.
        let blot = |p: DVec2| p.distance(dvec2(126.0, 95.0)) < 4.0;
        let line = |p: DVec2| (112.0..138.0).contains(&p.x) && (101.0..102.5).contains(&p.y);
        painted(&mut layers[0], |p| match p {
            p if blot(p) => [250, 240, 240, 255],
            p if line(p) => [150, 110, 100, 255],
            p => skin(p),
        });
        // Once the rig has read a layer, this is its own.
        layers[0].alpha = layers[0].alpha.map(|alpha| 0.5 * alpha);
        let drawn = layers[0].clone();
        even(&mut layers, "r");

        assert_eq!(layers[0].alpha, drawn.alpha);
        let mut hidden = 0;
        for (y, x, pixel) in layers[0].image.cells() {
            let p = drawn.centre(y, x);
            if layers[1..].iter().any(|layer| layer.sample(p) > 0.99) {
                hidden += 1;
                let off = (0..3).map(|c| pixel[c].abs_diff(skin(p)[c])).max();
                assert!(off < Some(4), "{p} {pixel:?} {:?}", skin(p));
            } else if layers[1..].iter().all(|layer| layer.sample(p) == 0.0) {
                assert_eq!(*pixel, drawn.image[(y, x)], "{p}");
            }
        }
        assert!(hidden > 100, "{hidden}");
    }

    #[test]
    fn a_change_does_not_show_through_a_thin_lash() {
        let mut layers = eye();
        painted(&mut layers[2], |_| [60, 40, 40, 128]);
        painted(&mut layers[0], |p| match p {
            p if p.y < 87.0 && p.y > 85.0 => [200, 170, 160, 255],
            p => skin(p),
        });
        let drawn = layers[0].image.clone();
        even(&mut layers, "r");
        let under = |(y, x)| layers[2].sample(layers[0].centre(y, x)) > 0.4;
        for (y, x, pixel) in layers[0].image.cells().filter(|&(y, x, _)| under((y, x))) {
            let off = (0..3).map(|c| pixel[c].abs_diff(drawn[(y, x)][c])).max();
            assert!(off <= Some(2), "{pixel:?} {:?}", drawn[(y, x)]);
        }
    }

    #[test]
    fn a_face_is_left_alone_where_no_eye_or_too_little_skin_shows() {
        let mut bare = eye();
        bare.truncate(1);
        assert!(evened(&bare, &bare[0], "r").is_none());
        assert!(evened(&eye(), &eye()[0], "l").is_none());
        let mut small = eye();
        small[0] = solid("face", WHITE);
        assert!(evened(&small, &small[0], "r").is_none());
    }
}
