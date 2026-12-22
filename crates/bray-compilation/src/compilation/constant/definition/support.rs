use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, BoundUnitRoot,
    BoundWalkControl, BoundWalkEvent, CheckedExpressionTypes, CheckedSemanticSelections, CheckedTemplateOperation,
    ExpressionTypeEntry, ExpressionTypeResult, SelectedOperation, SemanticSelection, walk_bound_unit_view,
};
use bray_checker::ConstantReferenceResolution;
use bray_symbols::{
    AnyConstantDefinitionId, AnyLocalSymbolId, AnySymbolId, ConstantDefinition, ConstantDefinitionState,
    ConstantInstanceKey, ConstantValueId, GenericSubstitutionId, TypeId,
};

use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::FactQueryError;

pub(super) fn imported_constant_definition(
    definition: AnyConstantDefinitionId,
    template: Option<&bray_package_interface::ImportedDeclarationTemplate>,
) -> Result<ConstantDefinitionState, FactQueryError> {
    let Some(template) = template else {
        return match definition {
            AnyConstantDefinitionId::TraitMember(_) => Ok(ConstantDefinitionState::Required),
            AnyConstantDefinitionId::Constant(_) | AnyConstantDefinitionId::TraitFulfillment(_) => {
                Err(SemanticQueryFailure::contract(
                    SemanticQueryContext::Symbol(definition.into_any()),
                    SemanticQueryViolation::Missing(SemanticDataKind::ImportedTemplate),
                )
                .into())
            }
        };
    };

    let template = template.template();

    let index = usize::try_from(template.result().raw()).map_err(|_| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(definition.into_any()),
            SemanticQueryViolation::CountOverflow {
                data: SemanticDataKind::BoundExpression,
                value: u64::from(template.result().raw()),
            },
        )
    })?;

    let result = template.nodes().get(index).ok_or_else(|| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(definition.into_any()),
            SemanticQueryViolation::CountMismatch {
                data: SemanticDataKind::BoundExpression,
                expected: index.saturating_add(1),
                actual: template.nodes().len(),
            },
        )
    })?;

    let CheckedTemplateOperation::Constant { term, .. } = result.operation() else {
        return Err(SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(definition.into_any()),
            SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantDefinition),
        )
        .into());
    };

    Ok(ConstantDefinitionState::Defined(ConstantDefinition::new(result.ty(), *term)))
}

pub(super) struct ConcreteReferenceContext<'parameters> {
    pub(super) substitution: Option<GenericSubstitutionId>,
    pub(super) selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
    pub(super) contextual_self: Option<(bray_symbols::SelfTypeContext, bray_symbols::TypeId)>,
    pub(super) parameters: &'parameters BTreeMap<AnySymbolId, ConstantValueId>,
    pub(super) current_constant: Option<ConstantInstanceKey>,
}

pub(in crate::compilation) fn collect_constant_references(
    bound: &BoundUnit,
    selections: &CheckedSemanticSelections,
    resolve: impl FnMut(
        BoundExpressionId,
        BoundReferenceTarget,
        Option<bray_symbols::ConstantTermId>,
    ) -> Result<ConstantReferenceResolution, FactQueryError>,
) -> Result<Vec<(BoundExpressionId, ConstantReferenceResolution)>, FactQueryError> {
    collect_constant_references_from(bound, selections, bound.root(), resolve)
}

pub(in crate::compilation) fn collect_constant_references_from(
    bound: &BoundUnit,
    selections: &CheckedSemanticSelections,
    root: impl Into<AnyBoundNodeId>,
    mut resolve: impl FnMut(
        BoundExpressionId,
        BoundReferenceTarget,
        Option<bray_symbols::ConstantTermId>,
    ) -> Result<ConstantReferenceResolution, FactQueryError>,
) -> Result<Vec<(BoundExpressionId, ConstantReferenceResolution)>, FactQueryError> {
    let mut references = Vec::new();
    let mut non_value_heads = BTreeSet::new();
    let mut failure = None;

    let outcome = walk_bound_unit_view(bound.view(), root, |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
            return BoundWalkControl::Continue;
        };

        let Some(bound_expression) = bound.view().expression(expression) else {
            return BoundWalkControl::Continue;
        };

        if let BoundExpression::StructConstruction(construction) = bound_expression
            && let Some(head) = construction.head()
        {
            non_value_heads.insert(head);

            return BoundWalkControl::Continue;
        }

        match bound_expression {
            BoundExpression::Call(call) => {
                non_value_heads.insert(call.callee());

                return BoundWalkControl::Continue;
            }
            BoundExpression::ErrorCall(call) => {
                non_value_heads.insert(call.callee());

                return BoundWalkControl::Continue;
            }
            _ => {}
        }

        if non_value_heads.contains(&expression) {
            return BoundWalkControl::Continue;
        }

        let target = match bound_expression {
            BoundExpression::Name(name) => match name.target().declared() {
                BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(_)) => Some(name.target().declared()),
                BoundReferenceTarget::Surface(
                    AnySymbolId::CallableParameter(_) | AnySymbolId::ReceiverParameter(_),
                ) => Some(name.target().declared()),
                BoundReferenceTarget::Surface(symbol) if AnyConstantDefinitionId::try_from_any(symbol).is_some() => {
                    Some(name.target().declared())
                }
                BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(_)) => Some(name.target().declared()),
                BoundReferenceTarget::Surface(_) | BoundReferenceTarget::Local(_) | BoundReferenceTarget::Entry(_) => {
                    None
                }
            },
            BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_) => {
                match selections.expression(expression) {
                    Some(SemanticSelection::Operation(SelectedOperation::Member(member))) => member
                        .constant_reference()
                        .map(|_| BoundReferenceTarget::Surface(member.member())),
                    _ => None,
                }
            }
            _ => None,
        };

        let Some(target) = target else {
            return BoundWalkControl::Continue;
        };

        let instance = match selections.expression(expression) {
            Some(SemanticSelection::Operation(SelectedOperation::Member(member))) => member.constant_reference(),
            _ => None,
        };

        match resolve(expression, target, instance) {
            Ok(resolution) => references.push((expression, resolution)),
            Err(error) => {
                failure = Some(error);

                return BoundWalkControl::Stop;
            }
        }

        BoundWalkControl::Continue
    });

    if let Some(error) = failure {
        return Err(error);
    }

    if !matches!(outcome, bray_bound_tree::BoundWalkOutcome::Completed) {
        return Err(SemanticQueryFailure::contract(
            SemanticQueryContext::Unit(bound.key().clone()),
            SemanticQueryViolation::UnexpectedWalkOutcome(outcome),
        )
        .into());
    }

    Ok(references)
}

pub(in crate::compilation::constant) fn instantiate_expression_types(
    context: &crate::compilation::checker::CompilationCheckerContext<'_>,
    types: &CheckedExpressionTypes,
    substitution: GenericSubstitutionId,
    contextual_self: Option<(bray_symbols::SelfTypeContext, bray_symbols::TypeId)>,
) -> Result<bray_diagnostics::DiagnosticResult<CheckedExpressionTypes>, FactQueryError> {
    let mut normalizer = bray_checker::TypeNormalizer::new(context, Some(substitution));

    let entries = types
        .entries()
        .iter()
        .map(|entry| {
            let result = entry.result();

            let ty = bray_checker::CheckerRequestContext::semantic_values(context)
                .substitute_type(result.ty(), substitution)
                .map_err(FactQueryError::SemanticValueStore)?;

            let ty = match contextual_self {
                Some((self_context, subject)) => bray_checker::CheckerRequestContext::semantic_values(context)
                    .substitute_contextual_self(ty, self_context, subject)
                    .map_err(FactQueryError::SemanticValueStore)?,
                None => ty,
            };

            let ty = normalizer.normalize_type(ty)?;

            Ok(ExpressionTypeEntry::new(
                entry.expression(),
                ExpressionTypeResult::new(ty, result.status()),
            ))
        })
        .collect::<Result<Vec<_>, FactQueryError>>()?;

    Ok(bray_diagnostics::DiagnosticResult::new(
        CheckedExpressionTypes::new(types.unit(), types.kind(), entries),
        normalizer.take_diagnostics(),
    ))
}

fn expression_root(bound: &BoundUnit) -> Result<BoundExpressionId, FactQueryError> {
    match bound.root() {
        BoundUnitRoot::Expression(root) => Ok(root),
        BoundUnitRoot::CallableBody { .. }
        | BoundUnitRoot::AnonymousCallable { .. }
        | BoundUnitRoot::ExpressionSequence(_) => Err(SemanticQueryFailure::contract(
            SemanticQueryContext::Unit(bound.key().clone()),
            SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
        )
        .into()),
    }
}

/// Returns the type of the expression that a constant expression unit holds.
pub(in crate::compilation::constant) fn checked_root_type(
    bound: &BoundUnit,
    types: &CheckedExpressionTypes,
) -> Result<TypeId, FactQueryError> {
    let root = expression_root(bound)?;

    types.expression(root).map(ExpressionTypeResult::ty).ok_or_else(|| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Expression { unit: bound.key().clone(), expression: root },
            SemanticQueryViolation::Missing(SemanticDataKind::Type),
        )
        .into()
    })
}

pub(super) const fn selected_implementation_for_reference(
    definition: AnyConstantDefinitionId,
    selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
) -> Option<bray_symbols::ImplementationInstanceId> {
    match definition {
        AnyConstantDefinitionId::TraitMember(_) => selected_implementation,
        AnyConstantDefinitionId::Constant(_) | AnyConstantDefinitionId::TraitFulfillment(_) => None,
    }
}
