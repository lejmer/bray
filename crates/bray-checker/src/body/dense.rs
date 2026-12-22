use std::marker::PhantomData;
use std::ops::Range;

use super::shared::SharedList;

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

    /// Returns whether the set has no members.
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|word| *word == 0)
    }

    /// Removes every member.
    pub fn clear(&mut self) {
        self.words.fill(0);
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
        union_words(&mut self.words, &other.words)
    }

    /// Removes every member that `other` doesn't contain.
    pub fn intersect_with(&mut self, other: &Self) {
        for (word, kept) in self.words.iter_mut().zip(&other.words) {
            *word &= kept;
        }
    }

    /// Removes every member that `other` contains.
    pub fn subtract(&mut self, other: &Self) {
        for (word, removed) in self.words.iter_mut().zip(&other.words) {
            *word &= !removed;
        }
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

/// One set of dense identities for each of a fixed number of rows. Copies share the rows in which they are the same.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DenseRows<I> {
    words: SharedList<u64>,
    row_words: usize,
    identity: PhantomData<I>,
}

impl<I: DenseIndex> DenseRows<I> {
    /// How many rows copies share together.
    const SHARED_ROWS: usize = 16;

    /// Creates an empty set for each row, for identities below `domain`.
    pub(super) fn empty(rows: usize, domain: usize) -> Self {
        let row_words = domain.div_ceil(DenseSet::<I>::WORD_BITS);

        Self {
            words: SharedList::filled(0, rows * row_words, (Self::SHARED_ROWS * row_words).max(1)),
            row_words,
            identity: PhantomData,
        }
    }

    /// Returns whether the set of a row contains `item`.
    pub(super) fn contains(&self, row: usize, item: I) -> bool {
        let (word, bit) = DenseSet::position(item);

        self.words[row * self.row_words + word] & bit != 0
    }

    /// Adds the members of a row to `into`.
    pub(super) fn add_row_to(&self, row: usize, into: &mut DenseSet<I>) {
        union_words(&mut into.words, self.row(row));
    }

    /// Adds every member of `added` to a row.
    pub(super) fn add_to_row(&mut self, row: usize, added: &DenseSet<I>) {
        if !includes_words(self.row(row), &added.words) {
            union_words(self.row_mut(row), &added.words);
        }
    }

    /// Removes every member of a row.
    pub(super) fn clear_row(&mut self, row: usize) {
        if self.row(row).iter().any(|word| *word != 0) {
            self.row_mut(row).fill(0);
        }
    }

    /// Removes `item` from every row.
    pub(super) fn remove(&mut self, item: I) {
        let (word, bit) = DenseSet::position(item);

        let row_words = self.row_words;

        self.words.change_parts(
            |rows| rows.iter().skip(word).step_by(row_words).any(|held| held & bit != 0),
            |rows| {
                for held in rows.iter_mut().skip(word).step_by(row_words) {
                    *held &= !bit;
                }
            },
        );
    }

    /// Adds every member of each row of `other` to the same row and returns whether some row changed.
    pub(super) fn union_with(&mut self, other: &Self) -> bool {
        self.words.join_with(&other.words, includes_words, |words, added| {
            union_words(words, added);
        })
    }

    fn row(&self, row: usize) -> &[u64] {
        self.words.slice(self.row_range(row))
    }

    fn row_mut(&mut self, row: usize) -> &mut [u64] {
        self.words.slice_mut(self.row_range(row))
    }

    const fn row_range(&self, row: usize) -> Range<usize> {
        row * self.row_words..(row + 1) * self.row_words
    }
}

/// Whether one set has every member of another one.
fn includes_words(words: &[u64], other: &[u64]) -> bool {
    assert_eq!(words.len(), other.len(), "dense sets of one body share their domain");

    words.iter().zip(other).all(|(word, other)| other & !word == 0)
}

/// Adds the members of one set to another and returns whether it changed.
fn union_words(words: &mut [u64], added: &[u64]) -> bool {
    assert_eq!(words.len(), added.len(), "dense sets of one body share their domain");

    let mut changed = false;

    for (word, added) in words.iter_mut().zip(added) {
        let joined = *word | added;

        changed |= joined != *word;
        *word = joined;
    }

    changed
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
