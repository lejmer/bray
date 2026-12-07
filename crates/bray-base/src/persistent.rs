//! Persistent ordered maps and sets.
//!
//! A map is a treap whose node priorities derive from key hashes. Equal key sets
//! therefore have equal shapes, so versions derived from a common map keep sharing
//! unchanged subtrees. Cloning is constant time, and comparisons and differences
//! skip every shared subtree. Lookups match an ordered map, while iteration and
//! construction cost more, so the map suits values that are copied and compared
//! more often than they are scanned.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

type Link<K, V> = Option<Arc<Node<K, V>>>;

#[derive(Clone)]
struct Node<K, V> {
    key: K,
    value: V,
    priority: u64,
    size: usize,
    left: Link<K, V>,
    right: Link<K, V>,
}

impl<K: Ord, V> Node<K, V> {
    fn leaf(key: K, value: V, priority: u64) -> Self {
        Self {
            key,
            value,
            priority,
            size: 1,
            left: None,
            right: None,
        }
    }

    /// Whether this node sits above a node with the given priority and key.
    fn above(&self, priority: u64, key: &K) -> bool {
        self.priority > priority || self.priority == priority && self.key < *key
    }

    fn resize(&mut self) {
        self.size = 1 + size(&self.left) + size(&self.right);
    }
}

fn size<K, V>(link: &Link<K, V>) -> usize {
    link.as_ref().map_or(0, |node| node.size)
}

/// A deterministic key hash. Only the tree shape depends on it.
fn priority<K: Hash + ?Sized>(key: &K) -> u64 {
    struct Mix(u64);

    impl Hasher for Mix {
        fn finish(&self) -> u64 {
            // Finalize so that every input bit affects the priority order.
            let mut hash = self.0;

            hash ^= hash >> 33;
            hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
            hash ^= hash >> 33;
            hash = hash.wrapping_mul(0xc4ce_b9fe_1a85_ec53);

            hash ^ hash >> 33
        }

        fn write(&mut self, bytes: &[u8]) {
            for chunk in bytes.chunks(8) {
                let mut word = [0; 8];

                word[..chunk.len()].copy_from_slice(chunk);
                self.write_u64(u64::from_le_bytes(word));
            }
        }

        fn write_u64(&mut self, word: u64) {
            self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
        }

        fn write_u8(&mut self, word: u8) {
            self.write_u64(u64::from(word));
        }

        fn write_u16(&mut self, word: u16) {
            self.write_u64(u64::from(word));
        }

        fn write_u32(&mut self, word: u32) {
            self.write_u64(u64::from(word));
        }

        fn write_usize(&mut self, word: usize) {
            self.write_u64(word as u64);
        }
    }

    let mut hasher = Mix(0);

    key.hash(&mut hasher);

    hasher.finish()
}

/// Splits a subtree that does not contain the key into its smaller and larger keys.
fn split<K: Ord + Clone, V: Clone>(link: Link<K, V>, key: &K) -> (Link<K, V>, Link<K, V>) {
    let Some(mut node) = link else {
        return (None, None);
    };

    let edited = Arc::make_mut(&mut node);

    match key.cmp(&edited.key) {
        Ordering::Less => {
            let (left, right) = split(edited.left.take(), key);

            edited.left = right;
            edited.resize();

            (left, Some(node))
        }
        Ordering::Greater => {
            let (left, right) = split(edited.right.take(), key);

            edited.right = left;
            edited.resize();

            (Some(node), right)
        }
        Ordering::Equal => unreachable!("a split key above the subtree root is absent from it"),
    }
}

/// Joins two subtrees whose keys are all ordered before each other.
fn concatenate<K: Ord + Clone, V: Clone>(left: Link<K, V>, right: Link<K, V>) -> Link<K, V> {
    match (left, right) {
        (None, right) => right,
        (left, None) => left,
        (Some(mut left), Some(mut right)) => {
            if left.above(right.priority, &right.key) {
                let edited = Arc::make_mut(&mut left);

                edited.right = concatenate(edited.right.take(), Some(right));
                edited.resize();

                Some(left)
            } else {
                let edited = Arc::make_mut(&mut right);

                edited.left = concatenate(Some(left), edited.left.take());
                edited.resize();

                Some(right)
            }
        }
    }
}

fn insert<K: Ord + Clone, V: Clone>(link: &mut Link<K, V>, key: K, value: V, priority: u64) -> Option<V> {
    let Some(node) = link else {
        *link = Some(Arc::new(Node::leaf(key, value, priority)));

        return None;
    };

    if node.key != key && !node.above(priority, &key) {
        // A key in this subtree would have the subtree root above it.
        let (left, right) = split(link.take(), &key);

        let mut inserted = Node::leaf(key, value, priority);

        inserted.left = left;
        inserted.right = right;
        inserted.resize();
        *link = Some(Arc::new(inserted));

        return None;
    }

    let edited = Arc::make_mut(node);

    let previous = match key.cmp(&edited.key) {
        Ordering::Equal => return Some(std::mem::replace(&mut edited.value, value)),
        Ordering::Less => insert(&mut edited.left, key, value, priority),
        Ordering::Greater => insert(&mut edited.right, key, value, priority),
    };

    if previous.is_none() {
        edited.size += 1;
    }

    previous
}

fn remove<K: Ord + Clone + Borrow<Q>, V: Clone, Q: Ord + ?Sized>(link: &mut Link<K, V>, key: &Q) -> Option<V> {
    let node = link.as_ref()?;

    let child = match key.cmp(node.key.borrow()) {
        Ordering::Equal => {
            let node = link.take().expect("the removed node exists");

            let (value, left, right) = match Arc::try_unwrap(node) {
                Ok(node) => (node.value, node.left, node.right),
                Err(node) => (node.value.clone(), node.left.clone(), node.right.clone()),
            };

            *link = concatenate(left, right);

            return Some(value);
        }
        Ordering::Less => &node.left,
        Ordering::Greater => &node.right,
    };

    // Avoid copying the path when the key is absent.
    find(child, key)?;

    let edited = Arc::make_mut(link.as_mut().expect("the searched node exists"));

    let removed = match key.cmp(edited.key.borrow()) {
        Ordering::Less => remove(&mut edited.left, key),
        _ => remove(&mut edited.right, key),
    };

    edited.size -= 1;

    removed
}

fn find<'a, K: Borrow<Q>, V, Q: Ord + ?Sized>(mut link: &'a Link<K, V>, key: &Q) -> Option<&'a Node<K, V>> {
    while let Some(node) = link {
        link = match key.cmp(node.key.borrow()) {
            Ordering::Equal => return Some(node),
            Ordering::Less => &node.left,
            Ordering::Greater => &node.right,
        };
    }

    None
}

fn find_mut<'a, K: Ord + Clone + Borrow<Q>, V: Clone, Q: Ord + ?Sized>(
    link: &'a mut Link<K, V>,
    key: &Q,
) -> Option<&'a mut V> {
    find(link, key)?;

    let mut link = link;

    loop {
        let node = Arc::make_mut(link.as_mut().expect("the searched node exists"));

        link = match key.cmp(node.key.borrow()) {
            Ordering::Equal => return Some(&mut node.value),
            Ordering::Less => &mut node.left,
            Ordering::Greater => &mut node.right,
        };
    }
}

/// One entry that differs between two maps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Difference<'a, K, V> {
    Left(&'a K, &'a V),
    Right(&'a K, &'a V),
    Both(&'a K, &'a V, &'a V),
}

/// The subtree of a link restricted to keys strictly between optional bounds.
struct Window<'a, K> {
    lower: Option<&'a K>,
    upper: Option<&'a K>,
}

impl<K> Clone for Window<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Window<'_, K> {}

impl<'a, K: Ord> Window<'a, K> {
    /// The root of the restricted canonical subtree.
    fn root<V>(self, mut link: &'a Link<K, V>) -> Option<&'a Arc<Node<K, V>>> {
        while let Some(node) = link {
            if self.lower.is_some_and(|lower| node.key <= *lower) {
                link = &node.right;
            } else if self.upper.is_some_and(|upper| node.key >= *upper) {
                link = &node.left;
            } else {
                return Some(node);
            }
        }

        None
    }

    fn below(self, key: &'a K) -> Self {
        Self { upper: Some(key), ..self }
    }

    fn above(self, key: &'a K) -> Self {
        Self { lower: Some(key), ..self }
    }

    fn each<V>(self, link: &'a Link<K, V>, visit: &mut dyn FnMut(&'a K, &'a V) -> bool) -> bool {
        let Some(node) = self.root(link) else {
            return true;
        };

        self.below(&node.key).each(&node.left, visit)
            && visit(&node.key, &node.value)
            && self.above(&node.key).each(&node.right, visit)
    }
}

/// Visits differences in key order until the visitor returns false.
fn differences<'a, K: Ord, V: PartialEq>(
    window: Window<'a, K>,
    left: &'a Link<K, V>,
    right: &'a Link<K, V>,
    visit: &mut dyn FnMut(Difference<'a, K, V>) -> bool,
) -> bool {
    let (left_root, right_root) = (window.root(left), window.root(right));

    match (left_root, right_root) {
        (None, None) => true,
        (Some(_), None) => window.each(left, &mut |key, value| visit(Difference::Left(key, value))),
        (None, Some(_)) => window.each(right, &mut |key, value| visit(Difference::Right(key, value))),
        (Some(left_node), Some(right_node)) if Arc::ptr_eq(left_node, right_node) => true,
        (Some(left_node), Some(right_node)) if left_node.key == right_node.key => {
            let key = &left_node.key;

            differences(window.below(key), &left_node.left, &right_node.left, visit)
                && (left_node.value == right_node.value
                    || visit(Difference::Both(key, &left_node.value, &right_node.value)))
                && differences(window.above(key), &left_node.right, &right_node.right, visit)
        }
        (Some(left_node), Some(right_node)) if left_node.above(right_node.priority, &right_node.key) => {
            // The higher root is absent from the other map.
            let key = &left_node.key;

            differences(window.below(key), &left_node.left, right, visit)
                && visit(Difference::Left(key, &left_node.value))
                && differences(window.above(key), &left_node.right, right, visit)
        }
        (Some(_), Some(right_node)) => {
            let key = &right_node.key;

            differences(window.below(key), left, &right_node.left, visit)
                && visit(Difference::Right(key, &right_node.value))
                && differences(window.above(key), left, &right_node.right, visit)
        }
    }
}

/// An immutable ordered map that shares unchanged structure between versions.
///
/// Cloning is constant time. Edits copy only the path to the changed entry, and
/// differences skip every subtree that both versions share.
///
/// ```
/// use bray_base::{Difference, PersistentMap};
///
/// let before = (0..100).map(|key| (key, key)).collect::<PersistentMap<u32, u32>>();
/// let mut after = before.clone();
///
/// after.insert(7, 0);
///
/// assert_eq!(before.get(&7), Some(&7));
/// assert_eq!(before.differences(&after), vec![Difference::Both(&7, &7, &0)]);
/// ```
pub struct PersistentMap<K, V> {
    root: Link<K, V>,
}

impl<K, V> Clone for PersistentMap<K, V> {
    fn clone(&self) -> Self {
        Self { root: self.root.clone() }
    }
}

impl<K, V> Default for PersistentMap<K, V> {
    fn default() -> Self {
        Self { root: None }
    }
}

impl<K, V> PersistentMap<K, V> {
    /// Creates an empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        size(&self.root)
    }

    /// Whether the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Entries in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        let mut iter = Iter::new(self.len());

        iter.descend(&self.root);

        iter
    }

    /// Keys in order.
    pub fn keys(&self) -> impl Iterator<Item = &K> + Clone {
        self.iter().map(|(key, _)| key)
    }

    /// Values in key order.
    pub fn values(&self) -> impl Iterator<Item = &V> + Clone {
        self.iter().map(|(_, value)| value)
    }

    /// Whether both maps are the same version.
    #[cfg(test)]
    fn shares(&self, other: &Self) -> bool {
        match (&self.root, &other.root) {
            (None, None) => true,
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }
}

impl<K: Ord, V> PersistentMap<K, V> {
    /// The value stored for the key.
    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        find(&self.root, key).map(|node| &node.value)
    }

    /// The stored key and value equal to the key.
    pub fn get_key_value<Q: Ord + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
    {
        find(&self.root, key).map(|node| (&node.key, &node.value))
    }

    /// Whether the map holds the key.
    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        find(&self.root, key).is_some()
    }
}

impl<K: Ord, V: PartialEq> PersistentMap<K, V> {
    /// Visits the entries that differ, in key order, skipping shared structure.
    pub fn differences<'a>(&'a self, other: &'a Self) -> Vec<Difference<'a, K, V>> {
        let mut found = Vec::new();

        differences(
            Window { lower: None, upper: None },
            &self.root,
            &other.root,
            &mut |difference| {
                found.push(difference);

                true
            },
        );

        found
    }
}

impl<K: Ord + Clone + Hash, V: Clone> PersistentMap<K, V> {
    /// Stores the value for the key and returns the value it replaces. Only the
    /// path to the entry is copied when other versions share it.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let priority = priority(&key);

        insert(&mut self.root, key, value, priority)
    }

    /// Removes the key and returns its value.
    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        remove(&mut self.root, key)
    }

    /// Mutable access to the value, copying the shared path to it first.
    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        find_mut(&mut self.root, key)
    }

    /// The key's place in the map, for inserting a missing value.
    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        Entry { map: self, key }
    }

    /// Keeps the entries the predicate accepts, with any edits it makes to their
    /// values. Only the paths to removed and edited entries are copied.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool)
    where
        V: PartialEq,
    {
        self.retain_with(&mut keep);
    }

    fn retain_with(&mut self, keep: &mut dyn FnMut(&K, &mut V) -> bool)
    where
        V: PartialEq,
    {
        let edits = self
            .iter()
            .filter_map(|(key, value)| {
                let mut edited = value.clone();

                if !keep(key, &mut edited) {
                    return Some((key.clone(), None));
                }

                (edited != *value).then(|| (key.clone(), Some(edited)))
            })
            .collect::<Vec<_>>();

        for (key, edited) in edits {
            match edited {
                Some(value) => *self.get_mut(&key).expect("the edited key exists") = value,
                None => {
                    self.remove(&key);
                }
            }
        }
    }

    /// Edits values in place, copying only the paths to changed values.
    pub fn update_values(&mut self, mut update: impl FnMut(&K, &mut V))
    where
        V: PartialEq,
    {
        self.retain_with(&mut |key, value| {
            update(key, value);

            true
        });
    }
}

/// A key's place in a map that may not hold it yet.
pub struct Entry<'a, K, V> {
    map: &'a mut PersistentMap<K, V>,
    key: K,
}

impl<'a, K: Ord + Clone + Hash, V: Clone> Entry<'a, K, V> {
    /// Inserts the computed value when the key is missing and returns the stored value.
    pub fn or_insert_with(self, value: impl FnOnce() -> V) -> &'a mut V {
        if !self.map.contains_key(&self.key) {
            self.map.insert(self.key.clone(), value());
        }

        self.map.get_mut(&self.key).expect("the entry exists")
    }

    /// Inserts the default value when the key is missing and returns the stored value.
    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }
}

impl<K: Ord + Borrow<Q>, V, Q: Ord + ?Sized> std::ops::Index<&Q> for PersistentMap<K, V> {
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("the indexed key exists")
    }
}

impl<K: Ord, V: PartialEq> PartialEq for PersistentMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && differences(Window { lower: None, upper: None }, &self.root, &other.root, &mut |_| false)
    }
}

impl<K: Ord, V: Eq> Eq for PersistentMap<K, V> {}

impl<K: Hash, V: Hash> Hash for PersistentMap<K, V> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len().hash(state);

        for entry in self {
            entry.hash(state);
        }
    }
}

impl<K: std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug for PersistentMap<K, V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Ord + Clone + Hash, V: Clone> FromIterator<(K, V)> for PersistentMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut map = Self::new();

        map.extend(entries);

        map
    }
}

impl<K: Ord + Clone + Hash, V: Clone> Extend<(K, V)> for PersistentMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}

impl<K: Ord + Clone + Hash, V: Clone, const N: usize> From<[(K, V); N]> for PersistentMap<K, V> {
    fn from(entries: [(K, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

/// Ancestors still to visit. Shallow trees keep them inline without allocating.
struct Pending<'a, K, V> {
    inline: [Option<&'a Node<K, V>>; 32],
    length: usize,
    spilled: Vec<&'a Node<K, V>>,
}

impl<K, V> Clone for Pending<'_, K, V> {
    fn clone(&self) -> Self {
        Self {
            inline: self.inline,
            length: self.length,
            spilled: self.spilled.clone(),
        }
    }
}

impl<'a, K, V> Pending<'a, K, V> {
    fn new() -> Self {
        Self { inline: [None; 32], length: 0, spilled: Vec::new() }
    }

    fn push(&mut self, node: &'a Node<K, V>) {
        if self.length < self.inline.len() {
            self.inline[self.length] = Some(node);
            self.length += 1;
        } else {
            self.spilled.push(node);
        }
    }

    fn pop(&mut self) -> Option<&'a Node<K, V>> {
        if let Some(node) = self.spilled.pop() {
            return Some(node);
        }

        self.length = self.length.checked_sub(1)?;

        self.inline[self.length].take()
    }
}

/// In-order iteration over borrowed entries.
pub struct Iter<'a, K, V> {
    stack: Pending<'a, K, V>,
    remaining: usize,
}

impl<K, V> Clone for Iter<'_, K, V> {
    fn clone(&self) -> Self {
        Self {
            stack: self.stack.clone(),
            remaining: self.remaining,
        }
    }
}

impl<'a, K, V> Iter<'a, K, V> {
    fn new(remaining: usize) -> Self {
        Self { stack: Pending::new(), remaining }
    }

    fn descend(&mut self, mut link: &'a Link<K, V>) {
        while let Some(node) = link {
            self.stack.push(node);
            link = &node.left;
        }
    }
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;

        self.descend(&node.right);
        self.remaining = self.remaining.saturating_sub(1);

        Some((&node.key, &node.value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.remaining == usize::MAX {
            (0, None)
        } else {
            (self.remaining, Some(self.remaining))
        }
    }
}

impl<'a, K, V> IntoIterator for &'a PersistentMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K: Clone, V: Clone> IntoIterator for PersistentMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;

    fn into_iter(self) -> Self::IntoIter {
        let mut entries = Vec::with_capacity(self.len());
        let mut stack = Vec::new();
        let mut link = self.root;

        loop {
            while let Some(node) = link {
                let node = Arc::try_unwrap(node).unwrap_or_else(|node| (*node).clone());

                link = node.left;
                stack.push((node.key, node.value, node.right));
            }

            let Some((key, value, right)) = stack.pop() else {
                break;
            };

            entries.push((key, value));
            link = right;
        }

        entries.into_iter()
    }
}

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
    use std::collections::{BTreeMap, BTreeSet};

    use super::{Difference, PersistentMap, PersistentSet};

    struct Random(u64);

    impl Random {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;

            self.0 % bound
        }
    }

    fn assert_matches(map: &PersistentMap<u64, u64>, model: &BTreeMap<u64, u64>) {
        assert_eq!(map.len(), model.len());
        assert!(map.iter().eq(model.iter()));

        // Equal contents have one canonical shape, whatever edits produced them.
        let rebuilt = model.iter().map(|(key, value)| (*key, *value)).collect::<PersistentMap<_, _>>();

        assert_eq!(*map, rebuilt);
    }

    fn expected_differences(
        left: &BTreeMap<u64, u64>,
        right: &BTreeMap<u64, u64>,
    ) -> Vec<(u64, Option<u64>, Option<u64>)> {
        left.keys()
            .chain(right.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|key| (*key, left.get(key).copied(), right.get(key).copied()))
            .filter(|(_, left, right)| left != right)
            .collect()
    }

    #[test]
    fn edits_and_differences_match_an_ordered_map() {
        let mut random = Random(0x1234_5678_9abc_def1);

        for round in 0..200 {
            let mut map = PersistentMap::new();
            let mut model = BTreeMap::new();

            for _ in 0..round % 50 * 3 {
                let key = random.next(64);
                let value = random.next(4);

                match random.next(4) {
                    0 | 1 => assert_eq!(map.insert(key, value), model.insert(key, value)),
                    2 => assert_eq!(map.remove(&key), model.remove(&key)),
                    _ => {
                        if let Some(value) = map.get_mut(&key) {
                            *value += 1;
                        }

                        if let Some(value) = model.get_mut(&key) {
                            *value += 1;
                        }
                    }
                }

                assert_matches(&map, &model);
            }

            let original = map.clone();
            let original_model = model.clone();

            for _ in 0..random.next(6) {
                let key = random.next(64);

                if random.next(2) == 0 {
                    map.insert(key, 9);
                    model.insert(key, 9);
                } else {
                    map.remove(&key);
                    model.remove(&key);
                }
            }

            // Editing a clone leaves the shared original intact.
            assert_matches(&original, &original_model);
            assert_matches(&map, &model);

            let differences = original
                .differences(&map)
                .into_iter()
                .map(|difference| match difference {
                    Difference::Left(key, value) => (*key, Some(*value), None),
                    Difference::Right(key, value) => (*key, None, Some(*value)),
                    Difference::Both(key, left, right) => (*key, Some(*left), Some(*right)),
                })
                .collect::<Vec<_>>();

            assert_eq!(differences, expected_differences(&original_model, &model));

            let mut retained = map.clone();
            let mut retained_model = model.clone();

            retained.retain(|key, _| key % 3 != 0);
            retained_model.retain(|key, _| key % 3 != 0);
            assert_matches(&retained, &retained_model);
            assert!(map.clone().into_iter().eq(model.clone()));
        }
    }

    #[test]
    fn unchanged_structure_is_shared() {
        let map = (0..100_u64).map(|key| (key, key)).collect::<PersistentMap<_, _>>();
        let mut edited = map.clone();

        assert!(edited.shares(&map));

        edited.insert(7, 0);

        assert!(!edited.shares(&map));
        assert_eq!(map.get(&7), Some(&7));
        assert_eq!(map.differences(&edited), vec![Difference::Both(&7, &7, &0)]);
    }

    #[test]
    fn deep_maps_iterate_in_key_order() {
        let mut map = PersistentMap::new();

        // Descending inserts exercise rotations at every level of a large tree.
        for key in (0..100_000_u64).rev() {
            map.insert(key, key);
        }

        assert!(map.keys().copied().eq(0..100_000));
    }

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
