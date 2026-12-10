use std::sync::Arc;

use super::failure::CapturedFailureOutcome;
use super::outcome::CapturedValueOutcome;

pub(super) trait CapturedStorageRow<Subject, Projection> {
    fn references(&self) -> &[super::super::DependencyBorrowRelation<Subject, Projection>];
    fn stored_values(&self) -> &[super::super::DependencyStoredValue<Subject>];
    fn inactive_payloads(&self) -> &[Subject];
}

impl<Subject, Input, Projection, Static, Guard, OwnedProjection, Callee, Variant, Report, Effect, WitnessSubject>
    CapturedStorageRow<Subject, Projection>
    for CapturedValueOutcome<
        Subject,
        Input,
        Projection,
        Static,
        Guard,
        OwnedProjection,
        Callee,
        Variant,
        Report,
        Effect,
        WitnessSubject,
    >
{
    fn references(&self) -> &[super::super::DependencyBorrowRelation<Subject, Projection>] {
        &self.references
    }

    fn stored_values(&self) -> &[super::super::DependencyStoredValue<Subject>] {
        &self.stored_values
    }

    fn inactive_payloads(&self) -> &[Subject] {
        &self.inactive_payloads
    }
}

impl<Guard, Report, Effect, Write, Subject, Projection> CapturedStorageRow<Subject, Projection>
    for CapturedFailureOutcome<Guard, Report, Effect, Write, Subject, Projection>
{
    fn references(&self) -> &[super::super::DependencyBorrowRelation<Subject, Projection>] {
        &self.references
    }

    fn stored_values(&self) -> &[super::super::DependencyStoredValue<Subject>] {
        &self.stored_values
    }

    fn inactive_payloads(&self) -> &[Subject] {
        &[]
    }
}

/// Each possible effect once. An effect that happened under different path conditions keeps no condition.
pub fn guarded_effects<Effect: Ord, Guard: Ord>(
    effects: impl IntoIterator<Item = super::outcome::GuardedEffect<Effect, Guard>>,
) -> Arc<[super::outcome::GuardedEffect<Effect, Guard>]> {
    let mut merged = std::collections::BTreeMap::new();

    for super::outcome::GuardedEffect { effect, guard } in effects {
        match merged.entry(effect) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(guard);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if *entry.get() != guard {
                    entry.insert(None);
                }
            }
        }
    }

    merged
        .into_iter()
        .map(|(effect, guard)| super::outcome::GuardedEffect { effect, guard })
        .collect()
}

pub(super) fn normalize_references<Subject: Ord, Projection: Ord>(
    references: impl IntoIterator<Item = super::super::DependencyBorrowRelation<Subject, Projection>>,
) -> Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]> {
    let mut strongest = std::collections::BTreeMap::new();

    for relation in references {
        let provenance = relation.provenance();
        let key = relation.with_provenance(super::super::DependencyReferenceProvenance::Alternatives);

        strongest
            .entry(key)
            .and_modify(|current: &mut super::super::DependencyReferenceProvenance| {
                *current = (*current).min(provenance);
            })
            .or_insert(provenance);
    }

    bray_base::sorted_unique_shared_slice(
        strongest
            .into_iter()
            .map(|(relation, provenance)| relation.with_provenance(provenance)),
    )
}

pub(super) fn reference_origins<'a, Row, Subject, Projection>(
    rows: impl IntoIterator<Item = &'a Row>,
    contains: impl Fn(&Subject, &Subject) -> bool,
) -> Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]>
where
    Row: CapturedStorageRow<Subject, Projection> + 'a,
    Subject: Clone + Ord + 'a,
    Projection: Clone + Ord + 'a,
{
    use std::collections::{BTreeMap, BTreeSet};

    let rows = rows.into_iter().collect::<Vec<_>>();
    let mut destinations = BTreeMap::<_, (usize, BTreeSet<_>)>::new();

    for row in &rows {
        let mut established = BTreeSet::new();

        for reference in row.references() {
            let group = destinations.entry(reference.exit()).or_default();

            group.0 += usize::from(established.insert(reference.exit()));
            group.1.insert(reference.clone());
        }
    }

    bray_base::sorted_unique_shared_slice(destinations.into_iter().flat_map(
        |(destination, (established, mut relations))| {
            if established != rows.len()
                && rows.iter().any(|row| {
                    !row.references().iter().any(|relation| relation.exit() == destination)
                        && !row.inactive_payloads().iter().any(|payload| contains(payload, destination))
                })
            {
                // An unobserved slot in a feasible exit is unknown, even when other exits have bounds.
                relations.clear();
            } else if relations.iter().any(|relation| !relation.is_no_payload()) {
                relations.retain(|relation| !relation.is_no_payload());
            }

            let mut joined = BTreeMap::new();

            for relation in relations {
                let provenance = relation.provenance();
                let key = relation.with_provenance(super::super::DependencyReferenceProvenance::Alternatives);

                joined
                    .entry(key)
                    .and_modify(|previous: &mut super::super::DependencyReferenceProvenance| {
                        *previous = (*previous).max(provenance);
                    })
                    .or_insert(provenance);
            }

            let exact = joined.len() == 1;

            joined.into_iter().map(move |(relation, provenance)| {
                relation
                    .with_provenance(provenance)
                    .with_exactness(exact && provenance == super::super::DependencyReferenceProvenance::Exact)
            })
        },
    ))
}

pub(super) fn stored_dependencies<'a, Row, Subject, Projection>(
    rows: impl IntoIterator<Item = &'a Row>,
    contains: impl Fn(&Subject, &Subject) -> bool,
) -> Arc<[super::super::DependencyStoredValue<Subject>]>
where
    Row: CapturedStorageRow<Subject, Projection> + 'a,
    Subject: Clone + Ord + 'a,
    Projection: 'a,
{
    let mut rows = rows.into_iter();

    let Some(first) = rows.next() else {
        return Arc::new([]);
    };

    let Some(second) = rows.next() else {
        return first.stored_values().into();
    };

    let rows = [first, second].into_iter().chain(rows).collect::<Vec<_>>();

    let merged =
        super::super::DependencyStoredValue::normalize(rows.iter().flat_map(|row| row.stored_values().iter().cloned()));

    merged
        .iter()
        .cloned()
        .map(|value| {
            let destination = value.destination();

            if rows.iter().all(|row| {
                row.stored_values()
                    .binary_search_by(|incoming| incoming.destination().cmp(destination))
                    .is_ok()
                    || destination.dereferences() == 0
                        && row
                            .references()
                            .iter()
                            .any(|reference| reference.exit() == destination.subject() && reference.is_no_payload())
                    || row
                        .inactive_payloads()
                        .iter()
                        .any(|payload| contains(payload, destination.subject()))
            }) {
                value
            } else {
                value.incomplete()
            }
        })
        .collect()
}

pub(super) fn common_bindings<'a, Subject: Clone + Ord + 'a, Value: Clone + Eq + 'a>(
    mut rows: impl Iterator<Item = &'a [(Subject, Value)]> + Clone,
    unknown: &Value,
) -> Arc<[(Subject, Value)]> {
    let Some(first) = rows.next() else {
        return Arc::new([]);
    };

    first
        .iter()
        .filter_map(|(destination, value)| {
            let mut matches = true;

            for row in rows.clone() {
                let index = row.binary_search_by(|(other, _)| other.cmp(destination)).ok()?;

                matches &= value == &row[index].1;
            }

            Some((
                destination.clone(),
                if matches {
                    value.clone()
                } else {
                    unknown.clone()
                },
            ))
        })
        .collect()
}

/// Intersects the definite cell transfers supplied by every feasible outcome.
pub fn common_cell_changes<'a, Effect: Clone + Ord + 'a>(
    mut rows: impl Iterator<Item = Option<&'a Arc<[Effect]>>> + Clone,
) -> Option<Arc<[Effect]>> {
    let first = rows.next()??;

    if rows.clone().any(|row| row.is_none()) {
        return None;
    }

    if rows.clone().all(|row| row.is_some_and(|row| row == first)) {
        return Some(Arc::clone(first));
    }

    let common = first
        .iter()
        .filter(|effect| rows.clone().all(|row| row.is_some_and(|row| row.binary_search(effect).is_ok())))
        .cloned()
        .collect::<Vec<_>>();

    Some(common.into())
}
