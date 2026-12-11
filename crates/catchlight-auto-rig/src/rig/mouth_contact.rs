use glam::{DVec2, dvec2};

use super::expr::{Curve, Hole, Lip};
use super::frame::Roll;
use super::layers::Layer;
use super::mouth_art::DENSITY;
use crate::ops::math::{interp, linspace};
use crate::ops::pil::{self, Filter};

/// The contact between two painted lips, in the head's aligned frame.
pub(super) struct Contact {
    xs: Vec<f64>,
    ys: Vec<f64>,
}

impl Contact {
    pub(super) fn measure(lip: &Layer, roll: Roll) -> Option<Self> {
        let line = crate::paint::contact::trace(&lip.image)?;
        let (xs, ys): (Vec<_>, Vec<_>) = line
            .into_iter()
            .map(|texel| {
                let p = roll.to_aligned(lip.to_canvas(texel));
                (p.x, p.y)
            })
            .unzip();
        xs.windows(2)
            .all(|pair| pair[0] < pair[1])
            .then_some(Self { xs, ys })
    }

    fn y(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.ys)
    }

    pub(super) fn opening(&self, reach: f64) -> Hole {
        let x0 = self.xs[0];
        let x1 = self.xs[self.xs.len() - 1];
        let span = x1 - x0;
        let depth = (0.28 * span).min(reach);
        let xs = linspace(x0, x1, 97);
        let seam: Vec<_> = xs.iter().map(|&x| self.y(x)).collect();
        let [left, right] = [x0, x1].map(|x| dvec2(x, self.y(x)));
        let open = |share| {
            xs.iter()
                .zip(&seam)
                .map(|(&x, &y)| {
                    let u = 2.0 * (x - x0) / span - 1.0;
                    y + share * depth * (1.0 - u * u).max(0.0).sqrt()
                })
                .collect()
        };
        let (top, bottom) = (open(-0.23), open(0.77));
        let bow: Vec<_> = xs
            .iter()
            .zip(&seam)
            .map(|(&x, &y)| {
                let linear = left.y + (right.y - left.y) * (x - x0) / span;
                (y - linear) / span
            })
            .collect();
        let mut hole = Hole::new(xs, top, bottom, [left, right]);
        hole.seam_curve = Some(Curve::new(&bow));
        hole.reach = Some(reach);
        hole
    }

    pub(super) fn half(&self, source: &Layer, template: &Layer, roll: Roll, lip: Lip) -> Layer {
        let texel = source.texels_per_unit().y.recip();
        let mut image = source.image.clone();
        for y in 0..image.h() {
            for x in 0..image.w() {
                let p =
                    roll.to_aligned(source.to_canvas(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)));
                let below = ((p.y - self.y(p.x)) / texel + 0.22).clamp(0.0, 1.0);
                let alpha = f64::from(image[(y, x)][3]) / 255.0;
                let lower = alpha * below;
                let share = match lip {
                    Lip::Lower => lower,
                    Lip::Upper => (alpha - lower) / (1.0 - lower).max(1e-9),
                };
                image[(y, x)][3] = (255.0 * share).round() as u8;
            }
        }
        Layer {
            place: source.place,
            alpha: image.alpha_unit(),
            image,
            ..template.clone()
        }
    }
}

pub(super) fn for_split(source: &Layer) -> Layer {
    // Divide the antialiased brushstroke in texture space before each lip
    // moves away. At source density a one-texel seam can break into dashes.
    let finest = source.texels_per_unit().max_element();
    let budget = (super::mouth_art::MOST_TEXELS / source.image.data().len() as f64).sqrt();
    let gain = (DENSITY / finest).min(budget).clamp(1.0, 3.0);
    let size = (source.size() * gain).floor();
    let image = pil::resize(
        &source.image,
        (size.y as usize, size.x as usize),
        Filter::Bilinear,
    );
    Layer::new(source.name.clone(), source.place, image)
}

pub(super) fn cavity_tone(source: &Layer) -> [f64; 3] {
    let painted: Vec<_> = source
        .image
        .data()
        .iter()
        .filter(|p| p[3] > 102)
        .map(|p| [p[0], p[1], p[2]].map(f32::from))
        .collect();
    let light: Vec<_> = painted
        .iter()
        .map(|p| crate::ops::color::luma(*p))
        .collect();
    let bright = crate::ops::math::percentile_f32(&light, 68.0);
    let body: Vec<_> = painted
        .into_iter()
        .filter(|p| crate::ops::color::luma(*p) >= bright)
        .collect();
    let [r, g, b] = crate::ops::math::median_rgb(&body).map(|v| f64::from(v) / 255.0);
    let warm = ((r - b) / 0.18).clamp(0.0, 1.0);
    [
        r * (0.50 + 0.12 * warm),
        g * (0.50 - 0.09 * warm),
        b * (0.50 - 0.08 * warm),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    #[test]
    fn both_lips_reproduce_the_source_brushstroke_at_rest() {
        let roll = Roll {
            angle: 0.0,
            pivot: DVec2::ZERO,
        };
        let image = Rgba8::from_fn(12, 60, |y, x| {
            let alpha = match y {
                4 | 7 => 42,
                5 | 6 => 225,
                _ => 0,
            };
            [118 + (x % 9) as u8, 61, 68, alpha]
        });
        let lip = Layer::new("mouth", [15., 20., 60., 12.], image);
        let contact = Contact::measure(&lip, roll).unwrap();
        let source = for_split(&lip);
        let upper = contact.half(&source, &lip, roll, Lip::Upper);
        let lower = contact.half(&source, &lip, roll, Lip::Lower);
        assert_eq!(upper.place, lip.place);
        assert_eq!(lower.place, lip.place);
        for (y, x, pixel) in source.image.cells() {
            let (top, bottom) = (upper.image[(y, x)], lower.image[(y, x)]);
            assert_eq!(&top[..3], &pixel[..3]);
            assert_eq!(&bottom[..3], &pixel[..3]);
            let alpha = f64::from(bottom[3]) / 255.0;
            let both = f64::from(bottom[3]) + (1.0 - alpha) * f64::from(top[3]);
            assert!((both - f64::from(pixel[3])).abs() <= 1.0);
        }
        let hole = contact.opening(12.);
        assert!((hole.height() - 12.0).abs() < 1e-9);
    }
}
