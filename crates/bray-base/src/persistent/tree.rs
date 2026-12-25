use std::borrow::Borrow;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::ContentHasher;

pub(super) type Link<K, V> = Option<Arc<Node<K, V>>>;

#[derive(Clone)]
pub(super) struct Node<K, V> {
    pub(super) key: K,
    pub(super) value: V,
    pub(super) priority: u64,
    size: usize,
    pub(super) left: Link<K, V>,
    pub(super) right: Link<K, V>,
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
    pub(super) fn above(&self, priority: u64, key: &K) -> bool {
        self.priority > priority || self.priority == priority && self.key < *key
    }

    fn resize(&mut self) {
        self.size = 1 + size(&self.left) + size(&self.right);
    }
}

pub(super) fn size<K, V>(link: &Link<K, V>) -> usize {
    link.as_ref().map_or(0, |node| node.size)
}

/// A deterministic key hash. Only the tree shape depends on it.
pub(super) fn priority<K: Hash + ?Sized>(key: &K) -> u64 {
    let mut hasher = ContentHasher::default();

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

pub(super) fn insert<K: Ord + Clone, V: Clone>(link: &mut Link<K, V>, key: K, value: V, priority: u64) -> Option<V> {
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

pub(super) fn remove<K: Ord + Clone + Borrow<Q>, V: Clone, Q: Ord + ?Sized>(
    link: &mut Link<K, V>,
    key: &Q,
) -> Option<V> {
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

pub(super) fn find<'a, K: Borrow<Q>, V, Q: Ord + ?Sized>(mut link: &'a Link<K, V>, key: &Q) -> Option<&'a Node<K, V>> {
    while let Some(node) = link {
        link = match key.cmp(node.key.borrow()) {
            Ordering::Equal => return Some(node),
            Ordering::Less => &node.left,
            Ordering::Greater => &node.right,
        };
    }

    None
}

pub(super) fn find_mut<'a, K: Ord + Clone + Borrow<Q>, V: Clone, Q: Ord + ?Sized>(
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
