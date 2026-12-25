use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_base::ContentHashBuilder;
use bray_source::SourceId;

use super::{CompilationFactKey, CompilationInputKey, CompilationInputs, InputFingerprint};

/// How many facts a chain of snapshots can drop for each one that it holds, before a snapshot starts without results.
///
/// A larger number keeps more leftovers. A smaller one computes the facts that still hold again more often.
const DROPPED_PER_FACT: usize = 16;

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
    is_published: bool,
}

/// A source whose text an update replaces.
#[derive(Debug)]
pub(crate) struct SourceEdit {
    pub(crate) source: SourceId,
    /// The recorded surface and bodies whose content is the same as before.
    pub(crate) kept: Vec<CompilationFactKey>,
}

impl SourceEdit {
    pub(crate) fn keeps_surface(&self) -> bool {
        self.kept.contains(&CompilationFactKey::SurfaceSyntax(self.source))
    }
}

/// The dependency records of the facts that a snapshot has published.
#[derive(Clone, Debug, Default)]
pub(super) struct FactRecords {
    numbers: HashMap<Arc<CompilationFactKey>, FactNumber, ContentHashBuilder>,
    /// The record of each number, none for the facts that an update invalidated.
    records: Vec<Option<FactRecord>>,
    unused: Vec<FactNumber>,
    /// The number of facts that the updates of this chain of snapshots have dropped.
    dropped: usize,
}

impl FactRecords {
    /// Records that the value of `key` depends on `facts` and `inputs`, in place of what an earlier value depended on.
    pub(super) fn insert(
        &mut self,
        key: Arc<CompilationFactKey>,
        facts: impl Into<Arc<[FactNumber]>>,
        inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    ) -> FactNumber {
        let number = self.reserve(&key);

        self.records[number.0] = Some(FactRecord {
            key,
            facts: facts.into(),
            inputs: inputs.into_iter().collect(),
            is_published: true,
        });

        number
    }

    /// Returns the number of a fact that may still be in evaluation. A fact without a value never holds after an update.
    pub(super) fn reserve(&mut self, key: &Arc<CompilationFactKey>) -> FactNumber {
        if let Some(number) = self.number(key) {
            return number;
        }

        let record = FactRecord {
            key: Arc::clone(key),
            facts: Arc::default(),
            inputs: Arc::default(),
            is_published: false,
        };

        let number = self.unused.pop().unwrap_or_else(|| {
            self.records.push(None);

            FactNumber(self.records.len() - 1)
        });

        self.records[number.0] = Some(record);
        self.numbers.insert(Arc::clone(key), number);

        number
    }

    pub(super) fn number(&self, key: &CompilationFactKey) -> Option<FactNumber> {
        self.numbers.get(key).copied()
    }

    /// Returns whether what the dropped facts left behind can outweigh the facts that still hold.
    ///
    /// A dropped fact can leave semantic values behind, and facts that only it needed. These stay valid, so no update
    /// drops them.
    pub(super) fn are_worn_out(&self) -> bool {
        self.dropped / DROPPED_PER_FACT > self.numbers.len()
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &CompilationFactKey> {
        self.records().map(|(_, record)| record.key.as_ref())
    }

    /// Splits the facts into the ones that still hold with `inputs` and the keys of the ones that don't.
    ///
    /// `edits` name the sources that are parsed already. The surface or a body of such a source keeps its number when its
    /// content is still the same, so what depends on nothing else of the source holds too.
    pub(super) fn retained(
        &self,
        inputs: &CompilationInputs,
        identity_namespace_matches: bool,
        edits: &[SourceEdit],
    ) -> (Self, BTreeSet<CompilationFactKey>) {
        let kept = edits
            .iter()
            .flat_map(|edit| &edit.kept)
            .filter_map(|key| self.number(key))
            .collect::<BTreeSet<_>>();

        let dependents = self.dependents();
        let mut is_invalid = vec![false; self.records.len()];

        let mut pending = self
            .records()
            .filter(|(_, record)| is_outdated(record, inputs, identity_namespace_matches))
            .map(|(number, _)| number)
            .collect::<Vec<_>>();

        while let Some(number) = pending.pop() {
            if !kept.contains(&number) && !std::mem::replace(&mut is_invalid[number.0], true) {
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

        retained.dropped += invalidated.len();

        for edit in edits {
            retained.insert_edit(edit, inputs);
        }

        (retained, invalidated)
    }

    /// Records the syntax that the update has already made for an edited source.
    fn insert_edit(&mut self, edit: &SourceEdit, inputs: &CompilationInputs) {
        let input = CompilationInputKey::Source(edit.source);
        let fingerprint = inputs.get(&input).expect("an edited source is an input");

        let syntax = self.insert(
            Arc::new(CompilationFactKey::SourceUnitSyntax(edit.source)),
            [],
            BTreeMap::from([(input, fingerprint)]),
        );

        for key in &edit.kept {
            self.insert(Arc::new(key.clone()), [syntax], BTreeMap::new());
        }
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
    !record.is_published
        || (!identity_namespace_matches && !record.key.has_stable_snapshot_identity())
        || record.inputs.iter().any(|(key, value)| inputs.get(key) != Some(*value))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use bray_source::SourceId;

    use super::{FactNumber, FactRecords, SourceEdit};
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
            CompilationFactKey::CheckDiagnostics,
            BTreeMap::from([(CompilationInputKey::ProductKind, input)]),
        );

        let (mut updated, invalidated) = records.retained(&CompilationInputs::default(), true, &[]);

        assert_eq!(invalidated, BTreeSet::from([CompilationFactKey::CheckDiagnostics]));
        assert_eq!(updated.number(&CompilationFactKey::CheckDiagnostics), None);
        assert_eq!(updated.number(&CompilationFactKey::SyntaxTree), Some(kept));

        let new = insert(&mut updated, CompilationFactKey::DeclarationTable, BTreeMap::new());

        assert_eq!(new, outdated);
        assert_eq!(records.number(&CompilationFactKey::CheckDiagnostics), Some(outdated));
    }

    #[test]
    fn a_fact_that_depends_on_an_unpublished_one_does_not_hold_after_an_update() {
        let mut records = FactRecords::default();
        let unpublished = records.reserve(&Arc::new(CompilationFactKey::SyntaxTree));

        records.insert(Arc::new(CompilationFactKey::CheckDiagnostics), [unpublished], BTreeMap::new());

        let (_, invalidated) = records.retained(&CompilationInputs::default(), true, &[]);

        assert_eq!(
            invalidated,
            BTreeSet::from([
                CompilationFactKey::SyntaxTree,
                CompilationFactKey::CheckDiagnostics
            ])
        );
    }

    #[test]
    fn a_kept_surface_shields_its_dependents_from_an_edit() {
        assert_eq!(
            invalidated_by_edit(true),
            BTreeSet::from([
                CompilationFactKey::SourceUnitSyntax(SourceId::new(0)),
                CompilationFactKey::SyntaxTree,
            ])
        );
    }

    #[test]
    fn a_changed_surface_invalidates_its_dependents() {
        assert_eq!(
            invalidated_by_edit(false),
            BTreeSet::from([
                CompilationFactKey::SourceUnitSyntax(SourceId::new(0)),
                CompilationFactKey::SurfaceSyntax(SourceId::new(0)),
                CompilationFactKey::SyntaxTree,
                CompilationFactKey::DeclarationTable,
            ])
        );
    }

    /// Edits a source that the syntax tree reads whole and the declaration table through its surface.
    fn invalidated_by_edit(keeps_surface: bool) -> BTreeSet<CompilationFactKey> {
        let source = SourceId::new(0);
        let input = CompilationInputKey::Source(source);

        let [before, after] = ["before", "after"].map(|text| {
            let mut inputs = CompilationInputs::default();

            inputs.insert(input.clone(), text);

            inputs
        });

        let fingerprint = before.get(&input).expect("the source is an input");
        let mut records = FactRecords::default();

        let syntax = insert(
            &mut records,
            CompilationFactKey::SourceUnitSyntax(source),
            BTreeMap::from([(input, fingerprint)]),
        );

        records.insert(Arc::new(CompilationFactKey::SyntaxTree), [syntax], BTreeMap::new());

        let surface = records.insert(Arc::new(CompilationFactKey::SurfaceSyntax(source)), [syntax], BTreeMap::new());

        records.insert(Arc::new(CompilationFactKey::DeclarationTable), [surface], BTreeMap::new());

        let kept = keeps_surface
            .then_some(CompilationFactKey::SurfaceSyntax(source))
            .into_iter()
            .collect();

        let (updated, invalidated) = records.retained(&after, true, &[SourceEdit { source, kept }]);

        // The update replaces the syntax of the source, so its record is there again.
        assert!(updated.number(&CompilationFactKey::SourceUnitSyntax(source)).is_some());

        invalidated
    }

    fn insert(
        records: &mut FactRecords,
        key: CompilationFactKey,
        inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    ) -> FactNumber {
        records.insert(Arc::new(key), [], inputs)
    }
}
