use glam::{DVec2, dvec2};

use super::layers::Layer;
use crate::grid::{Grid, Rgba8};
use crate::ops::math::smoothstep;
use crate::ops::{filter, sample};

/// How far along its lock hair swings freely.
const FREE: f64 = 0.3;

/// A grey picture over a layer of hair that says how far along its lock each
/// place is, from black where the head holds it to white at the tip. Each cell
/// holds the trust and the grey times the trust, so unpainted cells carry no
/// grey.
#[derive(Debug, Clone)]
pub struct Map {
    field: Grid<[f64; 2]>,
    origin: DVec2,
    scale: DVec2,
}

impl Map {
    pub fn new(layer: &Layer, rgba: &Rgba8, radius: f64) -> Self {
        let [x, y, w, h] = layer.place;
        let cells = |span: f64| (span / radius * 32.).ceil().clamp(1., 512.) as usize;
        let (rows, cols) = (cells(h).min(rgba.h()), cells(w).min(rgba.w()));
        let mut sums = Grid::new(rows, cols, [0.; 3]);
        for (j, i, &[grey, _, _, alpha]) in rgba.cells() {
            let trust = f64::from(alpha) / 255.;
            let cell = &mut sums[(j * rows / rgba.h(), i * cols / rgba.w())];
            cell[0] += trust;
            cell[1] += f64::from(grey) / 255. * trust;
            cell[2] += 1.;
        }
        Self {
            field: sums.map(|v| [v[0] / v[2], v[1] / v[2]]),
            origin: dvec2(x, y),
            scale: dvec2(cols as f64 / w, rows as f64 / h),
        }
    }

    /// 0 for hair that keeps still at `p`, 1 where it swings freely or the map
    /// says nothing.
    pub fn share(&self, p: DVec2) -> f64 {
        self.along(p, FREE)
    }

    /// 0 for hair that keeps still at `p`, rising to 1 at the tip of its lock.
    /// Slower than `share`, so that a lock leans off its root without a kink.
    pub fn reach(&self, p: DVec2) -> f64 {
        self.along(p, 1.)
    }

    fn along(&self, p: DVec2, free: f64) -> f64 {
        let cell = (p - self.origin) * self.scale - 0.5;
        let [trust, grey] = sample::at_rgb(&self.field, cell.y, cell.x, filter::Edge::Nearest);
        1. - trust * (1. - smoothstep(grey / trust.max(1e-6) / free))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_holds_hair_still_and_an_unpainted_map_changes_nothing() {
        let layer = Layer::new(
            "back hair",
            [100., 50., 40., 80.],
            Rgba8::new(80, 40, [0; 4]),
        );
        let ramp = Rgba8::from_fn(80, 40, |y, _| {
            let grey = (y * 255 / 79) as u8;
            [grey, grey, grey, 255]
        });
        let map = Map::new(&layer, &ramp, 40.);
        for (y, share) in [(50., 0.), (62., 0.5), (76., 1.), (130., 1.)] {
            assert!((map.share(dvec2(120., y)) - share).abs() < 0.06, "{y}");
        }
        let blank = Map::new(&layer, &Rgba8::new(80, 40, [0; 4]), 40.);
        assert_eq!(blank.share(dvec2(120., 50.)), 1.);
    }
}
