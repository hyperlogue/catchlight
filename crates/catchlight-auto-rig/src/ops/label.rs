use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;

use super::math::argmax;
use crate::grid::{Grid, Mask, Real, Window};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    pub map: Grid<u32>,
    pub count: usize,
}

#[must_use]
pub fn runs(line: &[bool]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(skip) = line[at..].iter().position(|&set| set) {
        let start = at + skip;
        at = line[start..]
            .iter()
            .position(|&set| !set)
            .map_or(line.len(), |len| start + len);
        out.push(start..at);
    }
    out
}

/// The one that stands for all that are joined to `i`.
pub const fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

#[must_use]
pub fn label(mask: &Mask, eight: bool) -> Labels {
    let reach = usize::from(eight);
    let mut found: Vec<(usize, Range<usize>)> = Vec::new();
    let mut parent = Vec::new();
    let mut above = 0..0;
    for y in 0..mask.h() {
        let start = found.len();
        let mut next = above.start;
        for run in runs(mask.row(y)) {
            let id = found.len();
            parent.push(id);
            while next < above.end && found[next].1.end + reach <= run.start {
                next += 1;
            }
            let mut other = next;
            while other < above.end && found[other].1.start < run.end + reach {
                let (a, b) = (root(&mut parent, id), root(&mut parent, other));
                parent[a.max(b)] = a.min(b);
                other += 1;
            }
            found.push((y, run));
        }
        above = start..found.len();
    }
    let mut map = Grid::new(mask.h(), mask.w(), 0);
    let mut names = vec![0_u32; found.len()];
    let mut count = 0;
    for (id, (y, run)) in found.into_iter().enumerate() {
        let root = root(&mut parent, id);
        if root == id {
            count += 1;
            names[id] = count;
        }
        map.row_mut(y)[run].fill(names[root]);
    }
    Labels {
        map,
        count: count as usize,
    }
}

impl Labels {
    fn accumulate<T, U>(&self, values: &Grid<T>, zero: U, mut add: impl FnMut(&mut U, &T)) -> Vec<U>
    where
        U: Clone,
    {
        assert_eq!(self.map.shape(), values.shape());
        let mut out = vec![zero; self.count + 1];
        for (&label, value) in self.map.data().iter().zip(values.data()) {
            add(&mut out[label as usize], value);
        }
        out.split_off(1)
    }

    #[must_use]
    pub fn areas(&self) -> Vec<usize> {
        self.accumulate(&self.map, 0, |area, _| *area += 1)
    }

    #[must_use]
    pub fn counts(&self, mask: &Mask) -> Vec<usize> {
        self.accumulate(mask, 0, |count, &set| *count += usize::from(set))
    }

    #[must_use]
    pub fn sums<T: Real>(&self, values: &Grid<T>) -> Vec<f64> {
        self.accumulate(values, 0.0, |sum, value| *sum += value.to_f64())
    }

    #[must_use]
    pub fn windows(&self) -> Vec<Window> {
        self.bounds(|_, _| true).into_iter().flatten().collect()
    }

    #[must_use]
    pub fn windows_within(&self, mask: &Mask) -> Vec<Option<Window>> {
        self.bounds(|y, x| mask[(y, x)])
    }

    fn bounds(&self, keep: impl Fn(usize, usize) -> bool) -> Vec<Option<Window>> {
        let mut out: Vec<Option<Window>> = vec![None; self.count];
        for (y, x, &label) in self.map.cells() {
            if label > 0 && keep(y, x) {
                let held = out[label as usize - 1].get_or_insert(Window {
                    y0: y,
                    y1: y + 1,
                    x0: x,
                    x1: x + 1,
                });
                held.y1 = y + 1;
                held.x0 = held.x0.min(x);
                held.x1 = held.x1.max(x + 1);
            }
        }
        out
    }

    #[must_use]
    pub fn mask(&self, label: usize) -> Mask {
        self.mask_where(|found| found == label)
    }

    #[must_use]
    pub fn mask_of(&self, labels: &[usize]) -> Mask {
        self.mask_where(|found| labels.contains(&found))
    }

    pub fn mask_where(&self, keep: impl FnMut(usize) -> bool) -> Mask {
        let mut kept = vec![false];
        kept.extend((1..=self.count).map(keep));
        self.map.map(|&label| kept[label as usize])
    }

    #[must_use]
    pub fn touched(&self, seed: &Mask) -> Vec<usize> {
        self.counts(seed)
            .into_iter()
            .zip(1..)
            .filter_map(|(count, label)| (count > 0).then_some(label))
            .collect()
    }
}

/// Gives each cell of `within` to the label with the easiest way to it: where
/// the hardest cell to pass, by `toll`, is the least, then the shortest. Labels
/// so meet in narrow or barred places.
#[must_use]
pub fn claim(seeds: &Grid<u32>, toll: &Grid<u32>, within: &Mask) -> Grid<u32> {
    let mut map = seeds.clone();
    let far = (u32::MAX, u32::MAX);
    let mut cost = seeds.map(|&seed| if seed > 0 { (0, 0) } else { far });
    let starts = seeds.map(|&seed| seed > 0).points();
    let mut open: BinaryHeap<_> = starts.into_iter().map(|at| Reverse(((0, 0), at))).collect();
    while let Some(Reverse((here, (y, x)))) = open.pop() {
        if here > cost[(y, x)] {
            continue;
        }
        let beside = [
            (y.wrapping_sub(1), x),
            (y + 1, x),
            (y, x.wrapping_sub(1)),
            (y, x + 1),
        ];
        for at in beside {
            if at.0 >= map.h() || at.1 >= map.w() || !within[at] {
                continue;
            }
            let there = (here.0.max(toll[at]), here.1 + 1);
            if there < cost[at] {
                cost[at] = there;
                map[at] = map[(y, x)];
                open.push(Reverse((there, at)));
            }
        }
    }
    map
}

#[must_use]
pub fn largest(mask: &Mask) -> Mask {
    let labels = label(mask, false);
    if labels.count == 0 {
        return labels.mask(0);
    }
    labels.mask(1 + argmax(&labels.areas()))
}

#[must_use]
pub fn touching(mask: &Mask, seed: &Mask) -> Mask {
    let labels = label(mask, false);
    let hit = labels.counts(seed);
    labels.mask_where(|label| hit[label - 1] > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(rows: &[&str]) -> Mask {
        Grid::from_fn(rows.len(), rows[0].len(), |y, x| {
            rows[y].as_bytes()[x] == b'#'
        })
    }

    fn pieces() -> Mask {
        mask(&["..#.#", "#.#.#", "#.###", ".#..."])
    }

    #[test]
    fn labels_follow_raster_order() {
        let four = label(&pieces(), false);
        assert_eq!(four.count, 3);
        assert_eq!(
            four.map.data(),
            [0, 0, 1, 0, 1, 2, 0, 1, 0, 1, 2, 0, 1, 1, 1, 0, 3, 0, 0, 0]
        );
        assert_eq!(label(&pieces(), true).count, 1);
    }

    #[test]
    fn measures() {
        let labels = label(&pieces(), false);
        assert_eq!(labels.areas(), [7, 2, 1]);
        let values = Grid::from_fn(4, 5, |y, x| (y * 5 + x) as f32);
        assert_eq!(labels.sums(&values), [61.0, 15.0, 16.0]);
        let window = |y0, y1, x0, x1| Window { y0, y1, x0, x1 };
        assert_eq!(
            labels.windows(),
            [window(0, 3, 2, 5), window(1, 3, 0, 1), window(3, 4, 1, 2)]
        );
        let low = Grid::from_fn(4, 5, |y, _| y == 2);
        assert_eq!(
            labels.windows_within(&low),
            [Some(window(2, 3, 2, 5)), Some(window(2, 3, 0, 1)), None]
        );
        assert_eq!(labels.counts(&low), [3, 1, 0]);
        assert_eq!(labels.touched(&low), [1, 2]);
        assert_eq!(labels.mask_of(&[2, 3]).points(), [(1, 0), (2, 0), (3, 1)]);
    }

    #[test]
    fn labels_meet_where_it_is_hardest_to_pass() {
        let row = |cells: [u32; 7]| Grid::from_vec(1, 7, cells.to_vec()).unwrap();
        let (seeds, toll) = (row([1, 0, 0, 0, 0, 2, 0]), row([0, 9, 1, 1, 1, 0, 0]));
        let claimed = claim(&seeds, &toll, &mask(&["######."]));
        assert_eq!(claimed.data(), [1, 1, 2, 2, 2, 2, 0]);
    }

    #[test]
    fn picking_components() {
        assert_eq!(largest(&pieces()).count(), 7);
        assert_eq!(largest(&mask(&["#.#"])), mask(&["#.."]));
        assert!(!largest(&mask(&["..."])).any());
        let seed = mask(&[".....", "##...", ".....", "....."]);
        assert_eq!(touching(&pieces(), &seed).points(), [(1, 0), (2, 0)]);
        assert_eq!(runs(&[true, false, true, true]), [0..1, 2..4]);
    }
}
