use std::{borrow::Borrow, cmp::Ordering, fmt, marker::PhantomData, mem, slice, vec};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::rank::{Places, settle};

/// A map in one sorted vector, for a few entries, as most maps of a character
/// have.
///
/// A `BTreeMap` is no faster with so few, and is compiled anew for each pair of
/// types, which costs the browser player 7 kB a pair.
#[derive(PartialEq, Eq)]
pub struct SortedMap<K, V>(Vec<(K, V)>);

type Entry<'a, K, V> = (&'a K, &'a V);

impl<K, V> SortedMap<K, V> {
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        self.0.retain_mut(|(key, value)| keep(key, value));
    }

    /// In the order of the keys, as every other iterator.
    pub fn iter(&self) -> Iter<'_, K, V> {
        self.0.iter().map(|(key, value)| (key, value))
    }

    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (&K, &mut V)> {
        self.0.iter_mut().map(|(key, value)| (&*key, value))
    }

    pub fn keys(&self) -> impl ExactSizeIterator<Item = &K> + DoubleEndedIterator {
        self.0.iter().map(|(key, _)| key)
    }

    pub fn values(&self) -> impl ExactSizeIterator<Item = &V> {
        self.0.iter().map(|(_, value)| value)
    }

    pub fn values_mut(&mut self) -> impl ExactSizeIterator<Item = &mut V> {
        self.0.iter_mut().map(|(_, value)| value)
    }
}

impl<K: Ord, V> SortedMap<K, V> {
    /// Where `key` is, or else where it belongs.
    fn find<Q: Ord + ?Sized>(&self, key: &Q) -> Result<usize, usize>
    where
        K: Borrow<Q>,
    {
        self.0.binary_search_by(|(held, _)| held.borrow().cmp(key))
    }

    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.find(key).ok().map(|at| &self.0[at].1)
    }

    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.find(key).ok().map(|at| &mut self.0[at].1)
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.find(key).is_ok()
    }

    /// Returns what `key` had.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let at = match self.0.last() {
            Some((last, _)) if *last >= key => self.find(&key),
            // Most maps are filled in order.
            _ => Err(self.len()),
        };
        match at {
            Ok(at) => Some(mem::replace(&mut self.0[at].1, value)),
            Err(at) => {
                self.0.insert(at, (key, value));
                None
            }
        }
    }

    /// Puts entries that were added in any order in theirs, and keeps the last
    /// one of each key.
    fn settle(&mut self) {
        if !self.0.is_sorted_by(|(a, _), (b, _)| a < b) {
            let len = self.len();
            let kept = settle(&mut self.0, len);
            self.0.truncate(kept);
        }
    }

    pub fn get_or_insert_with(&mut self, key: K, value: impl FnOnce() -> V) -> &mut V {
        let at = self.find(&key).unwrap_or_else(|at| {
            self.0.insert(at, (key, value()));
            at
        });
        &mut self.0[at].1
    }

    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        self.find(key).ok().map(|at| self.0.remove(at).1)
    }
}

impl<K: Ord, V> Places for Vec<(K, V)> {
    fn order(&self, a: usize, b: usize) -> Ordering {
        self[a].0.cmp(&self[b].0)
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.as_mut_slice().swap(a, b);
    }
}

pub type Iter<'a, K, V> =
    std::iter::Map<slice::Iter<'a, (K, V)>, fn(&'a (K, V)) -> Entry<'a, K, V>>;

impl<'a, K, V> IntoIterator for &'a SortedMap<K, V> {
    type Item = Entry<'a, K, V>;
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K, V> IntoIterator for SortedMap<K, V> {
    type Item = (K, V);
    type IntoIter = vec::IntoIter<(K, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<K, V> Default for SortedMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Clone + PartialEq, V: Clone> Clone for SortedMap<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }

    /// Allocates nothing when both have the same keys, as when one is copied to
    /// the other every frame.
    fn clone_from(&mut self, from: &Self) {
        self.0.truncate(from.len());
        let (over, new) = from.0.split_at(self.len());
        for ((key, value), (from_key, from_value)) in self.0.iter_mut().zip(over) {
            if key != from_key {
                key.clone_from(from_key);
            }
            value.clone_from(from_value);
        }
        self.0.extend_from_slice(new);
    }
}

impl<K: Ord, V> Extend<(K, V)> for SortedMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        self.0.extend(entries);
        self.settle();
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for SortedMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut map = Self::new();
        map.extend(entries);
        map
    }
}

impl<K: Ord, V, const N: usize> From<[(K, V); N]> for SortedMap<K, V> {
    fn from(entries: [(K, V); N]) -> Self {
        Self::from_iter(entries)
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for SortedMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self).finish()
    }
}

impl<K: Serialize, V: Serialize> Serialize for SortedMap<K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self)
    }
}

impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Deserialize<'de> for SortedMap<K, V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor<K, V>(PhantomData<(K, V)>);

        impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> de::Visitor<'de> for Visitor<K, V> {
            type Value = SortedMap<K, V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = SortedMap::new();
                while let Some(entry) = map.next_entry()? {
                    out.0.push(entry);
                }
                out.settle();
                Ok(out)
            }
        }

        deserializer.deserialize_map(Visitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn it_does_as_a_btree_map_does() {
        let mut ours = SortedMap::new();
        let mut theirs = BTreeMap::new();
        let mut bytes = crate::texture::tests::Bytes(1);
        for _ in 0..4000 {
            let [what, key, value] = std::array::from_fn(|_| bytes.next().unwrap());
            let key = key % 40;
            match what % 7 {
                0..=2 => assert_eq!(ours.insert(key, value), theirs.insert(key, value)),
                3 => assert_eq!(ours.remove(&key), theirs.remove(&key)),
                4 => assert_eq!(
                    ours.get_or_insert_with(key, || value),
                    theirs.entry(key).or_insert(value)
                ),
                5 => assert_eq!(ours.get_mut(&key), theirs.get_mut(&key)),
                _ if value < 20 => {
                    ours.retain(|key, _| key % 3 > 0);
                    theirs.retain(|key, _| key % 3 > 0);
                }
                _ => assert_eq!(ours.contains_key(&key), theirs.contains_key(&key)),
            }
            assert!(ours.iter().eq(&theirs));
        }
    }

    #[test]
    fn entries_in_any_order_are_put_in_theirs() {
        let mut bytes = crate::texture::tests::Bytes(2);
        for len in (0..80).chain([4000]) {
            let entries: Vec<_> = std::iter::from_fn(|| Some((bytes.next()?, bytes.next()?)))
                .take(len)
                .collect();
            let mut ours: SortedMap<_, _> = entries.iter().copied().collect();
            let mut theirs: BTreeMap<_, _> = entries.iter().copied().collect();
            assert!(ours.iter().eq(&theirs));
            ours.extend(entries.iter().map(|(key, value)| (*value, *key)));
            theirs.extend(entries.iter().map(|(key, value)| (*value, *key)));
            assert!(ours.iter().eq(&theirs));
        }
    }

    #[test]
    fn a_copy_to_the_same_keys_keeps_their_allocations() {
        let of = |entries: &[(&str, i32)]| -> SortedMap<String, i32> {
            let owned = entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), *value));
            owned.collect()
        };
        let from = of(&[("b", 1), ("a", 2)]);
        let mut to = of(&[("a", 3), ("b", 4)]);
        let kept: Vec<_> = to.keys().map(|key| key.as_ptr()).collect();
        to.clone_from(&from);
        assert_eq!(to, from);
        assert!(to.keys().map(|key| key.as_ptr()).eq(kept));

        for entries in [&[][..], &[("c", 5)], &[("a", 1), ("aa", 2), ("b", 3)]] {
            to.clone_from(&of(entries));
            assert_eq!(to, of(entries));
        }
    }

    #[test]
    fn it_reads_and_writes_as_a_map() {
        let json = r#"{"a":1,"b":2}"#;
        let map: SortedMap<String, i32> = serde_json::from_str(r#"{"b":3,"a":1,"b":2}"#).unwrap();
        assert_eq!(serde_json::to_string(&map).unwrap(), json);
        assert_eq!(format!("{map:?}"), r#"{"a": 1, "b": 2}"#);
    }
}
