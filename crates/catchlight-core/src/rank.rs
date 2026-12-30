/// Sorts `items` by the rank of each. Those of the same rank keep their order.
///
/// The standard library's sorts are compiled anew for each type and order, and
/// each time cost the browser player 4 kB.
pub fn sort_by_rank<T>(items: &mut [T], rank: impl Fn(&T) -> u64) {
    if items.is_sorted_by_key(&rank) {
        return;
    }
    let mut from: Vec<_> = (0..)
        .zip(&*items)
        .map(|(at, item)| (rank(item), at))
        .collect();
    from.sort_unstable();
    for first in 0..items.len() {
        let mut to = first;
        loop {
            let next = std::mem::replace(&mut from[to].1, to);
            // One that is where it belongs, or that the last swap left there.
            if next == to || next == first {
                break;
            }
            items.swap(to, next);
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
