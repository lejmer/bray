use std::hash::Hash;

/// Numbers each different key once. The newest keys can be removed again.
pub(super) struct Interned<K> {
    ids: hashbrown::HashMap<K, usize>,
    keys: Vec<K>,
}

impl<K: Clone + Eq + Hash> Interned<K> {
    pub(super) fn new() -> Self {
        Self { ids: hashbrown::HashMap::new(), keys: Vec::new() }
    }

    pub(super) fn len(&self) -> usize {
        self.keys.len()
    }

    pub(super) fn get(&self, key: &K) -> Option<usize> {
        self.ids.get(key).copied()
    }

    pub(super) fn keys(&self) -> &[K] {
        &self.keys
    }

    /// Returns the number of the key and whether the key is new.
    pub(super) fn insert(&mut self, key: K) -> (usize, bool) {
        if let Some(id) = self.get(&key) {
            return (id, false);
        }

        let id = self.keys.len();

        // The list keeps the key, so that a number leads back to it.
        self.ids.insert(key.clone(), id);
        self.keys.push(key);

        (id, true)
    }

    pub(super) fn truncate(&mut self, length: usize) {
        for key in self.keys.drain(length..) {
            self.ids.remove(&key);
        }
    }
}
