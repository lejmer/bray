use std::ops::{Index, IndexMut, Range};
use std::rc::Rc;

/// A list of a fixed length whose copies share every part in which they are the same.
///
/// What an analysis knows at one point of a body mostly equals what it knows at the point before. So a copy for each
/// block costs little, however long the body is, and comparing two of them skips what they share.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SharedList<T> {
    parts: Rc<[Rc<[T]>]>,
    /// How many items each part has, except for the last one, which may have fewer.
    part_length: usize,
}

impl<T: Clone> SharedList<T> {
    /// Creates a list that has the same item everywhere.
    pub(super) fn filled(item: T, length: usize, part_length: usize) -> Self {
        let full = Rc::<[T]>::from(vec![item.clone(); part_length.min(length)]);
        let rest = length % part_length;

        let mut parts = vec![full; length / part_length];

        // An empty list still has a part, so that no items can be taken from it.
        if rest > 0 || parts.is_empty() {
            parts.push(vec![item; rest].into());
        }

        Self { parts: parts.into(), part_length }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &T> {
        self.parts.iter().flat_map(|part| part.iter())
    }

    /// Returns the positions of all items except for those in shared parts, which are the same in both lists.
    pub(super) fn unshared(&self, other: &Self) -> Vec<usize> {
        self.parts
            .iter()
            .zip(&*other.parts)
            .enumerate()
            .filter(|(_, (part, other))| !Rc::ptr_eq(part, other))
            .flat_map(|(index, (part, _))| (index * self.part_length..).take(part.len()))
            .collect()
    }

    /// Returns items that lie in one part.
    pub(super) fn slice(&self, range: Range<usize>) -> &[T] {
        let (part, start) = self.position(range.start);

        &self.parts[part][start..][..range.len()]
    }

    /// Returns items that lie in one part, to change them.
    pub(super) fn slice_mut(&mut self, range: Range<usize>) -> &mut [T] {
        let (part, start) = self.position(range.start);

        &mut self.part_mut(part)[start..][..range.len()]
    }

    /// Changes the parts that `needs_change` selects.
    pub(super) fn change_parts(&mut self, needs_change: impl Fn(&[T]) -> bool, change: impl Fn(&mut [T])) {
        for index in 0..self.parts.len() {
            if needs_change(&self.parts[index]) {
                change(self.part_mut(index));
            }
        }
    }

    /// Joins each part with the same part of another list and returns whether something changed. `includes` tells
    /// whether joining the first part with the second one leaves it as it is.
    pub(super) fn join_with(
        &mut self,
        other: &Self,
        includes: impl Fn(&[T], &[T]) -> bool,
        join: impl Fn(&mut [T], &[T]),
    ) -> bool {
        assert_eq!(self.parts.len(), other.parts.len(), "states of one body have the same length");

        let mut changed = false;

        for (index, incoming) in other.parts.iter().enumerate() {
            let part = &self.parts[index];

            if Rc::ptr_eq(part, incoming) || includes(part, incoming) {
                continue;
            }

            if includes(incoming, part) {
                Rc::make_mut(&mut self.parts)[index] = Rc::clone(incoming);
            } else {
                join(self.part_mut(index), incoming);
            }

            changed = true;
        }

        changed
    }

    fn part_mut(&mut self, index: usize) -> &mut [T] {
        Rc::make_mut(&mut Rc::make_mut(&mut self.parts)[index])
    }

    const fn position(&self, index: usize) -> (usize, usize) {
        (index / self.part_length, index % self.part_length)
    }
}

impl<T: Clone> Index<usize> for SharedList<T> {
    type Output = T;

    fn index(&self, index: usize) -> &T {
        let (part, position) = self.position(index);

        &self.parts[part][position]
    }
}

impl<T: Clone> IndexMut<usize> for SharedList<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        let (part, position) = self.position(index);

        &mut self.part_mut(part)[position]
    }
}

#[cfg(test)]
mod tests {
    use super::SharedList;

    #[test]
    fn a_change_only_unshares_its_own_part() {
        let first = SharedList::filled(0, 10, 4);
        let mut second = first.clone();

        second[9] = 1;

        assert_eq!(first.iter().sum::<i32>(), 0);

        assert_eq!(second.iter().copied().collect::<Vec<_>>(), [0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);

        assert_eq!(first.unshared(&second), [8, 9]);
    }

    #[test]
    fn a_join_shares_what_the_other_list_already_includes() {
        let includes = |part: &[u8], other: &[u8]| part.iter().zip(other).all(|(item, other)| item | other == *item);

        let join = |part: &mut [u8], other: &[u8]| {
            for (item, other) in part.iter_mut().zip(other) {
                *item |= other;
            }
        };

        let empty = SharedList::filled(0, 8, 4);

        let (mut left, mut right) = (empty.clone(), empty);

        left[0] = 1;
        right[1] = 2;
        right[4] = 4;

        assert!(left.join_with(&right, includes, join));

        assert_eq!(left.iter().copied().collect::<Vec<_>>(), [1, 2, 0, 0, 4, 0, 0, 0]);

        assert_eq!(left.unshared(&right), [0, 1, 2, 3]);

        assert!(!left.join_with(&right, includes, join));
    }
}
