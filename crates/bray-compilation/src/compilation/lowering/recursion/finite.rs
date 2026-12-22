//! Whether the cursors that promise to end do.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{ConstantCallee, CursorProgress, input_sizes};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_ir::{MirCallTarget, MirOperationId, MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallImplementation, CallableInstanceData, CheckedConstraintKind, GenericConstraintsQuery,
    GenericOwnerId, GenericSubstitutionId, ImplementationInstanceData, ImplementationInstanceId,
    ImplementationSelection, SymbolKey, SymbolQueryRequest, TypeId,
};

use super::super::super::Compilation;
use super::super::super::binder::{binding_query_error, visible_generic_parameters};
use super::super::super::implementation::{
    ImplementationHeader, callable_instance, fulfilled_callable, implementation_fulfillments,
    implementation_requirement, selected_callable,
};
use super::super::super::substitution::identity_substitution;
use super::super::super::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use super::super::clauses::source_span;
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

impl Compilation {
    /// Returns the errors for the implementations of `FiniteIterator` in this package whose cursors may not end.
    pub(in crate::compilation) fn finite_iterator_errors(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let finite = self.finite_iterator_trait()?;
        let values = self.semantic_value_store()?;
        let headers = std::sync::Arc::clone(self.implementation_header_index(cancellation)?.value());
        let mut errors = DiagnosticBag::new();

        for header in headers.headers() {
            if values.trait_application_data(header.trait_application()).definition() != finite {
                continue;
            }

            // The built-in implementations and those of other packages are checked where they are declared.
            let Some(span) = self.implementation_span(header)? else {
                continue;
            };

            if let Some(error) = self.finite_iterator_error(header, span, errors.len(), cancellation)? {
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
        let owner = GenericOwnerId::try_new(header.implementation().into_any())
            .expect("an implementation can have generic constraints");

        let constraints = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let evidence = constraints
            .value()
            .constraints()
            .iter()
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

        let Some(returned) = self.unending_return(&key, promise, cancellation)? else {
            return Ok(None);
        };

        Ok(Some(
            Diagnostic::new(
                DiagnosticId::from_index(index),
                DiagnosticKind::CheckingUnendingFiniteIterator,
                SeverityKind::Error,
            )
            .with_primary_span(returned)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ElementWithoutProgress, returned))
            .with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::FiniteIteratorPromise,
                span,
            ))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::ShrinkCursorBeforeElement)),
        ))
    }

    /// Returns where the body of a cursor's `next` can return an element without the cursor getting closer to its end.
    fn unending_return(
        &self,
        key: &BoundUnitKey,
        promise: CursorPromise<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Option<SourceSpan>, FactQueryError> {
        // A body with errors of its own reports them.
        let Some((mir, _)) = self.body_before_check(key, cancellation)?.ok() else {
            return Ok(None);
        };

        let constants = self.semantic_value_store()?;
        let sizes = input_sizes(&mir, constants, &|ty| self.integer_representation(constants, ty));

        let progress = CursorProgress {
            steps: self.finite_steps(&mir, promise, cancellation)?,
            remaining: self.declared_remaining(promise.header, cancellation)?,
        };

        let used = ProofUse::Cursor {
            remaining: progress.remaining.map(|(callable, implementation, _)| {
                ConstantCallee::Function(callable, Some(CallImplementation::Selected(implementation)))
            }),
        };

        let (_, endless) =
            self.analyze_body(mir, &EndCalls::new(), key, BodyScope::default(), cancellation, |analysis| {
                self.with_proofs_when(analysis, key, used, cancellation, |proofs| {
                    proofs
                        .obligations
                        .endless_element(&sizes, &progress)
                        .map_err(FactQueryError::SemanticValueStore)
                })
            })?;

        Ok(endless
            .as_ref()
            .map(|call| source_span(call.source().map_or_else(|| key.source().syntax(), |source| source.syntax()))))
    }

    /// Returns the calls of a body that take an element from a cursor whose type implements `FiniteIterator`.
    fn finite_steps(
        &self,
        unit: &MirUnit,
        promise: CursorPromise<'_>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let next = self.iteration_protocol()?.iterator_next();
        let mut steps = BTreeSet::new();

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

            // The body speaks of the parameters of its own implementation, and the constraints of those of the promise.
            let cursor = values
                .substitute_type(values.unborrowed_type(receiver), promise.iterator)
                .map_err(FactQueryError::SemanticValueStore)?;

            if self.is_finite_cursor(&context, cursor, promise.evidence, cancellation)? {
                steps.insert(id);
            }
        }

        Ok(steps)
    }

    /// Returns the `remaining` function that an implementation of `FiniteIterator` declares, with the type of its result.
    /// The default one returns `none`, so it shows nothing.
    fn declared_remaining(
        &self,
        header: &ImplementationHeader,
        cancellation: &CancellationToken,
    ) -> Result<Option<(CallableInstanceData, ImplementationInstanceId, TypeId)>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let fulfillments = implementation_fulfillments(&context, header.implementation())?;

        let Some(declared) = selected_callable(&context, fulfillments.callables, self.finite_iterator_remaining()?)?
        else {
            return Ok(None);
        };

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

        let callable = callable_instance(values, declared.into(), [substitution])?;

        let (_, result) = self.declared_inputs(declared.into(), cancellation)?;

        Ok(Some((callable, implementation, result)))
    }

    /// Returns where an implementation is declared in the source of this package.
    fn implementation_span(&self, header: &ImplementationHeader) -> Result<Option<SourceSpan>, FactQueryError> {
        let Some(declaration) = self
            .symbol_graph()?
            .symbol_key(header.implementation().into_any())
            .and_then(SymbolKey::source_declaration_id)
        else {
            return Ok(None);
        };

        let source_graph = self.product_source_graph()?;

        let record = source_graph.declarations().declaration(declaration).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(header.implementation().into_any()),
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
            )
        })?;

        let anchor = record.syntax_anchor();

        Ok(Some(SourceSpan::new(anchor.source_id(), anchor.range())))
    }
}
