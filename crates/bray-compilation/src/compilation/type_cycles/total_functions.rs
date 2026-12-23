//! Types that contain a `total` function value that takes the same type.
//!
//! Such a function value can call itself through its own input, and no declaration shows that cycle.

use bray_binder::SymbolQueryProvider;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, CallableConstness, CallableTypeData, ExecutionProperty, GenericDeclarationTemplateQuery,
    GenericOwnerId, SymbolQueryRequest, TraitApplicationData, TraitApplicationId, TraitSymbolId, TypeData, TypeId,
    TypeWalk,
};

use super::super::Compilation;
use super::super::binder::binding_query_error;
use super::super::operation::trait_declaration;
use super::super::substitution::identity_substitution;
use super::check::{CycleEnd, TELLING_VERSIONS, TypeCycle};
use crate::fact::{CancellationToken, FactQueryError};

/// A function value that a type contains.
struct FunctionValue {
    /// The types of what it takes, without the receiver of a method.
    inputs: Vec<TypeId>,
    result: TypeId,
    is_total: bool,
}

impl FunctionValue {
    fn new(callable: &CallableTypeData) -> Self {
        Self {
            inputs: callable.parameters().iter().map(|parameter| parameter.ty()).collect(),
            result: callable.result(),
            is_total: promises_total(callable),
        }
    }
}

/// Whether a function value promises to end normally, for all of its inputs or for some.
fn promises_total(callable: &CallableTypeData) -> bool {
    let body = callable.phase_behaviors().body();

    callable.constness() == CallableConstness::Constant
        || body.promises(ExecutionProperty::Total)
        || body
            .execution_promises()
            .iter()
            .flat_map(|promise| promise.properties())
            .any(|property| property.implies(ExecutionProperty::Total))
}

impl Compilation {
    /// Returns the errors for the methods of a trait that are such function values in a view of the trait, or whose
    /// results contain one.
    pub(in crate::compilation) fn total_method_diagnostics(
        &self,
        definition: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let owner = GenericOwnerId::try_new(definition.into()).expect("a trait owns generic parameters");

        let declaration = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        let application = values.intern_trait_application(TraitApplicationData::new(
            definition,
            identity_substitution(values, owner, declaration.value().parameters())?,
        ))?;

        let end = CycleEnd::Declaration(definition.into());
        let mut diagnostics = DiagnosticBag::new();

        for (method, function) in self.view_functions(application, cancellation)? {
            if self.takes(end, &function, cancellation)?
                || self.has_function_taking(end, function.result, cancellation)?
            {
                self.add_type_cycle(TypeCycle::TotalFunction, method, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Whether a type contains a `total` function value that takes the end of a cycle or a type that contains it.
    pub(super) fn has_function_taking(
        &self,
        end: CycleEnd,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            for function in self.function_values(ty, cancellation)? {
                if self.takes(end, &function, cancellation)? {
                    return Ok(true);
                }
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.contained_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Whether a function value is `total` and takes a type that is or contains the end of a cycle.
    fn takes(
        &self,
        end: CycleEnd,
        function: &FunctionValue,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        Ok(function.is_total
            && self.leads_to(end, function.inputs.iter().copied(), Self::contained_types, cancellation)?)
    }

    /// Returns the types that the function values of a type take, without those in its parts.
    pub(super) fn function_inputs(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        Ok(self
            .function_values(ty, cancellation)?
            .into_iter()
            .flat_map(|function| function.inputs)
            .collect())
    }

    /// Returns the function values that a type is made of, without those in its parts.
    fn function_values(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<FunctionValue>, FactQueryError> {
        Ok(match self.semantic_value_store()?.type_data(ty) {
            TypeData::Callable(callable) => vec![FunctionValue::new(callable)],
            TypeData::TraitView(application) => self
                .view_functions(*application, cancellation)?
                .into_iter()
                .map(|(_, function)| function)
                .collect(),
            _ => Vec::new(),
        })
    }

    /// Returns the methods that a trait view can call, each as a function value.
    fn view_functions(
        &self,
        application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(AnySymbolId, FunctionValue)>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let view = values.intern_type(TypeData::TraitView(application))?;
        let declaration = trait_declaration(&context, values.trait_application_data(application).definition())?;
        let mut functions = Vec::new();

        for &member in declaration.callable_members() {
            // A declaration with errors was reported where it is written.
            let mut reported = DiagnosticBag::new();

            if let Some((instance, signature)) =
                self.trait_view_signature(&context, member, application, view, &mut reported)?
                && let TypeData::Callable(callable) = values.type_data(signature.callable_type())
            {
                let mut function = FunctionValue::new(callable);

                // The signature leaves out what the method promises only in a `when(...)` group.
                let common = self.common_execution_contract(instance, cancellation)?;
                let possible = self.possible_contracts(instance, cancellation)?;

                function.is_total |= common
                    .domains
                    .iter()
                    .chain(possible.iter().flat_map(|contract| contract.domains.iter()))
                    .flat_map(|domain| domain.properties.iter())
                    .any(|property| property.implies(ExecutionProperty::Total));

                functions.push((member.into(), function));
            }
        }

        Ok(functions)
    }

    /// Returns the types that a type contains: those of its parts, what its borrows and pointers lead to, and the results
    /// of its function values.
    pub(super) fn contained_types(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        match values.type_data(ty) {
            TypeData::Borrow { target, .. } => Ok(vec![*target]),
            TypeData::Callable(_) | TypeData::TraitView(_) => Ok(self
                .function_values(ty, cancellation)?
                .into_iter()
                .map(|function| function.result)
                .collect()),
            TypeData::Named { substitution, .. }
                if matches!(
                    self.available_compiler_known_symbols().type_representation(values, ty),
                    Some(
                        RepresentationRole::RawPointer
                            | RepresentationRole::DevicePointer
                            | RepresentationRole::FunctionPointer
                    )
                ) =>
            {
                self.type_arguments(*substitution)
            }
            _ => self.part_types(ty, cancellation),
        }
    }
}
