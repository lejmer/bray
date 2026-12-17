use bray_binder::BindingQueryContext;
use bray_diagnostics::DiagnosticResult;
use bray_lowering::TypeFormPart;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, ExecutionProperty, GenericOwnerId, ImplementationSelection, TypeData,
};

use super::fulfillment::{
    callable_instance, fulfilled_callable, implementation_callable_instance, implementation_fulfillments,
};
use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

impl Compilation {
    /// Returns the part that a built-in comparison of a type form compares through, such as `T(Equatable<U>).equals`
    /// for `T?(Equatable<U?>).equals`, or nothing when `callable` is not such a comparison.
    pub(in crate::compilation) fn type_form_part(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        callable: CallableInstanceData,
    ) -> Result<Option<DiagnosticResult<TypeFormPart>>, FactQueryError> {
        let symbol = callable.definition().symbol();

        let is_type_form = self
            .available_compiler_known_symbols()
            .symbol_implementation(symbol)
            .is_some_and(bray_compiler_known::ImplementationHook::is_type_form_comparison);

        if !is_type_form {
            return Ok(None);
        }

        let AnySymbolId::TraitCallableFulfillment(fulfillment) = symbol else {
            panic!("a type form comparison fulfills a trait function, not {symbol:?}");
        };

        let member = fulfilled_callable(binding_context, fulfillment)?
            .expect("a built-in type form implementation names its trait");

        let implementation = binding_context
            .containing_symbol(symbol)
            .map_err(binding_query_error)?
            .and_then(GenericOwnerId::try_new)
            .expect("a type form comparison belongs to its implementation");

        let trait_symbol = binding_context
            .containing_symbol(member.into())
            .map_err(binding_query_error)?
            .expect("a trait function belongs to its trait");

        let values = binding_context.semantic_values();

        let (requirements, diagnostics) = self
            .constraint_requirements(implementation, callable.substitution(), binding_context.cancellation())?
            .into_parts();

        let requirement = requirements
            .into_iter()
            .find(|requirement| {
                AnySymbolId::from(values.trait_application_data(requirement.trait_application()).definition())
                    == trait_symbol
            })
            .expect("a type form implementation constrains its part by its own trait");

        let application = values.trait_application_data(requirement.trait_application());
        let member = callable_instance(values, member.into(), [application.substitution()])?;

        Ok(Some(DiagnosticResult::new(TypeFormPart { member, requirement }, diagnostics)))
    }

    /// Returns which of the `declared` promises a built-in comparison of a type form keeps: those that its part
    /// promises too. The part's promises are those of its implementation when the generic arguments select one, and
    /// those of the trait's function otherwise. Returns nothing when `callable` is not such a comparison.
    pub(in crate::compilation) fn type_form_promises(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        callable: CallableInstanceData,
        declared: &[ExecutionProperty],
    ) -> Result<Option<Vec<ExecutionProperty>>, FactQueryError> {
        let Some(part) = self.type_form_part(binding_context, callable)? else {
            return Ok(None);
        };

        let (part, mut diagnostics) = part.into_parts();

        let values = binding_context.semantic_values();

        let selection =
            self.implementation_selection_result_with_cancellation(part.requirement, binding_context.cancellation())?;

        let selected = match selection.value() {
            ImplementationSelection::Selected(witness) => {
                let implementation = values.implementation_instance_data(*witness);
                let fulfillments = implementation_fulfillments(binding_context, implementation.definition())?;
                let application = values.trait_application_data(part.requirement.trait_application());

                let bray_symbols::AnySymbolId::TraitCallableMember(member) = part.member.definition().symbol() else {
                    panic!("a type form part is a trait function");
                };

                implementation_callable_instance(
                    binding_context,
                    fulfillments.callables,
                    member,
                    application.substitution(),
                    implementation.substitution(),
                )?
                .map(|selected| selected.instance())
            }
            _ => None,
        };

        let Some(signature) = self.resolve_callable_instance_signature(
            binding_context,
            selected.unwrap_or(part.member),
            &mut diagnostics,
        )?
        else {
            return Ok(Some(Vec::new()));
        };

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a callable signature has a callable type");
        };

        let promised = callable.phase_behaviors().body().execution_properties();

        let shared = ExecutionProperty::ALL
            .into_iter()
            .filter(|property| {
                declared.iter().any(|declared| declared.implies(*property))
                    && promised.iter().any(|promised| promised.implies(*property))
            })
            .collect::<Vec<_>>();

        // A part that is `confined` but not `pure` leaves the comparison `confined`.
        Ok(Some(
            shared
                .iter()
                .copied()
                .filter(|property| !shared.iter().any(|other| other != property && other.implies(*property)))
                .collect(),
        ))
    }
}
