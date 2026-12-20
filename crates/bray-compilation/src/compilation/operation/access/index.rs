use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, IndexTarget, SelectedOperation,
};
use bray_checker::OperationCandidate;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{BorrowKind, NamedTypeSymbolId, TypeData};

use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::operation::OperationSubject;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

use super::super::model::OperationSite;
use super::super::model::{SemanticResolution, TraitOperation};
use super::super::query::{
    expression_contract_failure, expression_type, operation_contract_failure, unit_contract_failure,
};

impl Compilation {
    pub(in crate::compilation::operation) fn resolve_index_operation(
        &self,
        site: &OperationSite<'_, '_>,
        types: &bray_bound_tree::CheckedExpressionTypes,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let Some(BoundExpression::Structured(index)) = unit.view().expression(expression) else {
            return Err(expression_contract_failure(
                unit.key(),
                expression,
                SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
            ));
        };

        let Some(receiver) = index.operands().first().copied() else {
            return Ok(None);
        };

        let receiver_type =
            self.resolve_access_subject_type(binding_context, expression_type(types, receiver)?, diagnostics)?;

        let data = binding_context.semantic_values().type_data(receiver_type);

        let built_in = match (index.kind(), data) {
            (BoundStructuredExpressionKind::ElementIndex, TypeData::Array { element, .. }) => {
                Some((IndexTarget::ArrayElement, *element))
            }
            (BoundStructuredExpressionKind::ElementIndex, TypeData::Slice(element)) => {
                Some((IndexTarget::SliceElement, *element))
            }
            (BoundStructuredExpressionKind::SliceIndex, TypeData::Array { element, .. }) => Some((
                IndexTarget::ArraySlice,
                binding_context
                    .semantic_values()
                    .intern_type(TypeData::Slice(*element))
                    .map_err(FactQueryError::SemanticValueStore)?,
            )),
            (BoundStructuredExpressionKind::SliceIndex, TypeData::Slice(element)) => Some((
                IndexTarget::Slice,
                binding_context
                    .semantic_values()
                    .intern_type(TypeData::Slice(*element))
                    .map_err(FactQueryError::SemanticValueStore)?,
            )),
            // An element or a range of elements of a raw data pointer is a raw place. A range has no end that the
            // pointer knows, so it names both bounds.
            (kind, TypeData::Named { definition, .. })
                if crate::compilation::foreign::compiler_known_representation(self, *definition)
                    == Some(bray_compiler_known::RepresentationRole::RawPointer) =>
            {
                let element = self
                    .available_compiler_known_symbols()
                    .unary_representation_argument(
                        binding_context.semantic_values(),
                        bray_compiler_known::RepresentationRole::RawPointer,
                        receiver_type,
                    )
                    .expect("a raw data pointer keeps the type that it points to");

                match kind {
                    BoundStructuredExpressionKind::ElementIndex => Some((IndexTarget::RawElement, element)),
                    BoundStructuredExpressionKind::SliceIndex
                        if index
                            .slice_bounds()
                            .is_some_and(|bounds| bounds.lower().is_some() && bounds.upper().is_some()) =>
                    {
                        Some((
                            IndexTarget::RawRange,
                            binding_context
                                .semantic_values()
                                .intern_type(TypeData::Slice(element))
                                .map_err(FactQueryError::SemanticValueStore)?,
                        ))
                    }
                    _ => None,
                }
            }
            _ => None,
        };

        if let Some((target, result_type)) = built_in {
            let role = bray_compiler_known::RepresentationRole::ScalarUsize;

            let usize_type = self
                .available_compiler_known_symbols()
                .representation_symbol::<bray_symbols::StructSymbolId>(role)
                .ok_or_else(|| {
                    SemanticQueryFailure::contract(
                        SemanticQueryContext::CompilerKnownRepresentation(role),
                        SemanticQueryViolation::Missing(SemanticDataKind::Type),
                    )
                })?;

            let substitution = crate::compilation::substitution::empty_substitution(
                binding_context.semantic_values(),
                usize_type.into(),
            )?;

            let usize_type = binding_context
                .semantic_values()
                .intern_type(TypeData::Named {
                    definition: NamedTypeSymbolId::Struct(usize_type),
                    substitution,
                })
                .map_err(FactQueryError::SemanticValueStore)?;

            let expectations = index.operands().iter().copied().skip(1).map(|operand| (operand, usize_type));

            let operation = SelectedOperation::Index { target, result_type };

            return Ok(Some(SemanticResolution::new(
                expression,
                result_type,
                expectations,
                Some(operation),
            )));
        }

        Ok(None)
    }

    pub(in crate::compilation::operation) fn resolve_custom_index_operation(
        &self,
        key: &OperationSubject,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        types: &bray_bound_tree::CheckedExpressionTypes,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let Some(BoundExpression::Structured(index)) = unit.view().expression(key.expression()) else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
            ));
        };

        let operand_types = index
            .operands()
            .iter()
            .copied()
            .map(|operand| expression_type(types, operand))
            .collect::<Result<Vec<_>, _>>()?;

        let Some((subject, selectors)) = operand_types.split_first().map(|(subject, selectors)| (*subject, selectors))
        else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::Type,
                    expected: 1,
                    actual: 0,
                },
            ));
        };

        let source_subject = subject;
        let subject = self.resolve_access_subject_type(binding_context, subject, diagnostics)?;

        let borrow_kind = custom_index_borrow_kind(unit, key.expression())?;

        let (role, trait_arguments, callable_parameters, operand_types) = match index.kind() {
            BoundStructuredExpressionKind::ElementIndex => (
                match borrow_kind {
                    BorrowKind::Shared => bray_compiler_known::CompilerKnownOperationRole::ElementIndex,
                    BorrowKind::Mutable => bray_compiler_known::CompilerKnownOperationRole::MutableElementIndex,
                },
                selectors.to_vec(),
                selectors.to_vec(),
                selectors.to_vec(),
            ),
            BoundStructuredExpressionKind::SliceIndex => {
                let Some(bound) = selectors.first().copied() else {
                    // No present selector supplies the custom contract's bound type.
                    // Publish selection failure rather than an apparently checked access.
                    return self.select_operation(
                        key,
                        binding_context,
                        unit,
                        types,
                        index.operands().iter().copied(),
                        None::<OperationCandidate>,
                        cancellation,
                        diagnostics,
                    );
                };

                let nullable_bound = binding_context
                    .semantic_values()
                    .intern_type(TypeData::Nullable(bound))
                    .map_err(FactQueryError::SemanticValueStore)?;

                (
                    match borrow_kind {
                        BorrowKind::Shared => bray_compiler_known::CompilerKnownOperationRole::SliceIndex,
                        BorrowKind::Mutable => bray_compiler_known::CompilerKnownOperationRole::MutableSliceIndex,
                    },
                    vec![bound],
                    vec![nullable_bound, nullable_bound],
                    vec![bound; selectors.len()],
                )
            }
            _ => {
                return Err(operation_contract_failure(
                    key,
                    SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
                ));
            }
        };

        let owner = binding_context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .ok_or_else(|| {
                unit_contract_failure(unit.key(), SemanticQueryViolation::Missing(SemanticDataKind::Symbol))
            })?;

        let candidate = self.trait_operation_candidate_data(
            binding_context,
            owner,
            role,
            subject,
            &trait_arguments,
            &callable_parameters,
            &operand_types,
            TraitOperation::Index(borrow_kind),
            cancellation,
            diagnostics,
        )?;

        if candidate.is_none() && borrow_kind == BorrowKind::Mutable {
            let shared_role = match index.kind() {
                BoundStructuredExpressionKind::ElementIndex => {
                    bray_compiler_known::CompilerKnownOperationRole::ElementIndex
                }
                BoundStructuredExpressionKind::SliceIndex => {
                    bray_compiler_known::CompilerKnownOperationRole::SliceIndex
                }
                _ => {
                    return Err(operation_contract_failure(
                        key,
                        SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
                    ));
                }
            };

            let shared = self.trait_operation_candidate_data(
                binding_context,
                owner,
                shared_role,
                subject,
                &trait_arguments,
                &callable_parameters,
                &operand_types,
                TraitOperation::Index(BorrowKind::Shared),
                cancellation,
                diagnostics,
            )?;

            if let Some(shared) = shared {
                let anchor = index.origin().source_anchor().syntax();

                let span = SourceSpan::new(anchor.source_id(), anchor.range());

                diagnostics.add(
                    Diagnostic::new(
                        DiagnosticId::new(anchor.range().start().bytes()),
                        DiagnosticKind::CheckingMutableIndexContractRequired,
                        SeverityKind::Error,
                    )
                    .with_primary_span(span)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
                    .with_arg(DiagnosticArg::referenced_name(
                        bray_diagnostics::DiagnosticName::of(
                            // Mutable index roles are spelled like the trait each one requires.
                            &bray_symbols::SymbolName::try_new(role.as_str())
                                .expect("index operation roles are valid trait names"),
                        ),
                    )),
                );

                let result_type = shared.operation.result_type().ok_or_else(|| {
                    operation_contract_failure(key, SemanticQueryViolation::Missing(SemanticDataKind::Type))
                })?;

                return Ok(Some(SemanticResolution::new(key.expression(), result_type, [], None)));
            }
        }

        let candidate = candidate.map(|mut candidate| {
            // The contract belongs to the reached type. Indexing accepts the receiver's borrow layers.
            if let Some(receiver) = candidate.operand_types.first_mut() {
                *receiver = source_subject;
            }

            candidate.into_candidate()
        });

        self.select_operation(
            key,
            binding_context,
            unit,
            types,
            index.operands().iter().copied(),
            candidate,
            cancellation,
            diagnostics,
        )
    }
}

fn custom_index_borrow_kind(
    unit: &bray_bound_tree::BoundUnit,
    expression: BoundExpressionId,
) -> Result<BorrowKind, FactQueryError> {
    let view = unit.view();
    let mut child = expression;

    while let Some(parent) = view.expression_parent(child) {
        let parent_expression = view.expression(parent).ok_or_else(|| {
            expression_contract_failure(
                unit.key(),
                parent,
                SemanticQueryViolation::Missing(SemanticDataKind::BoundExpression),
            )
        })?;

        match parent_expression {
            BoundExpression::Assignment(assignment) if assignment.operands().first() == Some(&child) => {
                return Ok(BorrowKind::Mutable);
            }
            BoundExpression::Structured(structured)
                if structured.operands().first() == Some(&child)
                    && structured.kind() == BoundStructuredExpressionKind::Borrow =>
            {
                return structured.borrow_kind().ok_or_else(|| {
                    expression_contract_failure(
                        unit.key(),
                        parent,
                        SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
                    )
                });
            }
            BoundExpression::Structured(structured)
                if structured.operands().first() == Some(&child)
                    && matches!(
                        structured.kind(),
                        BoundStructuredExpressionKind::ElementIndex
                            | BoundStructuredExpressionKind::SliceIndex
                            | BoundStructuredExpressionKind::NullablePropagation
                    ) =>
            {
                child = parent;
            }
            BoundExpression::MemberAccess(_) if parent_expression.child_expressions().next() == Some(child) => {
                child = parent;
            }
            _ => return Ok(BorrowKind::Shared),
        }
    }

    Ok(BorrowKind::Shared)
}
