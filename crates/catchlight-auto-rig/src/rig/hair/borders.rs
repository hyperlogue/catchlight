//! Moves the borders between pieces of hair onto lines drawn near them.

use super::paths::{NONE, distance};
use crate::grid::{Grid, Window};
use crate::ops::{filter, sample};

/// How much of its depth a slim piece is sure of.
const SURE: f64 = 0.6;
/// Ink too faint for a line, and what a pixel costs against a full line.
const FAINT: f64 = 0.1;
const PLAIN: f64 = 0.02;

/// For each cell the one whose name it takes. A border moves up to `reach`
/// cells to a line, and keeps its place where none is near, as do the cells
/// `held` names. `windows` are those of the names.
pub fn onto_lines(
    names: &Grid<u32>,
    windows: &[Option<Window>],
    ink: &Grid<f64>,
    reach: f64,
    held: impl Fn((usize, usize)) -> bool,
) -> Grid<usize> {
    let mut lead = names.map(|_| None);
    for (i, window) in windows.iter().enumerate() {
        let Some(window) = window.map(|window| window.grown(1, names.shape())) else {
            continue;
        };
        let names = names.crop(window);
        let own = names.map(|&name| name as usize == i + 1);
        let others = names.zip(&own, |&name, &own| name > 0 && !own);
        let deep = if others.any() {
            sample::distance(&others.not())
        } else {
            names.map(|_| f64::INFINITY)
        };
        let deep = deep.zip(&own, |&deep, &own| if own { deep } else { 0.0 });
        let around = 2 * reach as usize + 1;
        let most = filter::maximum(&deep, (around, around));
        for (y, x) in own.points() {
            let at = (window.y0 + y, window.x0 + x);
            let deep = deep[(y, x)];
            if held(at) {
                lead[at] = Some(0.0);
            } else if deep > reach.min(SURE * most[(y, x)]) {
                lead[at] = Some(PLAIN * (reach - deep).max(0.0));
            }
        }
    }
    let ink = ink.data();
    let (far, from) = distance(
        &names.map(|&name| name > 0),
        |at| PLAIN + (ink[at] - FAINT).max(0.0),
        |at| lead.data()[at],
    );
    let mut order: Vec<usize> = (0..from.len()).collect();
    order.sort_by(|&a, &b| far.data()[a].total_cmp(&far.data()[b]));
    let mut taken = Grid::from_fn(names.h(), names.w(), |y, x| y * names.w() + x);
    for at in order {
        if from[at] != NONE {
            taken.data_mut()[at] = taken.data()[from[at]];
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two pieces side by side, the left one up to `border`, and the border
    /// once it has moved, row by row.
    fn moved(border: usize, ink: impl Fn(usize, usize) -> f64) -> Vec<usize> {
        let names = Grid::from_fn(40, 60, |_, x| if x < border { 1 } else { 2 });
        let window = |x0, x1| {
            Some(Window {
                y0: 0,
                y1: 40,
                x0,
                x1,
            })
        };
        let windows = [window(0, border), window(border, 60)];
        let ink = Grid::from_fn(40, 60, ink);
        let taken = onto_lines(&names, &windows, &ink, 12.0, |_| false);
        let name = taken.map(|&from| names.data()[from]);
        (0..40)
            .map(|y| (0..60).filter(|&x| name[(y, x)] == 1).count())
            .collect()
    }

    #[test]
    fn a_border_moves_to_the_line_beside_it_and_stays_put_without_one() {
        assert!(moved(30, |_, _| 0.0).iter().all(|&x| x == 30));
        for line in [24, 36] {
            let border = moved(30, |_, x| if x == line { 0.9 } else { 0.0 });
            assert!(border.iter().all(|x| x.abs_diff(line) <= 1), "{border:?}");
        }
        // Too far off, or too faint.
        let far = moved(30, |_, x| if x == 48 { 0.9 } else { 0.0 });
        let faint = moved(30, |_, x| if x == 34 { 0.1 } else { 0.0 });
        assert!(far.iter().chain(&faint).all(|&x| x == 30));
    }

    #[test]
    fn a_slim_piece_keeps_its_middle_beside_a_line() {
        let border = moved(8, |_, x| if x == 2 { 0.9 } else { 0.0 });
        assert!(border.iter().all(|&x| x > 2), "{border:?}");
    }
}
