use bray_bound_tree::{
    BoundCallResult, BoundCallableTarget, BoundExpressionId, ConversionTarget, SelectedArgument, SelectedConversion,
    SemanticSelection,
};
use bray_symbols::{CallableInstanceData, ConstantTermData, ConstantTermId, ImplementationInstanceId};

use crate::CheckerRequestContext;

use super::engine::TermBuilder;
use super::support::TermFailure;

impl<'view, 'input, 'types, C> TermBuilder<'view, 'input, 'types, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn build_selected_call(&mut self, expression: BoundExpressionId) -> Result<ConstantTermId, TermFailure> {
        let Some(SemanticSelection::Call(call)) = self.input.semantic_selections().expression(expression) else {
            return Err(TermFailure::invalid_expression(expression));
        };

        // The condition of a module decides what the package declares, so it can't call a declaration.
        if self.request.unit().key().kind() == bray_bound_tree::BoundUnitKind::TargetGate {
            return Err(TermFailure::invalid_expression(expression));
        }

        if !matches!(call.resolution().result(), BoundCallResult::Immediate(_)) {
            return Err(TermFailure::invalid_expression(expression));
        }

        let witnesses = call.resolution().implementation_witnesses();
        let offset = usize::from(call.receiver().is_some());
        let mut supplied = vec![None; call.arguments().len() + offset];

        if let Some(receiver) = call.receiver() {
            let mut term = self.build(receiver.expression())?;

            let ty = receiver
                .input_type(self.request.semantic_values())
                .expect("checked receiver input belongs to this store");

            if receiver.mode() == bray_symbols::ReceiverMode::Shared {
                let values = self.request.semantic_values();

                if let Some(mut value) = self.term_value(term) {
                    let bray_symbols::TypeData::Borrow { target, .. } = *values.type_data(ty) else {
                        panic!("shared receiver input is a borrow");
                    };

                    loop {
                        let data = values.constant_value_data(value);

                        if data.ty() == ty {
                            break;
                        }

                        if data.ty() == target {
                            value = values
                                .intern_constant_value(bray_symbols::ConstantValueData::new(
                                    ty,
                                    bray_symbols::ConstantValueKind::Borrowed(value),
                                ))
                                .expect("checked shared receiver view retains its referent type");

                            break;
                        }

                        let bray_symbols::ConstantValueKind::Borrowed(referent) = data.kind() else {
                            panic!("checked receiver adjustment retains its observed target");
                        };

                        value = *referent;
                    }

                    term = self.intern_term(ConstantTermData::Value(value));
                }
            }

            supplied[0] = Some(term);
        }

        for argument in call.arguments() {
            // A term has no form for a default value, which runs with the arguments before it.
            let SelectedArgument::Explicit { expression, ordinal, conversion, .. } = argument else {
                return Err(TermFailure::invalid_expression(expression));
            };

            let term = self.build_selected_conversion(*expression, conversion)?;

            supplied[usize::try_from(*ordinal).expect("selected argument ordinal fits host") + offset] = Some(term);
        }

        let arguments = supplied
            .into_iter()
            .map(|argument| argument.expect("selected call supplies every parameter"))
            .collect::<Vec<_>>();

        if let BoundCallableTarget::Predicate(predicate) = call.target() {
            return Ok(self.intern_term(ConstantTermData::predicate_call(predicate, arguments)));
        }

        let Some(callable) = call.resolution().declaration_source() else {
            return Err(TermFailure::invalid_expression(expression));
        };

        self.build_call_terms(expression, callable, call.implementation(), witnesses, arguments)
    }

    fn build_selected_conversion(
        &mut self,
        expression: BoundExpressionId,
        conversion: &SelectedConversion,
    ) -> Result<ConstantTermId, TermFailure> {
        if let ConversionTarget::Trait { fulfillment, witness, .. } = conversion.target() {
            return self.build_call(expression, *fulfillment, Some(*witness), std::slice::from_ref(&expression));
        }

        let operand = self.build(expression)?;

        self.apply_selected_conversion(expression, conversion, operand)
    }

    pub(super) fn apply_selected_conversion(
        &mut self,
        expression: BoundExpressionId,
        conversion: &SelectedConversion,
        operand: ConstantTermId,
    ) -> Result<ConstantTermId, TermFailure> {
        let ty = conversion.target_type();

        if matches!(conversion.target(), ConversionTarget::Identity) {
            return Ok(operand);
        }

        let Some(operand) = self.term_value(operand) else {
            return match conversion.target() {
                ConversionTarget::Identity => Ok(operand),
                ConversionTarget::CallableContract => Err(TermFailure::invalid_expression(expression)),
                ConversionTarget::NullablePresent => Ok(self.intern_term(ConstantTermData::NullablePresent(operand))),
                ConversionTarget::BuiltInScalar | ConversionTarget::CVariadicPromotion => {
                    Ok(self.intern_term(ConstantTermData::Conversion { operand, target: conversion.target_type() }))
                }
                ConversionTarget::Composite(_) => {
                    Ok(self.intern_term(ConstantTermData::Conversion { operand, target: conversion.target_type() }))
                }
                ConversionTarget::Trait { .. } | ConversionTarget::TraitConstraint { .. } => {
                    Err(TermFailure::invalid_expression(expression))
                }
            };
        };

        let value = self.convert_value(expression, conversion, operand)?;
        let data = self.request.semantic_values().constant_value_data(value);

        if data.ty() != ty {
            panic!("selected conversion at {expression:?} must produce type {ty:?}, actual: {data:?}");
        }

        Ok(self.intern_term(ConstantTermData::Value(value)))
    }

    pub(super) fn build_call(
        &mut self,
        expression: BoundExpressionId,
        callable: CallableInstanceData,
        selected_implementation: Option<ImplementationInstanceId>,
        arguments: &[BoundExpressionId],
    ) -> Result<ConstantTermId, TermFailure> {
        let arguments = arguments
            .iter()
            .copied()
            .map(|argument| self.build(argument))
            .collect::<Result<Vec<_>, _>>()?;

        self.build_call_terms(
            expression,
            callable,
            selected_implementation.map(bray_symbols::CallImplementation::Selected),
            selected_implementation.as_slice(),
            arguments,
        )
    }

    pub(super) fn build_call_terms(
        &mut self,
        expression: BoundExpressionId,
        callable: CallableInstanceData,
        implementation: Option<bray_symbols::CallImplementation>,
        implementation_witnesses: &[ImplementationInstanceId],
        arguments: impl IntoIterator<Item = ConstantTermId>,
    ) -> Result<ConstantTermId, TermFailure> {
        let Some(resolver) = self.input.call_resolver() else {
            return Err(TermFailure::invalid_expression(expression));
        };

        match resolver.is_constant_callable(callable) {
            Ok(true) => {}
            Ok(false) => return Err(TermFailure::invalid_expression(expression)),
            Err(error) => return Err(self.record_query_failure(error)),
        }

        let callable = self
            .request
            .semantic_values()
            .intern_callable_instance(callable)
            .unwrap_or_else(|error| {
                panic!("build_call_terms must satisfy its checked construction contract: {error:?}")
            });

        Ok(self.intern_term(ConstantTermData::call(
            callable,
            implementation,
            implementation_witnesses.iter().copied(),
            arguments,
        )))
    }
}
