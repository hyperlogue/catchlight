//! The flap a lock goes on as beneath the hair that covers it, so that no
//! hole opens where the two part.

use super::paths::distance;
use crate::grid::{Gray, Grid, Mask};
use crate::ops::cv::{self, Border as Edge};
use crate::ops::math::smoothstep;

/// How much a flap widens at most from cell to cell along the border, where
/// the hair runs into what covers it.
const WIDENS: f64 = 1.6;
/// How far from its outline a flap needs no more smoothing, in cells.
const OUT: f64 = 8.0;

/// How far a lock goes out from each cell of its border at most, and how
/// squarely its hair runs into the border there.
pub struct Border {
    pub cells: Mask,
    pub most: Grid<f64>,
    pub crossing: Grid<f64>,
    /// How much the flap widens from cell to cell where the hair runs along
    /// the border.
    pub widens: f64,
    /// The flap is this wide right from the start, against cracks.
    pub least: f64,
}

impl Border {
    /// How far inside the flap's outline each cell lies, in cells. The flap
    /// ends halfway across its cover, and slims down towards the place where
    /// the cover leaves the lock.
    pub fn flap(&self, cover: &Mask, gap: &Grid<f64>, near: &Grid<(usize, usize)>) -> Grid<f64> {
        let (h, w) = cover.shape();
        let mut deep = Grid::new(h, w, f64::INFINITY);
        for (y, x, &gap) in gap.cells() {
            if gap > 0.0 && !cover[(y, x)] {
                let deep = &mut deep[near[(y, x)]];
                *deep = gap.min(*deep);
            }
        }
        let half = deep.zip(&self.most, |&deep, &most| most.min(0.5 * (deep - 1.0)));
        let widens = |at: usize| {
            let through = smoothstep((self.crossing.data()[at] - 0.35) / 0.5);
            self.widens + (WIDENS - self.widens) * through
        };
        let (far, _) = distance(&self.cells, widens, |at| Some(half.data()[at]));
        let far = far.zip(&half, |&far, &half| far.max(half.min(self.least)));
        // Without the steps of the cells.
        let on = self.cells.to_gray();
        let sum = Gray::from_fn(h, w, |y, x| {
            if self.cells[(y, x)] {
                far[(y, x)] as f32
            } else {
                0.0
            }
        });
        let blur = |of: &Gray| cv::gaussian_blur(of, 2.0, Edge::Reflect101);
        let [sum, on] = [&sum, &on].map(blur);
        let deep = Gray::from_fn(h, w, |y, x| {
            let from = near[(y, x)];
            let deep = if gap[(y, x)] == 0.0 {
                OUT
            } else if self.cells[from] {
                f64::from(1.0 + sum[from] / on[from]) - gap[(y, x)]
            } else {
                -OUT
            };
            deep.clamp(-OUT, OUT) as f32
        });
        // Cells next to each other may lie nearest to places far apart.
        let even = blur(&deep);
        deep.zip(&even, |&deep, &even| {
            let rim = 1.0 - smoothstep((f64::from(deep.abs().max(even.abs())) - 0.5 * OUT) / 2.0);
            f64::from(deep) * (1.0 - rim) + f64::from(even) * rim
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flap_ends_halfway_across_its_cover_and_slims_down_where_that_leaves() {
        // A lock ends at its twentieth column. Its cover is 30 cells wide and
        // from the fortieth row on narrows down to nothing.
        let (h, w) = (80, 80);
        let wide = |y: usize| 30.min(70_usize.saturating_sub(y));
        let border = Border {
            cells: Mask::from_fn(h, w, |y, x| x == 19 && y < 70),
            most: Grid::new(h, w, 100.0),
            crossing: Grid::new(h, w, 1.0),
            widens: 0.5,
            least: 1.0,
        };
        let cover = Mask::from_fn(h, w, |y, x| x > 19 && x <= 19 + wide(y));
        let gap = Grid::from_fn(h, w, |_, x| x.saturating_sub(19) as f64);
        let near = Grid::from_fn(h, w, |y, x| (y, x.min(19)));
        let flap = border.flap(&cover, &gap, &near);
        let reaches = |y: usize| (20..w).take_while(|&x| flap[(y, x)] > 0.0).count();
        assert!((13..=17).contains(&reaches(20)), "{}", reaches(20));
        assert!((3..=7).contains(&reaches(60)), "{}", reaches(60));
        assert_eq!(reaches(76), 0);
    }
}
