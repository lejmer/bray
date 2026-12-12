use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundNameExpression, BoundReferenceTarget, SelectedOperation, SemanticSelection,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirBlockId, MirCallableReference, MirOperand, MirOperationKind, MirSourceAnchor, MirTerminatorKind};
use bray_symbols::{CallableDefinitionId, CallableInstanceData, GenericOwnerId, GenericSubstitutionData, TypeData};

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering) fn lower_expression(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let scope = self
            .input
            .unit()
            .view()
            .expression(id)
            .and_then(|expression| bray_bound_tree::StorageScope::for_iteration(id, expression));

        if let Some(scope) = scope {
            self.active_scopes.push(scope);
        }

        let lowered = self.lower_expression_inner(id, current);

        let lowered = lowered.and_then(|lowered| {
            if scope.is_some() {
                self.finish_iteration_scope(id, lowered)
            } else {
                Ok(lowered)
            }
        });

        if let Some(scope) = scope {
            assert_eq!(self.active_scopes.pop(), Some(scope), "iteration cleanup scopes remain nested");
        }

        self.materialize_temporary(id, lowered?)
    }

    fn lower_expression_inner(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let expression = self
            .input
            .unit()
            .view()
            .expression(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = id));

        if expression.is_recovered() {
            panic!("lowering contract violation: RecoveredBoundNode {value:?}", value = id);
        }

        if self.input.observed_generator(id).is_some_and(|producer| producer != id) {
            assert!(
                matches!(expression, BoundExpression::Name(_)),
                "elided generator aliases retain only their eager producer identity"
            );

            return Ok(LoweredExpression::continuing(current, None, self.source(expression.origin())));
        }

        let constant = match expression {
            BoundExpression::Name(_) | BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_) => {
                self.input.constant_reference_operand(id)
            }
            _ => None,
        };

        let lowered = if let Some(operand) = constant {
            Ok(LoweredExpression::continuing(
                current,
                Some(operand.clone()),
                self.source(expression.origin()),
            ))
        } else {
            match expression {
                BoundExpression::Block(expression) => self.lower_block_expression(id, expression, current),
                BoundExpression::Literal(expression) => {
                    let source = self.source(expression.origin());

                    let value = self.input.literal_values().expression(id).unwrap_or_else(|| {
                        panic!("lowering contract violation: MissingLiteralValue {value:?}", value = id)
                    });

                    let ty = self.expression_type(id);

                    Ok(LoweredExpression::continuing(
                        current,
                        Some(MirOperand::Constant { value, ty }),
                        source,
                    ))
                }
                BoundExpression::Name(name) => {
                    if let Some(callable) = self.declared_callable_reference(id, *name)? {
                        let source = self.source(expression.origin());

                        let value = self.push_value_operation(
                            id,
                            current,
                            Self::retained_source(&source),
                            MirOperationKind::DeclaredCallable(callable),
                        )?;

                        Ok(LoweredExpression::continuing(current, Some(value), source))
                    } else {
                        self.lower_storage_operand(id, current)
                    }
                }
                BoundExpression::PatternReference(_) => self.lower_storage_operand(id, current),
                BoundExpression::Unary(expression) => {
                    self.lower_unary(id, expression.operator(), expression.operands(), current)
                }
                BoundExpression::Binary(expression) => {
                    if let Some(components) = self.input.unit().view().complex_literal_components(id) {
                        self.lower_complex_literal(id, expression.operator(), components, current)
                    } else {
                        self.lower_binary(id, expression.operator(), expression.operands(), current)
                    }
                }
                BoundExpression::Assignment(expression) => {
                    self.lower_assignment(id, expression.operator(), expression.operands(), current)
                }
                BoundExpression::Call(_) => {
                    if matches!(
                        self.input.semantic_selections().expression(id),
                        Some(SemanticSelection::Operation(SelectedOperation::Construction(_)))
                    ) {
                        self.lower_construction(id, current)
                    } else {
                        self.lower_call(id, current)
                    }
                }
                BoundExpression::Conversion(expression) => {
                    let lowered = self.lower_expression(expression.operand(), current)?;

                    let Some(current) = lowered.block else {
                        return Ok(lowered);
                    };

                    let Some(operand) = lowered.value else {
                        panic!(
                            "lowering contract violation: MissingOperationResult {value:?}",
                            value = expression.operand()
                        );
                    };

                    // Retain the checked selection before recursively mutating lowering state.
                    let selection = self.selected_operation(id).clone();

                    let SelectedOperation::Conversion(conversion) = selection else {
                        panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id);
                    };

                    let source = self.source(expression.origin());

                    let (current, operand) =
                        self.convert_operand(id, current, Self::retained_source(&source), operand, &conversion)?;

                    Ok(LoweredExpression::continuing(current, Some(operand), source))
                }
                BoundExpression::Structured(expression) => self.lower_structured(id, expression, current),
                BoundExpression::ControlTransfer(expression) => self.lower_control_transfer(id, expression, current),
                BoundExpression::StructConstruction(_)
                | BoundExpression::BoxConstruction(_)
                | BoundExpression::LeadingDotVariant(_)
                | BoundExpression::UnqualifiedVariant(_) => self.lower_construction(id, current),
                BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_) => {
                    self.lower_member_access(id, current)
                }
                BoundExpression::For(expression) => self.lower_for(id, expression, current),
                BoundExpression::Match(expression) => self.lower_match(id, expression, current),
                BoundExpression::Generator(expression) => self.lower_generator_iteration(id, expression, current),
                BoundExpression::AnonymousCallable(expression) => {
                    let source = self.source(expression.origin());

                    let value = self.push_value_operation(
                        id,
                        current,
                        Self::retained_source(&source),
                        MirOperationKind::AnonymousCallable(bray_ir::MirAnonymousCallableReference::bound(
                            // MIR owns the same immutable nested-unit identity independently of HIR.
                            expression.unit().clone(),
                        )),
                    )?;

                    Ok(LoweredExpression::continuing(current, Some(value), source))
                }
                BoundExpression::Await(expression) => self.lower_await(id, *expression, current),
                BoundExpression::UnresolvedReference(_)
                | BoundExpression::ErrorCall(_)
                | BoundExpression::ErrorConversion(_)
                | BoundExpression::Error(_) => {
                    panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id)
                }
            }
        }?;

        if let Some(current) = lowered.block
            && (self.type_representation(self.expression_type(id)) == Some(RepresentationRole::Never)
                || (self.input.dependency_contracts().calls().contains_key(&id.into())
                    || matches!(expression, BoundExpression::Await(_)))
                    && !self.invocation_completes(id.into()))
        {
            self.builder.set_terminator(
                current,
                Self::retained_source(&lowered.source),
                MirTerminatorKind::Unreachable,
            );

            return Ok(LoweredExpression::terminated(lowered.source));
        }

        Ok(lowered)
    }

    pub(in crate::lowering) fn invocation_completes(&self, occurrence: bray_bound_tree::BoundExecutionSite) -> bool {
        self.input.storage_flow().invocation_completes(occurrence)
    }

    pub(in crate::lowering) fn terminate_noncompleting_invocation(
        &mut self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<bool, LoweringError> {
        if self.invocation_completes(occurrence) {
            return Ok(false);
        }

        self.builder
            .set_terminator(current, Self::retained_source(source), MirTerminatorKind::Unreachable);

        Ok(true)
    }

    fn declared_callable_reference(
        &self,
        expression: BoundExpressionId,
        name: BoundNameExpression,
    ) -> Result<Option<MirCallableReference>, LoweringError> {
        let BoundReferenceTarget::Surface(symbol) = name.target() else {
            return Ok(None);
        };

        let Some(definition) = CallableDefinitionId::try_new(symbol) else {
            return Ok(None);
        };

        let ty = self.expression_type(expression);

        let data = self.input.semantic_values().type_data(ty);

        let TypeData::Callable(callable) = data else {
            return Ok(None);
        };

        let instance = match self.input.semantic_selections().expression(expression) {
            Some(SemanticSelection::CallableReference(instance)) => *instance,
            Some(_) => panic!(
                "lowering contract violation: MissingSemanticSelection {value:?}",
                value = expression
            ),
            None => {
                let owner = GenericOwnerId::try_new(definition.symbol()).unwrap_or_else(|| {
                    panic!(
                        "lowering callable-reference contract violated: definition {definition:?} has no generic owner"
                    )
                });

                let substitution = GenericSubstitutionData::try_new(owner, [], [])
                    .unwrap_or_else(|error| {
                        panic!(
                            "lowering generic substitution contract violated for expression {expression:?}, callable {definition:?}, and owner {owner:?}: {error:?}"
                        )
                    });

                let substitution = self.input.semantic_values().intern_generic_substitution(substitution)?;

                CallableInstanceData::new(definition, substitution)
            }
        };

        Ok(Some(MirCallableReference::new(instance, callable.abi())))
    }
}
