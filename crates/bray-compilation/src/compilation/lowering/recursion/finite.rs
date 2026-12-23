//! Whether the cursors that promise to end do.

use std::collections::BTreeSet;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey, BoundUnitKind};
use bray_checker::body::{RemainingFunction, input_sizes};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_ir::{MirCallTarget, MirOperationId, MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, GenericOwnerId, GenericSubstitutionId, ImplementationInstanceData,
    ImplementationSelection, TypeId,
};

use super::super::super::Compilation;
use super::super::super::binder::visible_generic_parameters;
use super::super::super::implementation::{
    ImplementationHeader, fulfilled_callable, implementation_fulfillments, implementation_requirement,
    selected_callable,
};
use super::super::super::substitution::identity_substitution;
use super::super::clauses::source_span;
use super::super::elaboration::BodyAnalysis;
use super::super::limited::BodyScope;
use super::super::proofs::ProofUse;
use crate::fact::{CancellationToken, FactQueryError};

/// An implementation of `FiniteIterator`, and the `next` that it speaks of.
#[derive(Clone, Copy)]
struct CursorPromise<'a> {
    header: &'a ImplementationHeader,
    /// The constraints of the implementation.
    evidence: &'a [CheckedConstraintKind],
    /// The arguments that the implementation of `Iterator` gets for its generic parameters.
    iterator: GenericSubstitutionId,
}

/// What the body of a cursor's `next` breaks, with where it returns then.
enum BrokenCursorPromise {
    /// It can return an element without getting closer to its end.
    Ends(SourceSpan),
    /// It doesn't follow what the function at the second place says about how many elements are left.
    Counts(SourceSpan, SourceSpan),
}

impl Compilation {
    /// Returns the errors for the implementations of `FiniteIterator` in this package whose cursors may not end.
    pub(in crate::compilation) fn finite_iterator_errors(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let finite = self.finite_iterator_trait()?;
        let mut errors = DiagnosticBag::new();

        for (header, span) in self.declared_implementations(finite, cancellation)? {
            if let Some(error) = self.finite_iterator_error(&header, span, errors.len(), cancellation)? {
                errors.add(error);
            }
        }

        Ok(errors)
    }

    /// Returns the error for an implementation of `FiniteIterator`, declared at `span`, whose cursor may not end.
    fn finite_iterator_error(
        &self,
        header: &ImplementationHeader,
        span: SourceSpan,
        index: usize,
        cancellation: &CancellationToken,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let protocol = self.iteration_protocol()?;

        // The cursor needs an `Iterator` implementation wherever it implements `FiniteIterator`, which all the
        // constraints of the implementation show.
        let evidence = self
            .implementation_constraints(header, cancellation)?
            .into_iter()
            .map(|constraint| constraint.kind())
            .collect::<Vec<_>>();

        let requirement = implementation_requirement(values, header.subject(), protocol.iterator_trait(), [], [])?;
        let selection = self.implementation_selection_with_constraint_evidence(requirement, &evidence, cancellation)?;

        let ImplementationSelection::Selected(witness) = selection.value() else {
            let checker = self.checker_context(cancellation)?;
            let subject = bray_checker::diagnostic_type(&checker, header.subject()).map_err(FactQueryError::from)?;

            return Ok(Some(
                Diagnostic::new(
                    DiagnosticId::from_index(index),
                    DiagnosticKind::CheckingFiniteIteratorWithoutIterator,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(subject))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(
                    DiagnosticLabelKind::FiniteIteratorWithoutIterator,
                    span,
                )),
            ));
        };

        let iterator = values.implementation_instance_data(*witness);
        let fulfillments = implementation_fulfillments(&binding_context, iterator.definition())?;

        let Some(next) = selected_callable(&binding_context, fulfillments.callables, protocol.iterator_next())? else {
            return Ok(None);
        };

        // A built-in `next` ends by its own definition.
        let Some(key) = self.declared_unit_key(next.into(), BoundUnitKind::CallableBody)? else {
            return Ok(None);
        };

        let promise = CursorPromise {
            header,
            evidence: &evidence,
            iterator: iterator.substitution(),
        };

        let Some(broken) = self.broken_cursor_promise(&key, promise, cancellation)? else {
            return Ok(None);
        };

        let (returned, kind, label, related, note) = match broken {
            BrokenCursorPromise::Ends(returned) => (
                returned,
                DiagnosticKind::CheckingUnendingFiniteIterator,
                DiagnosticLabelKind::ElementWithoutProgress,
                DiagnosticRelatedLocation::new(DiagnosticRelatedLocationKind::FiniteIteratorPromise, span),
                DiagnosticNoteKind::ShrinkCursorBeforeElement,
            ),
            BrokenCursorPromise::Counts(returned, remaining) => (
                returned,
                DiagnosticKind::CheckingInexactRemainingCount,
                DiagnosticLabelKind::InexactRemainingCount,
                DiagnosticRelatedLocation::new(DiagnosticRelatedLocationKind::RemainingCount, remaining),
                DiagnosticNoteKind::KeepRemainingExact,
            ),
        };

        Ok(Some(
            Diagnostic::new(DiagnosticId::from_index(index), kind, SeverityKind::Error)
                .with_primary_span(returned)
                .with_label(DiagnosticLabel::primary(label, returned))
                .with_related_location(related)
                .with_note(DiagnosticNote::new(note)),
        ))
    }

    /// Returns where the body of a cursor's `next` breaks what the implementation of `FiniteIterator` promises.
    fn broken_cursor_promise(
        &self,
        key: &BoundUnitKey,
        promise: CursorPromise<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Option<BrokenCursorPromise>, FactQueryError> {
        // A body with errors of its own reports them.
        let Some((mir, _)) = self.body_before_check(key, cancellation)?.ok() else {
            return Ok(None);
        };

        let constants = self.semantic_value_store()?;
        let sizes = input_sizes(&mir, constants, &|ty| self.integer_representation(constants, ty));

        let remaining = self.declared_remaining(promise.header, cancellation)?;
        let steps = self.finite_steps_of_promise(&mir, promise, cancellation)?;

        let used = ProofUse::Cursor {
            remaining: remaining.as_ref().map(RemainingFunction::callee),
            steps: &steps,
        };

        let span = |source: Option<BoundSourceAnchor>| {
            source_span(source.map_or_else(|| key.source().syntax(), |source| source.syntax()))
        };

        let (_, broken) =
            self.analyze_body(mir, &EndCalls::new(), key, BodyScope::default(), cancellation, |analysis| {
                self.with_proofs_when(analysis, key, used, cancellation, |proofs| {
                    let endless = proofs
                        .obligations
                        .endless_element(&sizes, remaining.as_ref())
                        .map_err(FactQueryError::SemanticValueStore)?;

                    if let Some(call) = endless {
                        return Ok(Some(BrokenCursorPromise::Ends(span(call.source()))));
                    }

                    let Some(remaining) = &remaining else {
                        return Ok(None);
                    };

                    let inexact = proofs
                        .obligations
                        .inexact_remaining(remaining)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let Some(returned) = inexact else {
                        return Ok(None);
                    };

                    let declared = self
                        .declared_unit_key(remaining.callable.definition().symbol(), BoundUnitKind::CallableBody)?
                        .expect("an implementation of `remaining` in this package has a body");

                    Ok(Some(BrokenCursorPromise::Counts(
                        span(Some(returned)),
                        source_span(declared.source().syntax()),
                    )))
                })
            })?;

        Ok(broken)
    }

    /// Returns the calls of a cursor's `next` that take an element from another cursor whose type implements
    /// `FiniteIterator`.
    fn finite_steps_of_promise(
        &self,
        unit: &MirUnit,
        promise: CursorPromise<'_>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let mut steps = BTreeSet::new();

        for (id, cursor) in self.cursor_steps(unit, cancellation)? {
            // The body speaks of the parameters of its own implementation, and the constraints of those of the promise.
            let cursor = values
                .substitute_type(cursor, promise.iterator)
                .map_err(FactQueryError::SemanticValueStore)?;

            if self.is_finite_cursor(&context, cursor, promise.evidence, cancellation)? {
                steps.insert(id);
            }
        }

        Ok(steps)
    }

    /// Returns the calls of a body that take an element from a cursor whose type implements `FiniteIterator`, as far as
    /// the constraints around the body show.
    pub(in crate::compilation::lowering) fn finite_steps(
        &self,
        unit: &MirUnit,
        analysis: &BodyAnalysis<'_>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let calls = self.cursor_steps(unit, cancellation)?;
        let mut steps = BTreeSet::new();

        if calls.is_empty() {
            return Ok(steps);
        }

        let context = self.binding_context(cancellation)?;
        let declaration = analysis.context;
        let checker = self.checker_context_for(declaration.key(), cancellation)?;

        let mut evidence = bray_checker::active_constraint_evidence(&checker, declaration, &mut DiagnosticBag::new())?;

        evidence.extend(analysis.scope.guards());

        for (id, cursor) in calls {
            if self.is_finite_cursor(&context, cursor, &evidence, cancellation)? {
                steps.insert(id);
            }
        }

        Ok(steps)
    }

    /// Returns the calls of a body that take an element from a cursor, with the type of the cursor.
    fn cursor_steps(
        &self,
        unit: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(MirOperationId, TypeId)>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let next = self.iteration_protocol()?.iterator_next();
        let mut steps = Vec::new();

        for (id, operation) in unit.operations_with_ids() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let MirCallTarget::Direct(callee) = call.target() else {
                continue;
            };

            let member = match callee.instance().definition().symbol() {
                AnySymbolId::TraitCallableMember(member) => Some(member),
                AnySymbolId::TraitCallableFulfillment(fulfillment) => fulfilled_callable(&context, fulfillment)?,
                _ => None,
            };

            if member != Some(next) {
                continue;
            }

            let Some(receiver) = call.arguments().first() else {
                continue;
            };

            let receiver = unit.operand_type(receiver.value()).expect("an argument belongs to its body");

            steps.push((id, values.unborrowed_type(receiver)));
        }

        Ok(steps)
    }

    /// Returns the `remaining` function that an implementation of `FiniteIterator` declares, for its own generic
    /// parameters.
    fn declared_remaining(
        &self,
        header: &ImplementationHeader,
        cancellation: &CancellationToken,
    ) -> Result<Option<RemainingFunction>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let owner = GenericOwnerId::try_new(header.implementation().into_any())
            .expect("an implementation can have generic parameters");

        let substitution = identity_substitution(
            values,
            owner,
            &visible_generic_parameters(self.symbol_graph()?, header.implementation().into_any()),
        )?;

        let implementation = values
            .intern_implementation_instance(ImplementationInstanceData::new(header.implementation(), substitution))
            .map_err(FactQueryError::SemanticValueStore)?;

        self.remaining_function(implementation, cancellation)
    }
}
