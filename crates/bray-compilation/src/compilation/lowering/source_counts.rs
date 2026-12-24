//! How proofs count the elements of the sources of array generators.

use std::collections::{BTreeMap, BTreeSet};

use bray_checker::SemanticUnitContext;
use bray_checker::flow::{RemainingFunction, SourceCount};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirRequiredProof, MirUnit};
use bray_symbols::{
    CallImplementation, CheckedConstraintKind, ImplementationInstanceId, ImplementationSelection, TypeId,
};

use super::super::Compilation;
use super::super::implementation::{
    callable_instance, implementation_fulfillments, implementation_requirement, selected_callable,
};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns how to count the elements of each source that an array generator of a body iterates over, by the type of
    /// the cursor. A cursor that doesn't always know how many elements are left has no entry.
    pub(super) fn source_counts(
        &self,
        unit: &MirUnit,
        declaration: &SemanticUnitContext,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<TypeId, SourceCount>, FactQueryError> {
        let cursors = unit
            .required_proofs()
            .iter()
            .filter_map(|(_, proof)| match proof {
                MirRequiredProof::SourceFillsArray { cursor, .. } => {
                    Some(unit.storage(*cursor).expect("a storage belongs to its body").ty())
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        let mut counts = BTreeMap::new();

        if cursors.is_empty() {
            return Ok(counts);
        }

        let values = self.semantic_value_store()?;
        let checker = self.checker_context_for(declaration.key(), cancellation)?;
        let evidence = bray_checker::active_constraint_evidence(&checker, declaration, &mut DiagnosticBag::new())?;

        for cursor in cursors {
            let is_range = self
                .available_compiler_known_symbols()
                .unary_representation_argument(values, RepresentationRole::Range, cursor)
                .is_some();

            let count = if is_range {
                Some(SourceCount::Range)
            } else {
                self.counted_remaining(cursor, &evidence, cancellation)?
                    .map(SourceCount::Remaining)
            };

            counts.extend(count.map(|count| (cursor, count)));
        }

        Ok(counts)
    }

    /// Returns the `remaining` function of a cursor type that meets `CountedIterator` where the `evidence` constraints
    /// hold, or `None` when the type doesn't meet it.
    fn counted_remaining(
        &self,
        cursor: TypeId,
        evidence: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<RemainingFunction>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let finite = implementation_requirement(values, cursor, self.finite_iterator_trait()?, [], [])?;
        let counted = implementation_requirement(values, cursor, self.counted_iterator_trait()?, [], [])?;

        // The generic arguments select the implementation later.
        if evidence.contains(&CheckedConstraintKind::TraitSatisfaction {
            subject: cursor,
            application: counted.trait_application(),
        }) {
            let member = self.counted_iterator_remaining()?;
            let arguments = values.trait_application_data(counted.trait_application()).substitution();

            let (_, result) = self.declared_inputs(member.into(), cancellation)?;

            return Ok(Some(RemainingFunction {
                callable: callable_instance(values, member.into(), [arguments])?,
                implementation: CallImplementation::Required(finite),
                result,
            }));
        }

        let selection = self.implementation_selection_with_constraint_evidence(finite, evidence, cancellation)?;

        let ImplementationSelection::Selected(implementation) = *selection.value() else {
            return Ok(None);
        };

        if self.implementation_meets_refinement(
            (cursor, counted.trait_application()),
            implementation,
            evidence,
            cancellation,
        )? {
            self.remaining_function(implementation, cancellation)
        } else {
            Ok(None)
        }
    }

    /// Returns the `remaining` function that an implementation of `FiniteIterator` declares, or `None` when it keeps the
    /// default one, which returns `none`.
    pub(super) fn remaining_function(
        &self,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<Option<RemainingFunction>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let instance = values.implementation_instance_data(implementation);
        let fulfillments = implementation_fulfillments(&context, instance.definition())?;

        let Some(declared) = selected_callable(&context, fulfillments.callables, self.finite_iterator_remaining()?)?
        else {
            return Ok(None);
        };

        // The result is `usize` or `usize?`, whatever the generic arguments are.
        let (_, result) = self.declared_inputs(declared.into(), cancellation)?;

        Ok(Some(RemainingFunction {
            callable: callable_instance(values, declared.into(), [instance.substitution()])?,
            implementation: CallImplementation::Selected(implementation),
            result,
        }))
    }
}
