use std::borrow::Borrow;
use std::hash::Hash;

use super::iter::Iter;
use super::map::{Difference, PersistentMap};

/// An immutable ordered set that shares unchanged structure between versions.
pub struct PersistentSet<K>(PersistentMap<K, ()>);

impl<K> Clone for PersistentSet<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K> Default for PersistentSet<K> {
    fn default() -> Self {
        Self(PersistentMap::default())
    }
}

impl<K: Ord> PartialEq for PersistentSet<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K: Ord> Eq for PersistentSet<K> {}

impl<K> PersistentSet<K> {
    /// Creates an empty set.
    pub fn new() -> Self {
        Self(PersistentMap::new())
    }

    /// Whether the set has no keys.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Keys in order.
    pub fn iter(&self) -> impl Iterator<Item = &K> + Clone {
        self.0.keys()
    }
}

impl<K: Ord> PersistentSet<K> {
    /// Keys of this set that the other set lacks.
    pub fn difference<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a K> {
        self.0
            .differences(&other.0)
            .into_iter()
            .filter_map(|difference| match difference {
                Difference::Left(key, _) => Some(key),
                Difference::Right(..) | Difference::Both(..) => None,
            })
    }
}

impl<K: Ord + Clone + Hash> PersistentSet<K> {
    /// Adds the key and reports whether it was missing.
    pub fn insert(&mut self, key: K) -> bool {
        if self.0.contains_key(&key) {
            return false;
        }

        self.0.insert(key, ());

        true
    }

    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.0.remove(key).is_some()
    }

    /// Adds the keys of the other set and reports whether any was missing.
    pub fn union_with(&mut self, other: &Self) -> bool {
        let added = self
            .0
            .differences(&other.0)
            .into_iter()
            .filter_map(|difference| match difference {
                Difference::Right(key, ()) => Some(key.clone()),
                Difference::Left(..) | Difference::Both(..) => None,
            })
            .collect::<Vec<_>>();

        let changed = !added.is_empty();

        for key in added {
            self.0.insert(key, ());
        }

        changed
    }

    /// Keeps only keys of the other set and reports whether any was removed.
    pub fn intersect_with(&mut self, other: &Self) -> bool {
        let removed = self.difference(other).cloned().collect::<Vec<_>>();
        let changed = !removed.is_empty();

        for key in removed {
            self.0.remove(&key);
        }

        changed
    }
}

impl<K: std::fmt::Debug> std::fmt::Debug for PersistentSet<K> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_set().entries(self.iter()).finish()
    }
}

impl<K: Ord + Clone + Hash> FromIterator<K> for PersistentSet<K> {
    fn from_iter<I: IntoIterator<Item = K>>(keys: I) -> Self {
        Self(keys.into_iter().map(|key| (key, ())).collect())
    }
}

impl<K: Ord + Clone + Hash> Extend<K> for PersistentSet<K> {
    fn extend<I: IntoIterator<Item = K>>(&mut self, keys: I) {
        for key in keys {
            self.insert(key);
        }
    }
}

impl<K: Ord + Clone + Hash, const N: usize> From<[K; N]> for PersistentSet<K> {
    fn from(keys: [K; N]) -> Self {
        keys.into_iter().collect()
    }
}

impl<'a, K> IntoIterator for &'a PersistentSet<K> {
    type Item = &'a K;
    type IntoIter = std::iter::Map<Iter<'a, K, ()>, fn((&'a K, &'a ())) -> &'a K>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(key, ())| key)
    }
}

impl<K: Clone> IntoIterator for PersistentSet<K> {
    type Item = K;
    type IntoIter = std::iter::Map<std::vec::IntoIter<(K, ())>, fn((K, ())) -> K>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter().map(|(key, ())| key)
    }
}

#[cfg(test)]
mod tests {
    use super::PersistentSet;

    #[test]
    fn set_operations_change_only_differing_keys() {
        let mut left = PersistentSet::from([1_u64, 2, 3, 5]);
        let right = PersistentSet::from([2_u64, 3, 4]);

        assert!(left.difference(&right).eq([&1, &5]));
        assert!(left.union_with(&right));
        assert!(left.iter().eq(&[1, 2, 3, 4, 5]));
        assert!(left.intersect_with(&right));
        assert_eq!(left, right);
        assert!(!left.intersect_with(&right));
    }
}
