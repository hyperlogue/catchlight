use super::filter::{self, Edge};
use crate::grid::{Grid, Mask};

#[must_use]
pub fn cross() -> Mask {
    diamond(1)
}

fn diamond(r: usize) -> Mask {
    Grid::from_fn(2 * r + 1, 2 * r + 1, |y, x| {
        y.abs_diff(r) + x.abs_diff(r) <= r
    })
}

#[must_use]
pub fn square(n: usize) -> Mask {
    rect(n, n)
}

#[must_use]
pub fn rect(h: usize, w: usize) -> Mask {
    Grid::new(h, w, true)
}

#[must_use]
pub fn disk(r: usize) -> Mask {
    Grid::from_fn(2 * r + 1, 2 * r + 1, |y, x| {
        y.abs_diff(r).pow(2) + x.abs_diff(r).pow(2) <= r * r
    })
}

/// `OpenCV`'s elliptic element, a little fuller than [`disk`].
#[must_use]
pub fn ellipse(r: usize) -> Mask {
    let reach = |y: usize| ((r * r - y.abs_diff(r).pow(2)) as f64).sqrt();
    Grid::from_fn(2 * r + 1, 2 * r + 1, |y, x| {
        x.abs_diff(r) as f64 <= reach(y).round_ties_even()
    })
}

fn repeat(
    mask: &Mask,
    structure: &Mask,
    iterations: usize,
    step: impl Fn(&Mask, &Mask) -> Mask,
) -> Mask {
    if iterations > 1 && *structure == cross() {
        return step(mask, &diamond(iterations));
    }
    (0..iterations).fold(mask.clone(), |mask, _| step(&mask, structure))
}

#[must_use]
pub fn dilate(mask: &Mask, structure: &Mask, iterations: usize) -> Mask {
    repeat(mask, structure, iterations, |mask, structure| {
        let before = ((structure.h() - 1) / 2, (structure.w() - 1) / 2);
        let turned = filter::flipped(structure);
        filter::footprint(mask, &turned, before, Edge::Constant, |a, b| a | b)
    })
}

#[must_use]
pub fn erode(mask: &Mask, structure: &Mask, iterations: usize) -> Mask {
    repeat(mask, structure, iterations, |mask, structure| {
        let before = (structure.h() / 2, structure.w() / 2);
        filter::footprint(mask, structure, before, Edge::Constant, |a, b| a & b)
    })
}

#[must_use]
pub fn open(mask: &Mask, structure: &Mask, iterations: usize) -> Mask {
    dilate(&erode(mask, structure, iterations), structure, iterations)
}

#[must_use]
pub fn close(mask: &Mask, structure: &Mask, iterations: usize) -> Mask {
    erode(&dilate(mask, structure, iterations), structure, iterations)
}

#[must_use]
pub fn dilate_1d(mask: &[bool], iterations: usize) -> Vec<bool> {
    dilate(&filter::line(mask), &rect(1, 3), iterations).into_data()
}

#[must_use]
pub fn open_1d(mask: &[bool], size: usize) -> Vec<bool> {
    open(&filter::line(mask), &rect(1, size), 1).into_data()
}

#[must_use]
pub fn close_1d(mask: &[bool], size: usize) -> Vec<bool> {
    close(&filter::line(mask), &rect(1, size), 1).into_data()
}

#[must_use]
pub fn propagate(seed: &Mask, within: &Mask, structure: &Mask) -> Mask {
    assert_eq!(seed.shape(), within.shape());
    let (centre_y, centre_x) = (structure.h() / 2, structure.w() / 2);
    let steps: Vec<(isize, isize)> = structure
        .points()
        .iter()
        .map(|&(y, x)| {
            (
                y as isize - centre_y as isize,
                x as isize - centre_x as isize,
            )
        })
        .collect();
    let mut out = seed.clone();
    let mut open = seed.points();
    while let Some((y, x)) = open.pop() {
        for &(dy, dx) in &steps {
            let (Some(y), Some(x)) = (y.checked_add_signed(dy), x.checked_add_signed(dx)) else {
                continue;
            };
            if y < out.h() && x < out.w() && within[(y, x)] && !out[(y, x)] {
                out[(y, x)] = true;
                open.push((y, x));
            }
        }
    }
    out
}

#[must_use]
pub fn fill_holes(mask: &Mask) -> Mask {
    let (h, w) = mask.shape();
    let outside = mask.not();
    let rim = Grid::from_fn(h, w, |y, x| {
        (y == 0 || x == 0 || y + 1 == h || x + 1 == w) && outside[(y, x)]
    });
    propagate(&rim, &outside, &cross()).not()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(rows: &[&str]) -> Mask {
        Grid::from_fn(rows.len(), rows[0].len(), |y, x| {
            rows[y].as_bytes()[x] == b'#'
        })
    }

    fn corner_cut() -> Mask {
        Grid::from_fn(5, 7, |y, x| (y, x) != (0, 6))
    }

    #[test]
    fn even_structures_are_off_centre() {
        let dot = Grid::from_fn(5, 7, |y, x| (y, x) == (2, 3));
        assert_eq!(
            dilate(&dot, &rect(2, 4), 1),
            mask(&[".......", ".####..", ".####..", ".......", "......."])
        );
        assert_eq!(
            erode(&corner_cut(), &rect(2, 4), 1),
            mask(&[".......", "..###..", "..####.", "..####.", "..####."])
        );
    }

    #[test]
    fn iterations_and_borders() {
        let dot = Grid::from_fn(5, 7, |y, x| (y, x) == (2, 3));
        assert_eq!(
            dilate(&dot, &cross(), 2),
            mask(&["...#...", "..###..", ".#####.", "..###..", "...#..."])
        );
        assert_eq!(
            erode(&corner_cut(), &cross(), 2),
            mask(&[".......", ".......", "..###..", ".......", "......."])
        );
        assert_eq!(
            close(&corner_cut(), &disk(1), 1),
            mask(&[".......", ".#####.", ".#####.", ".#####.", "......."])
        );
    }

    #[test]
    fn lines() {
        let line = mask(&[".##.####..#"]).into_data();
        assert_eq!(dilate_1d(&line, 2), vec![true; 11]);
        assert_eq!(open_1d(&line, 4), mask(&["....####..."]).into_data());
        assert_eq!(close_1d(&line, 4), mask(&["..########."]).into_data());
    }

    #[test]
    fn flooding() {
        let ring = mask(&["###..", "#.#.#", "####."]);
        assert_eq!(fill_holes(&ring), mask(&["###..", "###.#", "####."]));
        let seed = mask(&["#....", ".....", "....#"]);
        assert_eq!(
            propagate(&seed, &ring, &cross()),
            mask(&["###..", "#.#.#", "#####"])
        );
        let split = mask(&["##...", "..#..", "....."]);
        assert_eq!(propagate(&seed, &split, &square(3)).count(), 4);
    }
}
