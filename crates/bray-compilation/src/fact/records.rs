use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::{CompilationFactKey, CompilationInputKey, CompilationInputs, InputFingerprint};

/// The number of a fact in the records of one snapshot.
///
/// A snapshot that is made from another one keeps the numbers of the facts that it reuses, so a shared cell stays valid.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct FactNumber(usize);

/// Everything that the published value of a fact depends on.
#[derive(Clone, Debug)]
struct FactRecord {
    key: Arc<CompilationFactKey>,
    facts: Arc<[FactNumber]>,
    inputs: Arc<[(CompilationInputKey, InputFingerprint)]>,
}

/// The dependency records of the facts that a snapshot has published.
#[derive(Clone, Debug, Default)]
pub(super) struct FactRecords {
    numbers: HashMap<Arc<CompilationFactKey>, FactNumber>,
    /// The record of each number, none for the facts that an update invalidated.
    records: Vec<Option<FactRecord>>,
    unused: Vec<FactNumber>,
}

impl FactRecords {
    /// Records that the value of `key` depends on `facts` and `inputs`, in place of what an earlier value depended on.
    pub(super) fn insert(
        &mut self,
        key: Arc<CompilationFactKey>,
        facts: impl Into<Arc<[FactNumber]>>,
        inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    ) -> FactNumber {
        let number = *self.numbers.entry(Arc::clone(&key)).or_insert_with(|| {
            self.unused.pop().unwrap_or_else(|| {
                self.records.push(None);

                FactNumber(self.records.len() - 1)
            })
        });

        self.records[number.0] = Some(FactRecord {
            key,
            facts: facts.into(),
            inputs: inputs.into_iter().collect(),
        });

        number
    }

    pub(super) fn number(&self, key: &CompilationFactKey) -> Option<FactNumber> {
        self.numbers.get(key).copied()
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &CompilationFactKey> {
        self.records().map(|(_, record)| record.key.as_ref())
    }

    /// Splits the facts into the ones that still hold with `inputs` and the keys of the ones that don't.
    pub(super) fn retained(
        &self,
        inputs: &CompilationInputs,
        identity_namespace_matches: bool,
    ) -> (Self, BTreeSet<CompilationFactKey>) {
        let dependents = self.dependents();
        let mut is_invalid = vec![false; self.records.len()];

        let mut pending = self
            .records()
            .filter(|(_, record)| is_outdated(record, inputs, identity_namespace_matches))
            .map(|(number, _)| number)
            .collect::<Vec<_>>();

        while let Some(number) = pending.pop() {
            if !std::mem::replace(&mut is_invalid[number.0], true) {
                pending.extend_from_slice(&dependents[number.0]);
            }
        }

        let mut retained = self.clone();
        let mut invalidated = BTreeSet::new();

        for (index, _) in is_invalid.iter().enumerate().filter(|(_, is_invalid)| **is_invalid) {
            // No retained fact depends on an invalidated one and no reused cell names it, so its number is free again.
            if let Some(record) = retained.records[index].take() {
                retained.numbers.remove(&record.key);
                retained.unused.push(FactNumber(index));
                invalidated.insert(Arc::unwrap_or_clone(record.key));
            }
        }

        (retained, invalidated)
    }

    #[cfg(test)]
    pub(super) fn dependencies(&self, key: &CompilationFactKey) -> Option<Box<[CompilationFactKey]>> {
        let record = self.record(*self.numbers.get(key)?)?;

        let mut keys = record
            .facts
            .iter()
            .filter_map(|fact| self.record(*fact))
            .map(|record| record.key.as_ref().clone())
            .collect::<Box<[_]>>();

        keys.sort_unstable();

        Some(keys)
    }

    #[cfg(test)]
    pub(super) fn input_dependencies(&self, key: &CompilationFactKey) -> Option<Box<[CompilationInputKey]>> {
        let record = self.record(*self.numbers.get(key)?)?;

        Some(record.inputs.iter().map(|(key, _)| key.clone()).collect())
    }

    #[cfg(test)]
    fn record(&self, number: FactNumber) -> Option<&FactRecord> {
        self.records.get(number.0)?.as_ref()
    }

    fn records(&self) -> impl Iterator<Item = (FactNumber, &FactRecord)> {
        self.records
            .iter()
            .enumerate()
            .filter_map(|(index, record)| record.as_ref().map(|record| (FactNumber(index), record)))
    }

    fn dependents(&self) -> Vec<Vec<FactNumber>> {
        let mut dependents = vec![Vec::new(); self.records.len()];

        for (number, record) in self.records() {
            for fact in &*record.facts {
                dependents[fact.0].push(number);
            }
        }

        dependents
    }
}

/// Whether the inputs that `record` depends on directly have changed, or its key means something else with new inputs.
fn is_outdated(record: &FactRecord, inputs: &CompilationInputs, identity_namespace_matches: bool) -> bool {
    (!identity_namespace_matches && !record.key.has_stable_snapshot_identity())
        || record.inputs.iter().any(|(key, value)| inputs.get(key) != Some(*value))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use super::{FactNumber, FactRecords};
    use crate::fact::{CompilationFactKey, CompilationInputKey, CompilationInputs, InputFingerprint};

    #[test]
    fn a_new_fact_takes_over_the_number_of_an_invalidated_one() {
        let mut inputs = CompilationInputs::default();

        inputs.insert(CompilationInputKey::ProductKind, &0_u8);

        let input = inputs.get(&CompilationInputKey::ProductKind).expect("the input is set");
        let mut records = FactRecords::default();

        let kept = insert(&mut records, CompilationFactKey::SyntaxTree, BTreeMap::new());

        let outdated = insert(
            &mut records,
            CompilationFactKey::DeclaredUnits,
            BTreeMap::from([(CompilationInputKey::ProductKind, input)]),
        );

        let (mut updated, invalidated) = records.retained(&CompilationInputs::default(), true);

        assert_eq!(invalidated, BTreeSet::from([CompilationFactKey::DeclaredUnits]));
        assert_eq!(updated.number(&CompilationFactKey::DeclaredUnits), None);
        assert_eq!(updated.number(&CompilationFactKey::SyntaxTree), Some(kept));

        let new = insert(&mut updated, CompilationFactKey::DeclarationTable, BTreeMap::new());

        assert_eq!(new, outdated);
        assert_eq!(records.number(&CompilationFactKey::DeclaredUnits), Some(outdated));
    }

    fn insert(
        records: &mut FactRecords,
        key: CompilationFactKey,
        inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    ) -> FactNumber {
        records.insert(Arc::new(key), [], inputs)
    }
}
