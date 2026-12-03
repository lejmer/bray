use std::sync::Arc;

use bray_symbols::SemanticValue;

use super::super::model::{InterfaceIds, InterfaceSemanticRecordKind, InterfaceSemantics, Renumber};
use super::model::{InterfaceSemanticCommitError, InterfaceSemanticIdRemap, InterfaceSemanticTableKind};
use crate::InterfaceSymbolReference;

pub(super) fn commit_fragment(
    mut fragment: InterfaceSemantics,
    remap: &InterfaceSemanticIdRemap,
) -> Result<InterfaceSemantics, InterfaceSemanticCommitError> {
    remap.validate(&fragment)?;

    if let Some(table) = unexpected_package_table(&fragment) {
        return Err(InterfaceSemanticCommitError::UnexpectedPackageRecord(table));
    }

    renumber(&mut fragment.constraints, remap)?;
    renumber(&mut fragment.callable_contracts, remap)?;
    renumber(&mut fragment.callable_signatures, remap)?;
    renumber(&mut fragment.declared_types, remap)?;
    renumber(&mut fragment.predicate_definitions, remap)?;
    renumber(&mut fragment.type_representations, remap)?;
    renumber(&mut fragment.declaration_templates, remap)?;

    Ok(fragment)
}

fn renumber<T: SemanticValue<InterfaceIds, Mapped<InterfaceIds> = T>>(
    records: &mut Arc<[T]>,
    remap: &InterfaceSemanticIdRemap,
) -> Result<(), InterfaceSemanticCommitError> {
    *records = records.iter().map(|record| record.map_ids(&mut Renumber(remap))).collect::<Result<_, _>>()?;

    Ok(())
}

fn unexpected_package_table(fragment: &InterfaceSemantics) -> Option<InterfaceSemanticTableKind> {
    [
        (
            !fragment.implementations.is_empty(),
            InterfaceSemanticTableKind::Implementation,
        ),
        (
            !fragment.coherence.is_empty(),
            InterfaceSemanticTableKind::Coherence,
        ),
        (
            !fragment.target_dependencies.is_empty(),
            InterfaceSemanticTableKind::TargetDependency,
        ),
        (
            !fragment.abi_dependencies.is_empty(),
            InterfaceSemanticTableKind::AbiDependency,
        ),
        (
            !fragment.runtime_requirements.is_empty(),
            InterfaceSemanticTableKind::RuntimeRequirement,
        ),
        (
            !fragment.provenance.is_empty(),
            InterfaceSemanticTableKind::Provenance,
        ),
    ]
    .into_iter()
    .find_map(|(present, table)| present.then_some(table))
}

pub(super) fn normalize_records<T>(
    records: &mut Arc<[T]>,
    kind: InterfaceSemanticRecordKind,
    same_key: impl Fn(&T, &T) -> bool,
    owner: impl Fn(&T) -> InterfaceSymbolReference,
) -> Result<(), InterfaceSemanticCommitError>
where
    T: Clone + Ord,
{
    let mut normalized = records.iter().cloned().collect::<Vec<_>>();

    normalized.sort_unstable();

    for pair in normalized.windows(2) {
        if same_key(&pair[0], &pair[1]) && pair[0] != pair[1] {
            return Err(InterfaceSemanticCommitError::ConflictingRecord {
                owner: owner(&pair[1]),
                kind,
            });
        }
    }

    normalized.dedup();
    *records = normalized.into();

    Ok(())
}

pub(super) fn extend_records<T: Clone>(
    records: &mut Arc<[T]>,
    additions: impl IntoIterator<Item = T>,
) {
    let mut combined = Vec::with_capacity(records.len());

    combined.extend(records.iter().cloned());
    combined.extend(additions);
    *records = combined.into();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::super::model::{
        InterfaceCallableContract, InterfaceConstantTerm, InterfaceConstantTermId,
        InterfaceDeclaredType, InterfaceDependencyContract, InterfaceDependencyContractId,
        InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSourceProvenance, InterfaceType,
        InterfaceTypeId,
    };
    use super::super::commit::commit_interface_semantic_fragments;
    use super::{InterfaceSemanticCommitError, InterfaceSemanticIdRemap, InterfaceSemanticTableKind};
    use bray_symbols::{
        CallableContractClause, CallableContractClauseKind, CallableContractSet, CallablePhaseBehavior,
        InterfaceSymbolId, PredicateDomain, PredicateSemanticSummary, SymbolOrdinal,
    };

    use crate::InterfaceSymbolReference;

    #[test]
    fn shared_fragment_types_receive_one_package_identity() {
        let base =
            InterfaceSemantics::new().with_values([], [InterfaceType::Tuple(Arc::new([]))], [], []);

        let fragments = [1, 2].map(|owner| {
            let fragment = InterfaceSemantics::new()
                .with_values([], [InterfaceType::Tuple(Arc::new([]))], [], [])
                .with_declared_types([InterfaceDeclaredType::new(
                    InterfaceSymbolReference::Local(InterfaceSymbolId::new(owner)),
                    InterfaceTypeId::new(0),
                )]);

            let remap =
                InterfaceSemanticIdRemap::new().with_values([], [InterfaceTypeId::new(0)], [], []);

            (fragment, remap)
        });

        let semantics = commit_interface_semantic_fragments(base, fragments)
            .unwrap_or_else(|error| panic!("fragments must commit: {error:?}"));

        assert_eq!(semantics.types().len(), 1);
        assert_eq!(semantics.declared_types().len(), 2);

        assert!(
            semantics
                .declared_types()
                .iter()
                .all(|declaration| declaration.ty() == InterfaceTypeId::new(0))
        );
    }

    #[test]
    fn renumbered_predicate_sets_follow_the_package_order() {
        let empty_tuple = InterfaceConstantTerm::Tuple(Arc::new([]));
        let empty_array = InterfaceConstantTerm::Array(Arc::new([]));
        let dependency = InterfaceDependencyContractId::new(0);

        let predicates = [0, 1].map(|term| {
            PredicateSemanticSummary::new(dependency)
                .with_condition(Some(InterfaceConstantTermId::new(term)), PredicateDomain::Value)
        });

        let clauses = predicates.iter().zip(0..).map(|(predicate, ordinal)| {
            CallableContractClause::new(
                SymbolOrdinal::new(ordinal),
                CallableContractClauseKind::Requires,
                *predicate,
            )
        });

        let base = InterfaceSemantics::new().with_values(
                [InterfaceDependencyContract::new([])],
                [],
                [],
                [empty_tuple.clone(), empty_array.clone()],
            );

        let fragment = InterfaceSemantics::new()
            .with_values(
                [InterfaceDependencyContract::new([])],
                [],
                [],
                [empty_array, empty_tuple],
            )
            .with_contracts(
                [],
                [InterfaceCallableContract::new(
                    InterfaceSymbolReference::Local(InterfaceSymbolId::new(1)),
                    CallableContractSet::new(
                        clauses,
                        CallablePhaseBehavior::empty(dependency),
                        None,
                    ),
                )],
            );

        // The package lists the two terms in the opposite order.
        let remap = InterfaceSemanticIdRemap::new().with_values(
            [dependency],
            [],
            [],
            [InterfaceConstantTermId::new(1), InterfaceConstantTermId::new(0)],
        );

        let semantics = commit_interface_semantic_fragments(base, [(fragment, remap)])
            .unwrap_or_else(|error| panic!("fragment must commit: {error:?}"));

        assert_eq!(
            semantics.callable_contracts()[0]
                .contract()
                .phase_behaviors()
                .invocation()
                .predicate_requirements(),
            predicates
        );
    }

    #[test]
    fn incomplete_fragment_reports_its_missing_table_reference() {
        let fragment =
            InterfaceSemantics::new().with_values([], [InterfaceType::Tuple(Arc::new([]))], [], []);

        let error = commit_interface_semantic_fragments(
            InterfaceSemantics::new(),
            [(fragment, InterfaceSemanticIdRemap::new())],
        )
        .expect_err("fragment without a type remap must be rejected");

        assert_eq!(
            error,
            InterfaceSemanticCommitError::MissingReference {
                table: InterfaceSemanticTableKind::Type,
                reference: 0,
            }
        );
    }

    #[test]
    fn conflicting_declaration_records_report_their_category() {
        let base = InterfaceSemantics::new().with_values(
            [],
            [
                InterfaceType::Tuple(Arc::new([])),
                InterfaceType::Tuple(Arc::new([InterfaceTypeId::new(0)])),
            ],
            [],
            [],
        );

        let owner = InterfaceSymbolReference::Local(InterfaceSymbolId::new(1));

        let fragments = [InterfaceTypeId::new(0), InterfaceTypeId::new(1)].map(|ty| {
            let fragment = InterfaceSemantics::new()
                .with_values([], [InterfaceType::Tuple(Arc::new([]))], [], [])
                .with_declared_types([InterfaceDeclaredType::new(
                    owner.clone(),
                    InterfaceTypeId::new(0),
                )]);

            let remap = InterfaceSemanticIdRemap::new().with_values([], [ty], [], []);

            (fragment, remap)
        });

        let error = commit_interface_semantic_fragments(base, fragments)
            .expect_err("conflicting declaration records must be rejected");

        assert_eq!(
            error,
            InterfaceSemanticCommitError::ConflictingRecord {
                owner,
                kind: InterfaceSemanticRecordKind::DeclaredType,
            }
        );
    }

    #[test]
    fn cyclic_fragment_types_report_their_table() {
        let fragment = InterfaceSemantics::new().with_values(
            [],
            [InterfaceType::Tuple(Arc::new([InterfaceTypeId::new(0)]))],
            [],
            [],
        );

        let remap =
            InterfaceSemanticIdRemap::new().with_values([], [InterfaceTypeId::new(0)], [], []);

        let error =
            commit_interface_semantic_fragments(InterfaceSemantics::new(), [(fragment, remap)])
                .expect_err("cyclic fragment type tables must be rejected");

        assert_eq!(
            error,
            InterfaceSemanticCommitError::CyclicReference(InterfaceSemanticTableKind::Type)
        );
    }

    #[test]
    fn package_records_report_their_exact_table() {
        let provenance = InterfaceSourceProvenance::try_new(
            InterfaceSymbolReference::Local(InterfaceSymbolId::new(1)),
            "src/example.bray",
            0,
            1,
        )
        .unwrap_or_else(|| panic!("test provenance must be valid"));

        let fragment = InterfaceSemantics::new().with_provenance([provenance]);

        let error = commit_interface_semantic_fragments(
            InterfaceSemantics::new(),
            [(fragment, InterfaceSemanticIdRemap::new())],
        )
        .expect_err("package records must be rejected from declaration fragments");

        assert_eq!(
            error,
            InterfaceSemanticCommitError::UnexpectedPackageRecord(
                InterfaceSemanticTableKind::Provenance
            )
        );
    }
}
