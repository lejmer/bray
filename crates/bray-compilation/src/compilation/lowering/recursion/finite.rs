//! Whether the cursors that promise to end do.

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{BodyFacts, BodyLocation, input_sizes};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_ir::{MirBlockId, MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirTerminatorKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{
    ConstantValueKind, GenericConstraintsQuery, GenericOwnerId, ImplementationSelection, SemanticValueStore, SymbolKey,
    SymbolQueryRequest,
};

use super::super::super::Compilation;
use super::super::super::binder::binding_query_error;
use super::super::super::implementation::{
    ImplementationHeader, implementation_fulfillments, implementation_requirement, selected_callable,
};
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
        let sizes = input_sizes(&mir, constants, &|ty| self.integer_representation(constants, ty));
        let returns = element_returns(&mir, constants);

        let (_, endless) = self.analyze_body(mir, &EndCalls::new(), key, None, cancellation, |analysis| {
            self.with_proofs_when(analysis, key, true, cancellation, |proofs| {
                proofs
                    .obligations
                    .endless_return(&sizes, &returns)
                    .map_err(FactQueryError::SemanticValueStore)
            })
        })?;

        Ok(endless
            .as_ref()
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

/// Returns where a body may return an element, so every return but those of `none`. A return of a place that some
/// blocks lead to stands for each of those ways in, which the last store to the place on the way decides.
fn element_returns(unit: &MirUnit, constants: &SemanticValueStore) -> Vec<BodyLocation> {
    let shape = BodyFacts::new(unit);
    let mut found = Vec::new();

    for (id, block) in unit.blocks_with_ids() {
        let MirTerminatorKind::Return { value } = block.terminator().kind() else {
            continue;
        };

        let place = match value {
            Some(MirOperand::Copy(place) | MirOperand::Move(place)) if place.projections().is_empty() => place,
            Some(value) if is_absent(unit, constants, value) => continue,
            _ => {
                found.push(BodyLocation::Terminator(id));
                continue;
            }
        };

        let gives_element =
            |way| last_store(unit, &shape, way, place).is_none_or(|stored| !is_absent(unit, constants, stored));

        if last_store_in(unit, id, place).is_some() || shape.predecessors(id).is_empty() {
            if gives_element(id) {
                found.push(BodyLocation::Terminator(id));
            }
        } else {
            found.extend(
                shape
                    .predecessors(id)
                    .iter()
                    .filter(|way| gives_element(**way))
                    .map(|way| BodyLocation::Terminator(*way)),
            );
        }
    }

    found
}

/// Returns what was last stored to a place by the end of a block, looking back through blocks with one way in.
fn last_store<'unit>(
    unit: &'unit MirUnit,
    shape: &BodyFacts,
    mut block: MirBlockId,
    place: &MirPlace,
) -> Option<&'unit MirOperand> {
    let mut seen = std::collections::BTreeSet::new();

    loop {
        if let Some(stored) = last_store_in(unit, block, place) {
            return Some(stored);
        }

        let [previous] = shape.predecessors(block) else {
            return None;
        };

        if !seen.insert(block) {
            return None;
        }

        block = *previous;
    }
}

/// Returns what a block last stores to a place, if it stores to it.
fn last_store_in<'unit>(unit: &'unit MirUnit, block: MirBlockId, place: &MirPlace) -> Option<&'unit MirOperand> {
    unit.block(block)
        .expect("a block belongs to its body")
        .operations()
        .iter()
        .rev()
        .find_map(
            |id| match unit.operation(*id).expect("an operation belongs to its body").kind() {
                MirOperationKind::Store { destination, value, .. } if destination == place => Some(value),
                _ => None,
            },
        )
}

/// Whether an operand is `none`, written directly or read from a place that only ever holds `none`.
fn is_absent(unit: &MirUnit, constants: &SemanticValueStore, operand: &MirOperand) -> bool {
    match operand {
        MirOperand::Immediate { value: MirImmediateValue::NullableAbsent, .. } => true,
        MirOperand::Constant { value, .. } => {
            matches!(constants.constant_value_data(*value).kind(), ConstantValueKind::NullableAbsent)
        }
        MirOperand::Copy(place) | MirOperand::Move(place) if place.projections().is_empty() => {
            let mut stores = unit.operations().iter().filter_map(|operation| match operation.kind() {
                MirOperationKind::Store { destination, value, .. } if destination == place => Some(value),
                _ => None,
            });

            stores.next().is_some_and(|first| {
                std::iter::once(first).chain(stores).all(|value| {
                    !matches!(value, MirOperand::Copy(_) | MirOperand::Move(_)) && is_absent(unit, constants, value)
                })
            })
        }
        _ => false,
    }
}
