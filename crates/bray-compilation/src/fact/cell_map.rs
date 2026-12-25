use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use bray_base::ContentHashBuilder;

use super::{CompilationFactKey, FactCell, FactQueryError, SynchronizationComponent};

/// The facts of one kind in one snapshot.
///
/// A snapshot keeps every fact that it computes. The program limits how many there are, and dropping one makes a later
/// phase compute it again.
#[derive(Debug)]
pub(crate) struct FactCellMap<K, V> {
    // Keys contain the names and owners of what they identify, so comparing two of them takes long.
    cells: Mutex<HashMap<K, Arc<FactCell<V>>, ContentHashBuilder>>,
}

impl<K, V> FactCellMap<K, V>
where
    K: Eq + Hash,
{
    pub(crate) fn new() -> Self {
        Self { cells: Mutex::new(HashMap::default()) }
    }

    pub(crate) fn cell(&self, key: K) -> Arc<FactCell<V>> {
        let mut cells = self.cells.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::CellMap
            )
        });

        Arc::clone(cells.entry(key).or_insert_with(|| Arc::new(FactCell::new())))
    }

    /// Returns the map of the next snapshot, which shares the storage of the facts that are still valid.
    pub(crate) fn updated(
        &self,
        reusable: &BTreeSet<CompilationFactKey>,
        semantic_key: impl Fn(&K) -> CompilationFactKey,
    ) -> Self
    where
        K: Clone,
    {
        // Snapshot reuse has no fallible boundary. Poison here is a violated compiler invariant,
        // while ordinary query access reports the exact synchronization component.
        let cells = self
            .cells
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"));

        let retained = cells
            .iter()
            .filter(|(key, cell)| {
                let semantic_key = semantic_key(key);

                reusable.contains(&semantic_key) && cell.is_ready_for(&semantic_key)
            })
            .map(|(key, cell)| (key.clone(), Arc::clone(cell)))
            .collect();

        Self { cells: Mutex::new(retained) }
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        let cells = self
            .cells
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"));

        cells.keys().cloned().collect()
    }

    /// Returns whether the result for a key is available without computing it. It can become available at any time, so
    /// no result may depend on the answer.
    pub(crate) fn is_published(&self, key: &K) -> Result<bool, FactQueryError> {
        let cells = self.cells.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::CellMap
            )
        });

        Ok(cells.get(key).is_some_and(|cell| cell.get().is_some()))
    }

    #[cfg(test)]
    pub(crate) fn shares_cell_with(&self, other: &Self, key: &K) -> bool {
        let left = self
            .cells
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"))
            .get(key)
            .cloned();

        let right = other
            .cells
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"))
            .get(key)
            .cloned();

        match (left, right) {
            (Some(left), Some(right)) => Arc::ptr_eq(&left, &right),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::FactCellMap;
    use crate::fact::{CancellationToken, CompilationFactKey, FactRuntime};

    #[test]
    fn every_fact_of_a_large_program_is_computed_once() {
        // Far more facts of one kind than a small package has.
        const FACTS: u32 = 20_000;

        let map = FactCellMap::new();
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let mut computed = 0;

        // Each phase of a compilation asks for the facts of the whole program again.
        for _ in 0..3 {
            for key in 0..FACTS {
                let cell = map.cell(key);

                let value = cell
                    .get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                        computed += 1;

                        Ok(key)
                    })
                    .unwrap_or_else(|error| panic!("fact must publish: {error:?}"));

                assert_eq!(*value, key);
            }
        }

        assert_eq!(computed, FACTS);
    }

    #[test]
    fn the_next_snapshot_shares_only_reusable_facts() {
        let map = FactCellMap::new();
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let keys = [
            CompilationFactKey::SyntaxTree,
            CompilationFactKey::CheckDiagnostics,
        ];

        for (index, key) in keys.iter().enumerate() {
            map.cell(index)
                .get_or_compute(&runtime, key.clone(), &cancellation, || Ok(index))
                .unwrap_or_else(|error| panic!("fact must publish: {error:?}"));
        }

        let updated = map.updated(&BTreeSet::from([CompilationFactKey::SyntaxTree]), |index| keys[*index].clone());

        assert!(map.shares_cell_with(&updated, &0));
        assert_eq!(updated.keys(), [0]);
        assert_eq!(map.keys(), [0, 1]);
    }
}
