use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::{
    CapacityResource, CompilationFactKey, FactCell, FactQueryError, FactRuntimeFailure, SynchronizationComponent,
};

const MAX_RETAINED_FACTS_PER_KIND: usize = 4_096;

/// A full map reclaims one entry of this many.
const RECLAIMED_SHARE: usize = 16;

#[derive(Debug)]
pub(crate) struct FactCellMap<K, V> {
    retention_limit: usize,
    state: Mutex<FactCellMapState<K, V>>,
}

#[derive(Debug)]
struct FactCellMapState<K, V> {
    cells: BTreeMap<K, FactCellMapEntry<V>>,
    next_access: u64,
}

#[derive(Debug)]
struct FactCellMapEntry<V> {
    cell: Arc<FactCell<V>>,
    last_access: u64,
}

impl<K, V> FactCellMap<K, V>
where
    K: Ord,
{
    pub(crate) fn new() -> Self {
        Self::with_retention_limit(MAX_RETAINED_FACTS_PER_KIND)
    }

    fn with_retention_limit(retention_limit: usize) -> Self {
        assert!(retention_limit > 0, "fact retention limit must be positive");

        Self {
            retention_limit,
            state: Mutex::new(FactCellMapState { cells: BTreeMap::new(), next_access: 0 }),
        }
    }

    pub(crate) fn cell(&self, key: K) -> Result<Arc<FactCell<V>>, FactQueryError> {
        let mut state = self.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::CellMap
            )
        });

        let access = state.next_access;

        state.next_access = state.next_access.checked_add(1).ok_or(FactRuntimeFailure::CapacityExhausted {
            resource: CapacityResource::CellMapAccessIdentity,
            fact: None,
            task: None,
        })?;

        if let Some(entry) = state.cells.get_mut(&key) {
            entry.last_access = access;

            return Ok(Arc::clone(&entry.cell));
        }

        if state.cells.len() >= self.retention_limit {
            // Reclaiming a share of the entries at once pays for the scan that finds the oldest ones.
            let retained = self.retention_limit - self.retention_limit.div_ceil(RECLAIMED_SHARE);

            reclaim_entries(&mut state.cells, retained);
        }

        let cell = Arc::new(FactCell::new());

        state
            .cells
            .insert(key, FactCellMapEntry { cell: Arc::clone(&cell), last_access: access });

        Ok(cell)
    }

    pub(crate) fn updated(
        &self,
        reusable: &std::collections::BTreeSet<CompilationFactKey>,
        semantic_key: impl Fn(&K) -> CompilationFactKey,
    ) -> Self
    where
        K: Clone,
    {
        // Snapshot reuse has no fallible boundary. Poison here is a violated compiler invariant,
        // while ordinary query access reports the exact synchronization component.
        let state = self
            .state
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"));

        // The new map owns its keys while ready cells share their immutable publication storage.
        let mut cells = state
            .cells
            .iter()
            .filter(|(key, entry)| {
                let semantic_key = semantic_key(key);

                reusable.contains(&semantic_key) && entry.cell.is_ready_for(&semantic_key)
            })
            .map(|(key, entry)| {
                let entry = FactCellMapEntry {
                    cell: Arc::clone(&entry.cell),
                    last_access: entry.last_access,
                };

                (key.clone(), entry)
            })
            .collect();

        reclaim_entries(&mut cells, self.retention_limit);

        Self {
            retention_limit: self.retention_limit,
            state: Mutex::new(FactCellMapState { cells, next_access: state.next_access }),
        }
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"));

        state.cells.keys().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn is_published(&self, key: &K) -> Result<bool, FactQueryError> {
        let state = self.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::CellMap
            )
        });

        Ok(state.cells.get(key).is_some_and(|entry| entry.cell.get().is_some()))
    }

    #[cfg(test)]
    pub(crate) fn shares_cell_with(&self, other: &Self, key: &K) -> bool {
        let left = self
            .state
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"))
            .cells
            .get(key)
            .map(|entry| Arc::clone(&entry.cell));

        let right = other
            .state
            .lock()
            .unwrap_or_else(|_| panic!("fact cache map must remain available"))
            .cells
            .get(key)
            .map(|entry| Arc::clone(&entry.cell));

        match (left, right) {
            (Some(left), Some(right)) => Arc::ptr_eq(&left, &right),
            _ => false,
        }
    }
}

/// Removes the least recently used entries until `retained` are left. Entries that a request still computes stay.
fn reclaim_entries<K, V>(cells: &mut BTreeMap<K, FactCellMapEntry<V>>, retained: usize)
where
    K: Ord,
{
    let Some(excess) = cells.len().checked_sub(retained + 1) else {
        return;
    };

    let mut accesses = cells
        .values()
        .filter(|entry| entry.is_reclaimable())
        .map(|entry| entry.last_access)
        .collect::<Vec<_>>();

    accesses.sort_unstable();

    let Some(newest_reclaimed) = accesses.get(excess).or(accesses.last()).copied() else {
        return;
    };

    cells.retain(|_, entry| entry.last_access > newest_reclaimed || !entry.is_reclaimable());
}

impl<V> FactCellMapEntry<V> {
    fn is_reclaimable(&self) -> bool {
        self.cell.get().is_some() || (Arc::strong_count(&self.cell) == 1 && self.cell.is_vacant())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::FactCellMap;
    use crate::fact::{
        CancellationToken, CapacityResource, CompilationFactKey, FactQueryError, FactRuntime, FactRuntimeFailure,
    };

    #[test]
    fn completed_entries_are_reclaimed_by_recent_use() {
        let cache = FactCellMap::with_retention_limit(2);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        publish(&cache, &runtime, &cancellation, 1);
        publish(&cache, &runtime, &cancellation, 2);

        let _ = cache
            .cell(1)
            .unwrap_or_else(|error| panic!("cached fact must remain readable: {error:?}"));

        publish(&cache, &runtime, &cancellation, 3);

        assert_eq!(cache.keys(), [1, 3]);
    }

    #[test]
    fn eviction_matches_recent_use_order_across_hits_and_misses() {
        let cache = FactCellMap::with_retention_limit(3);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let mut expected = Vec::new();

        for step in 0..256 {
            let key = (step * 7 + step / 5) % 11;

            if let Some(position) = expected.iter().position(|candidate| *candidate == key) {
                expected.remove(position);
            } else if expected.len() == 3 {
                expected.remove(0);
            }

            expected.push(key);
            publish(&cache, &runtime, &cancellation, key);

            let mut sorted = expected.clone();

            sorted.sort_unstable();

            assert_eq!(cache.keys(), sorted);
        }
    }

    #[test]
    fn snapshots_keep_the_access_order_and_share_cells() {
        let cache = FactCellMap::with_retention_limit(2);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        publish(&cache, &runtime, &cancellation, 1);
        publish(&cache, &runtime, &cancellation, 2);

        let _ = cache.cell(1).expect("published fact must remain available");

        let updated = cache.updated(&BTreeSet::from([CompilationFactKey::SyntaxTree]), |_| {
            CompilationFactKey::SyntaxTree
        });

        assert!(cache.shares_cell_with(&updated, &1));
        assert!(cache.shares_cell_with(&updated, &2));

        publish(&updated, &runtime, &cancellation, 3);

        assert_eq!(cache.keys(), [1, 2]);
        assert_eq!(updated.keys(), [1, 3]);
    }

    #[test]
    fn a_full_map_reclaims_its_share_of_the_oldest_entries() {
        let cache = FactCellMap::with_retention_limit(32);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        for key in 0..33 {
            publish(&cache, &runtime, &cancellation, key);
        }

        assert_eq!(cache.keys(), (2..33).collect::<Vec<_>>());
    }

    #[test]
    fn completed_in_flight_bursts_converge_to_the_retention_limit() {
        let cache = FactCellMap::with_retention_limit(2);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let cells = [1, 2, 3].map(|key| {
            cache
                .cell(key)
                .unwrap_or_else(|error| panic!("fact cell must be available: {error:?}"))
        });

        for (key, cell) in [1, 2, 3].into_iter().zip(cells) {
            cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || Ok(key))
                .unwrap_or_else(|error| panic!("fact must publish: {error:?}"));
        }

        publish(&cache, &runtime, &cancellation, 4);

        assert_eq!(cache.keys(), [3, 4]);
    }

    #[test]
    fn abandoned_entries_are_reclaimed_to_the_retention_limit() {
        let cache = FactCellMap::<u32, u32>::with_retention_limit(2);
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        for key in 0..32 {
            let cell = cache
                .cell(key)
                .unwrap_or_else(|error| panic!("fact cell must be available: {error:?}"));

            let result = cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                Err(FactQueryError::SymbolCapacity { index: 0 })
            });

            assert_eq!(result, Err(FactQueryError::SymbolCapacity { index: 0 }));
        }

        assert_eq!(cache.keys().len(), 2);
    }

    #[test]
    fn exhausted_access_identity_reports_the_bounded_resource() {
        let cache = FactCellMap::<u32, u32>::with_retention_limit(2);

        cache
            .state
            .lock()
            .unwrap_or_else(|_| panic!("test cell map should begin available"))
            .next_access = u64::MAX;

        let error = match cache.cell(1) {
            Ok(_) => panic!("an exhausted access identity must reject another cell access"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            FactQueryError::Runtime(error)
                if matches!(
                    error.cause(),
                    FactRuntimeFailure::CapacityExhausted {
                        resource: CapacityResource::CellMapAccessIdentity,
                        fact: None,
                        task: None,
                    }
                )
        ));
    }

    fn publish(cache: &FactCellMap<u32, u32>, runtime: &FactRuntime, cancellation: &CancellationToken, key: u32) {
        let cell = cache
            .cell(key)
            .unwrap_or_else(|error| panic!("fact cell must be available: {error:?}"));

        cell.get_or_compute(runtime, CompilationFactKey::SyntaxTree, cancellation, || Ok(key))
            .unwrap_or_else(|error| panic!("fact must publish: {error:?}"));
    }
}
