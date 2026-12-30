use std::{cmp::Ordering, mem};

/// Sorts `items` by the rank of each. Those of the same rank keep their order.
pub fn sort_by_rank<T>(items: &mut [T], rank: impl Fn(&T) -> u64) {
    if items.is_sorted_by_key(&rank) {
        return;
    }
    let ranks = items.iter().map(rank);
    let mut from: Vec<_> = ranks.zip(0..).collect();
    sort(&mut from, |(a, _), (b, _)| a > b);
    arrange(&mut from, |a, b| items.swap(a, b));
}

/// Items that are compared and swapped by their places, which is compiled once
/// whatever they are.
pub trait Places {
    fn order(&self, a: usize, b: usize) -> Ordering;
    fn swap(&mut self, a: usize, b: usize);
}

/// Puts so many `items` in order, and after them all but the last of those that
/// are equal. How many are before.
pub fn settle(items: &mut dyn Places, len: usize) -> usize {
    let mut from: Vec<_> = (0..len).map(|at| (0, at)).collect();
    sort(&mut from, |(_, a), (_, b)| items.order(a, b).is_gt());
    arrange(&mut from, |a, b| items.swap(a, b));
    let mut kept = 0;
    for at in 0..len {
        if at + 1 == len || items.order(at, at + 1).is_ne() {
            items.swap(kept, at);
            kept += 1;
        }
    }
    kept
}

/// Sorts by merging. Equal ones keep their order.
///
/// The standard library's sorts take 5 kB of the browser player for each type
/// and order, and are no faster with the few hundred there are in a frame.
fn sort<T: Copy>(items: &mut Vec<T>, is_after: impl Fn(T, T) -> bool) {
    let mut from = items.clone();
    let mut run = 1;
    while run < items.len() {
        mem::swap(items, &mut from);
        for (to, from) in items.chunks_mut(2 * run).zip(from.chunks(2 * run)) {
            let (mut a, mut b) = from.split_at(run.min(from.len()));
            for item in to {
                let is_a = b.is_empty() || !a.is_empty() && !is_after(a[0], b[0]);
                let next = if is_a { &mut a } else { &mut b };
                (*item, *next) = (next[0], &next[1..]);
            }
        }
        run *= 2;
    }
}

/// Swaps items until each place has the one that `from` has for it.
fn arrange(from: &mut [(u64, usize)], mut swap: impl FnMut(usize, usize)) {
    for first in 0..from.len() {
        let mut to = first;
        loop {
            let next = mem::replace(&mut from[to].1, to);
            // One that is where it belongs, or that the last swap left there.
            if next == to || next == first {
                break;
            }
            swap(to, next);
            to = next;
        }
    }
}

/// The place of `value` in the order of [`f32::total_cmp`].
#[must_use]
pub const fn rank(value: f32) -> u32 {
    let bits = value.to_bits();
    if value.is_sign_negative() {
        !bits
    } else {
        bits | 1 << 31
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_sort_as_the_standard_library_sorts_them() {
        let mut bytes = crate::texture::tests::Bytes(7);
        for len in 0..200 {
            let few = [1, 4, 255][len % 3];
            let mut ours: Vec<_> = bytes
                .by_ref()
                .take(len)
                .enumerate()
                .map(|(at, byte)| (byte % few, at.to_string()))
                .collect();
            let mut theirs = ours.clone();
            sort_by_rank(&mut ours, |(rank, _)| (*rank).into());
            theirs.sort_by_key(|(rank, _)| *rank);
            assert_eq!(ours, theirs);
        }
    }

    #[test]
    fn numbers_rank_in_their_total_order() {
        let ordered = [
            -f32::NAN,
            f32::NEG_INFINITY,
            -2.0,
            -1e-40,
            -0.0,
            0.0,
            1e-40,
            0.5,
            f32::INFINITY,
            f32::NAN,
        ];
        assert!(ordered.is_sorted_by(|a, b| a.total_cmp(b).is_lt()));
        assert!(ordered.is_sorted_by(|a, b| rank(*a) < rank(*b)));
    }
}
