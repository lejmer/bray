use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, BoundUnitKey, BoundUnitRoot,
    BoundWalkControl, BoundWalkEvent, CheckedSemanticSelections, CheckedTemplateOperation,
    DeclaredValueTypeConstraintKind, DeclaredValueTypeTerm, SelectedOperation, SemanticSelection, walk_bound_unit_view,
};
use bray_checker::resolve_type_expression_template;
use bray_symbols::{
    AnyConstantDefinitionId, AnyLocalSymbolId, AnySymbolId, ConstantDefinition, ConstantDefinitionState, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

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

    let term = match result.operation() {
        CheckedTemplateOperation::Constant { term, .. } if template.nodes().len() == 1 => Some(*term),
        _ => None,
    };

    Ok(ConstantDefinitionState::Defined(ConstantDefinition::new(result.ty(), term)))
}

/// Resolves every constant that a unit names, and leaves out those that `resolve` has no result for.
pub(in crate::compilation) fn collect_constant_references<R>(
    bound: &BoundUnit,
    selections: &CheckedSemanticSelections,
    resolve: impl FnMut(
        BoundExpressionId,
        BoundReferenceTarget,
        Option<bray_symbols::ConstantTermId>,
    ) -> Result<Option<R>, FactQueryError>,
) -> Result<Vec<(BoundExpressionId, R)>, FactQueryError> {
    collect_constant_references_from(bound, selections, bound.root(), resolve)
}

pub(in crate::compilation) fn collect_constant_references_from<R>(
    bound: &BoundUnit,
    selections: &CheckedSemanticSelections,
    root: impl Into<AnyBoundNodeId>,
    mut resolve: impl FnMut(
        BoundExpressionId,
        BoundReferenceTarget,
        Option<bray_symbols::ConstantTermId>,
    ) -> Result<Option<R>, FactQueryError>,
) -> Result<Vec<(BoundExpressionId, R)>, FactQueryError> {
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
            Ok(resolution) => references.extend(resolution.map(|resolution| (expression, resolution))),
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

impl Compilation {
    /// Returns the type that an initializer has to have. It falls back to the type of the expression when the declared
    /// type has errors.
    pub(in crate::compilation) fn initializer_type(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let BoundUnitRoot::Expression(root) = bound.result().value().root() else {
            panic!("an initializer is one expression: {key:?}");
        };

        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;
        let declared = declared.result().value();

        let receiver = declared
            .constraints()
            .iter()
            .find(|constraint| {
                constraint.kind() == DeclaredValueTypeConstraintKind::Initializer
                    && constraint.left() == DeclaredValueTypeTerm::Expression(root)
            })
            .expect("an initializer has a declared type")
            .right();

        let template = declared
            .evidence()
            .iter()
            .find(|evidence| evidence.term() == receiver)
            .expect("the receiver of an initializer has a declared type")
            .template();

        let constants = self.checked_constant_terms_for_templates_with_cancellation([template], cancellation)?;

        if let Some(ty) = resolve_type_expression_template(self.semantic_value_store()?, template, constants.value()) {
            return Ok(ty);
        }

        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        Ok(semantics
            .result()
            .value()
            .types()
            .expression(root)
            .expect("a checked initializer has a type")
            .ty())
    }
}
