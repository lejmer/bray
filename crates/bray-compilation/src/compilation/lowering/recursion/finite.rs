//! Whether the cursors that promise to end do.

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{BodyLocation, endless_call, input_sizes};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_ir::{MirImmediateValue, MirOperand, MirTerminatorKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{ConstantValueKind, ImplementationSelection, SemanticValueStore, SymbolKey};

use super::super::super::Compilation;
use super::super::super::implementation::{
    ImplementationHeader, implementation_fulfillments, implementation_requirement, selected_callable,
};
use super::super::super::operation::{constraint_evidence, enclosing_generic_constraints};
use super::super::super::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use super::super::clauses::source_span;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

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

        let protocol = self.available_compiler_known_symbols().iteration_protocol().ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(CompilationFactKey::ProductSemantics),
                SemanticQueryViolation::Missing(SemanticDataKind::IterationProtocol),
            )
        })?;

        // The cursor needs an `Iterator` implementation wherever it implements `FiniteIterator`.
        let mut diagnostics = DiagnosticBag::new();

        let constraints =
            enclosing_generic_constraints(&binding_context, header.implementation().into_any(), &mut diagnostics)?;

        let requirement = implementation_requirement(values, header.subject(), protocol.iterator_trait(), [], [])?;

        let selection = self.implementation_selection_with_constraint_evidence(
            requirement,
            &constraint_evidence(&constraints),
            cancellation,
        )?;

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

        let iterator = values.implementation_instance_data(*witness).definition();
        let fulfillments = implementation_fulfillments(&binding_context, iterator)?;

        let Some(next) = selected_callable(&binding_context, fulfillments.callables, protocol.iterator_next())? else {
            return Ok(None);
        };

        // A built-in `next` ends by its own definition.
        let Some(key) = self.declared_unit_key(next.into(), BoundUnitKind::CallableBody)? else {
            return Ok(None);
        };

        let Some(returned) = self.unending_return(&key, cancellation)? else {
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
        cancellation: &CancellationToken,
    ) -> Result<Option<SourceSpan>, FactQueryError> {
        // A body with errors of its own reports them.
        let Some((mir, _)) = self.body_before_check(key, cancellation)?.ok() else {
            return Ok(None);
        };

        let constants = self.semantic_value_store()?;
        let sizes = input_sizes(&mir, constants, &|ty| self.is_unsigned_integer(constants, ty));
        let returns = element_returns(&mir, constants);

        let (_, calls) = self.analyze_body(mir, &EndCalls::new(), key, cancellation, |analysis| {
            self.with_proofs_when(analysis, key, true, cancellation, |proofs| {
                proofs
                    .obligations
                    .returned_sizes(&sizes, &returns)
                    .map_err(FactQueryError::SemanticValueStore)
            })
        })?;

        Ok(endless_call(&calls, &[sizes.len()])
            .map(|call| source_span(call.source().map_or_else(|| key.source().syntax(), |source| source.syntax()))))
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

/// Returns the returns of a body that may give an element, so every return but those of `none`.
fn element_returns(unit: &MirUnit, constants: &SemanticValueStore) -> Vec<BodyLocation> {
    unit.blocks_with_ids()
        .filter(|(_, block)| match block.terminator().kind() {
            MirTerminatorKind::Return {
                value: Some(MirOperand::Immediate { value: MirImmediateValue::NullableAbsent, .. }),
            } => false,
            MirTerminatorKind::Return { value: Some(MirOperand::Constant { value, .. }) } => {
                !matches!(constants.constant_value_data(*value).kind(), ConstantValueKind::NullableAbsent)
            }
            MirTerminatorKind::Return { .. } => true,
            _ => false,
        })
        .map(|(id, _)| BodyLocation::Terminator(id))
        .collect()
}
