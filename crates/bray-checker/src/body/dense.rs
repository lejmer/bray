use std::marker::PhantomData;

/// An identity numbered densely from zero within one body.
pub trait DenseIndex: Copy {
    /// Returns the identity's position.
    fn index(self) -> usize;

    /// Returns the identity at a position.
    fn from_index(index: usize) -> Self;
}

/// A fixed-size set of dense identities, stored as one bit each.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DenseSet<I> {
    words: Box<[u64]>,
    identity: PhantomData<I>,
}

impl<I: DenseIndex> DenseSet<I> {
    const WORD_BITS: usize = u64::BITS as usize;

    /// Creates an empty set for identities below `domain`.
    pub fn empty(domain: usize) -> Self {
        Self {
            words: vec![0; domain.div_ceil(Self::WORD_BITS)].into_boxed_slice(),
            identity: PhantomData,
        }
    }

    /// Returns whether the set contains `item`.
    pub fn contains(&self, item: I) -> bool {
        let (word, bit) = Self::position(item);

        self.words[word] & bit != 0
    }

    /// Adds `item`.
    pub fn insert(&mut self, item: I) {
        let (word, bit) = Self::position(item);

        self.words[word] |= bit;
    }

    /// Removes `item`.
    pub fn remove(&mut self, item: I) {
        let (word, bit) = Self::position(item);

        self.words[word] &= !bit;
    }

    /// Adds or removes `item`.
    pub fn set(&mut self, item: I, contained: bool) {
        if contained {
            self.insert(item);
        } else {
            self.remove(item);
        }
    }

    /// Adds every member of `other` and returns whether the set changed.
    pub fn union_with(&mut self, other: &Self) -> bool {
        assert_eq!(self.words.len(), other.words.len(), "dense sets of one body share their domain");

        let mut changed = false;

        for (word, added) in self.words.iter_mut().zip(&other.words) {
            let joined = *word | added;

            changed |= joined != *word;
            *word = joined;
        }

        changed
    }

    /// Iterates the members in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = I> + '_ {
        self.words.iter().enumerate().flat_map(|(index, word)| {
            let mut remaining = *word;

            std::iter::from_fn(move || {
                (remaining != 0).then(|| {
                    let bit = remaining.trailing_zeros() as usize;

                    remaining &= remaining - 1;

                    I::from_index(index * Self::WORD_BITS + bit)
                })
            })
        })
    }

    fn position(item: I) -> (usize, u64) {
        let index = item.index();

        (index / Self::WORD_BITS, 1 << (index % Self::WORD_BITS))
    }
}

#[cfg(test)]
mod tests {
    use super::{DenseIndex, DenseSet};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Item(usize);

    impl DenseIndex for Item {
        fn index(self) -> usize {
            self.0
        }

        fn from_index(index: usize) -> Self {
            Self(index)
        }
    }

    #[test]
    fn members_cross_word_boundaries_in_ascending_order() {
        let mut set = DenseSet::empty(130);

        for item in [129, 3, 64, 63] {
            set.insert(Item(item));
        }

        set.remove(Item(3));

        assert_eq!(set.iter().collect::<Vec<_>>(), [Item(63), Item(64), Item(129)]);
    }

    #[test]
    fn a_union_reports_whether_it_added_a_member() {
        let mut joined = DenseSet::empty(70);
        let mut added = DenseSet::empty(70);

        added.insert(Item(66));

        assert!(joined.union_with(&added));

        assert!(!joined.union_with(&added));

        assert!(joined.contains(Item(66)));
    }
}
