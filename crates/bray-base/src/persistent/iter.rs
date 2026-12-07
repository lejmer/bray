use std::sync::Arc;

use super::map::PersistentMap;
use super::tree::{Link, Node};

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
    pub(super) fn new(remaining: usize) -> Self {
        Self { stack: Pending::new(), remaining }
    }

    pub(super) fn descend(&mut self, mut link: &'a Link<K, V>) {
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
