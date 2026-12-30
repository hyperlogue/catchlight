/// A set of the numbers that index a list, as a mark for each of its places.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DenseSet {
    /// As long as its greatest member needs.
    marks: Vec<bool>,
    len: usize,
}

impl DenseSet {
    /// `false` when `index` was a member already.
    pub fn insert(&mut self, index: u32) -> bool {
        let index = index as usize;
        if self.marks.len() <= index {
            self.marks.resize(index + 1, false);
        }
        let new = !std::mem::replace(&mut self.marks[index], true);
        self.len += usize::from(new);
        new
    }

    #[must_use]
    pub fn contains(&self, index: u32) -> bool {
        self.marks.get(index as usize) == Some(&true)
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.marks.clear();
        self.len = 0;
    }

    /// Ascending.
    pub fn iter(&self) -> impl Iterator<Item = u32> {
        let marked = (0..).zip(&self.marks).filter(|(_, marked)| **marked);
        marked.map(|(index, _)| index)
    }
}

impl Extend<u32> for DenseSet {
    fn extend<I: IntoIterator<Item = u32>>(&mut self, indices: I) {
        for index in indices {
            self.insert(index);
        }
    }
}

impl FromIterator<u32> for DenseSet {
    fn from_iter<I: IntoIterator<Item = u32>>(indices: I) -> Self {
        let mut set = Self::default();
        set.extend(indices);
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_what_was_inserted_once_and_in_order() {
        let mut set = DenseSet::from_iter([5, 0, 5]);
        assert!(set.insert(2));
        assert!(!set.insert(0));
        assert_eq!(set.iter().collect::<Vec<_>>(), [0, 2, 5]);
        assert_eq!(set.len(), 3);
        assert!(set.contains(5) && !set.contains(4) && !set.contains(6));
        assert_eq!(set, DenseSet::from_iter([2, 5, 0]));
        set.clear();
        assert!(set.is_empty() && !set.contains(0));
        assert_eq!(set, DenseSet::default());
    }
}
