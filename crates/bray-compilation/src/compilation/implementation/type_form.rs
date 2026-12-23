use bray_binder::BindingQueryContext;
use bray_diagnostics::DiagnosticResult;
use bray_lowering::TypeFormPart;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, ExecutionProperty, GenericOwnerId, ImplementationInstanceId,
    ImplementationSelection, TypeData,
};

use super::fulfillment::{
    callable_instance, fulfilled_callable, implementation_callable_instance, implementation_fulfillments,
};
use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the parts that a built-in comparison of a type form compares through, such as `T(Equatable<T>).equals`
    /// for `T?(Equatable<T?>).equals`, or nothing when `callable` is not such a comparison. A tuple has one part for
    /// each element, in order, and every other type form has one part.
    pub(in crate::compilation) fn type_form_parts(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        callable: CallableInstanceData,
    ) -> Result<Option<DiagnosticResult<Vec<TypeFormPart>>>, FactQueryError> {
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

        let parts = requirements
            .into_iter()
            .map(|requirement| requirement.required)
            .filter(|requirement| {
                AnySymbolId::from(values.trait_application_data(requirement.trait_application()).definition())
                    == trait_symbol
            })
            .map(|requirement| {
                let application = values.trait_application_data(requirement.trait_application());
                let member = callable_instance(values, member.into(), [application.substitution()])?;

                Ok(TypeFormPart { member, requirement })
            })
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        Ok(Some(DiagnosticResult::new(parts, diagnostics)))
    }

    /// Returns which of the `declared` promises a built-in comparison of a type form keeps: those that all its parts
    /// promise too. Returns nothing when `callable` is not such a comparison.
    pub(in crate::compilation) fn type_form_promises(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        callable: CallableInstanceData,
        declared: &[ExecutionProperty],
    ) -> Result<Option<Vec<ExecutionProperty>>, FactQueryError> {
        let Some(parts) = self.type_form_parts(binding_context, callable)? else {
            return Ok(None);
        };

        let (parts, mut diagnostics) = parts.into_parts();

        let mut promised = parts
            .iter()
            .map(|part| self.part_promises(binding_context, *part, &mut diagnostics))
            .collect::<Result<Vec<_>, _>>()?;

        promised.push(declared.to_vec());

        let shared = ExecutionProperty::ALL
            .into_iter()
            .filter(|property| {
                promised
                    .iter()
                    .all(|properties| properties.iter().any(|promised| promised.implies(*property)))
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

    /// Returns whether a built-in comparison of a type form is `const`, which it is when the comparisons of all its
    /// parts are. Returns nothing when `callable` is not such a comparison.
    pub(in crate::compilation) fn type_form_is_constant(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<Option<bool>, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        let Some(parts) = self.type_form_parts(&binding_context, callable)? else {
            return Ok(None);
        };

        for part in parts.value() {
            let constant = match self.part_call(&binding_context, *part)? {
                Some((fulfillment, _)) => self.is_constant_callable(fulfillment, cancellation)?,
                None => false,
            };

            if !constant {
                return Ok(Some(false));
            }
        }

        Ok(Some(true))
    }

    /// Returns the function that carries out a part's comparison and the implementation it belongs to, when the
    /// generic arguments select one.
    pub(in crate::compilation) fn part_call(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        part: TypeFormPart,
    ) -> Result<Option<(CallableInstanceData, ImplementationInstanceId)>, FactQueryError> {
        let values = binding_context.semantic_values();

        let selection =
            self.implementation_selection_result_with_cancellation(part.requirement, binding_context.cancellation())?;

        let ImplementationSelection::Selected(witness) = selection.value() else {
            return Ok(None);
        };

        let implementation = values.implementation_instance_data(*witness);
        let fulfillments = implementation_fulfillments(binding_context, implementation.definition())?;
        let application = values.trait_application_data(part.requirement.trait_application());

        let AnySymbolId::TraitCallableMember(member) = part.member.definition().symbol() else {
            panic!("a type form part is a trait function");
        };

        let fulfillment = implementation_callable_instance(
            binding_context,
            fulfillments.callables,
            member,
            application.substitution(),
            implementation.substitution(),
        )?;

        Ok(fulfillment.map(|fulfillment| (fulfillment.instance(), *witness)))
    }

    /// Returns what a part promises: what its implementation promises when the generic arguments select one, and what
    /// the trait's function promises otherwise.
    fn part_promises(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        part: TypeFormPart,
        diagnostics: &mut bray_diagnostics::DiagnosticBag,
    ) -> Result<Vec<ExecutionProperty>, FactQueryError> {
        let values = binding_context.semantic_values();

        let selected = self.part_call(binding_context, part)?.map(|(fulfillment, _)| fulfillment);

        let Some(signature) = self.resolve_callable_instance_signature(
            binding_context,
            selected.unwrap_or(part.member),
            &KnownConditions::default(),
            diagnostics,
        )?
        else {
            return Ok(Vec::new());
        };

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a callable signature has a callable type");
        };

        Ok(callable.phase_behaviors().body().execution_properties().to_vec())
    }
}
