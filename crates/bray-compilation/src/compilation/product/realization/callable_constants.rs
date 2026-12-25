use std::collections::{BTreeMap, BTreeSet};

use bray_binder::BindingQueryContext;
use bray_codegen::{
    CodegenConstantCallableMapping, CodegenStaticStorageMapping, CodegenSymbolKey, CodegenTarget, CodegenUnit,
    child_constants, demanded_constants,
};
use bray_ir::{
    MirAnonymousCallableReference, MirExecutableTemplateId, MirImportedExecutableKey, MirTargetContract, MirUnit,
    MirUnitKey,
};
use bray_symbols::{
    CallableDefinitionId, CallableExecution, ConstantCallable, ConstantCode, ConstantValueId, ConstantValueKind,
    GenericOwnerId, GenericSubstitutionData, ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext,
    TraitApplicationData, TypeData, TypeId,
};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use crate::compilation::binder::{binding_query_error, visible_generic_parameters};
use crate::fact::{CancellationToken, FactQueryError};

/// The function that a callable value in a constant stands for.
pub(super) struct ConcreteConstantCallable {
    pub(super) instance: ConcreteCodegenInstance,
    execution: CallableExecution,
}

impl Compilation {
    /// Returns the values that the constants of a function and `additional` ones consist of.
    pub(super) fn codegen_constant_values(
        &self,
        instance: &ConcreteCodegenInstance,
        mir: &MirUnit,
        additional: impl IntoIterator<Item = ConstantValueId>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<ConstantValueId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let mut pending = demanded_constants([mir]).values().iter().copied().collect::<Vec<_>>();
        let mut visited = BTreeSet::new();

        pending.extend(additional);

        for (term, ty) in mir.referenced_constant_terms() {
            pending.push(self.codegen_constant(term, ty, instance, cancellation)?);
        }

        while let Some(value) = pending.pop() {
            if visited.insert(value) {
                pending.extend(child_constants(values.constant_value_data(value).kind()));
            }
        }

        Ok(visited)
    }

    /// Returns the symbol for each callable value in the constants and the static storage of a code generation unit.
    pub(super) fn codegen_constant_callable_mappings(
        &self,
        unit: &CodegenUnit,
        static_storages: &[CodegenStaticStorageMapping],
        target: &CodegenTarget,
        reachability: &ConcreteCodegenReachability,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CodegenConstantCallableMapping>, CodegenPreparationError> {
        let mut mappings = Vec::new();

        for instance in unit.instances() {
            let owner = reachability
                .instance(instance.key())
                .expect("retained codegen instance must have a concrete realization");

            let initial_value = static_storages
                .iter()
                .find(|storage| storage.owner() == instance.key() && storage.defines_storage())
                .map(CodegenStaticStorageMapping::initial_value);

            let callables =
                self.codegen_constant_callables(owner, instance.mir(), initial_value, target, cancellation)?;

            mappings.extend(callables.into_iter().map(|(value, callable)| {
                let key = callable.instance.key().clone();

                let symbol = match callable.execution {
                    CallableExecution::Synchronous => CodegenSymbolKey::Instance(key),
                    CallableExecution::Asynchronous => CodegenSymbolKey::FrameFactory(key),
                };

                CodegenConstantCallableMapping::new(instance.key().clone(), value, symbol)
            }));
        }

        Ok(mappings)
    }

    /// Returns the functions that callable values stand for in the constants of a function and in the value that a
    /// static begins with.
    pub(super) fn codegen_constant_callables(
        &self,
        owner: &ConcreteCodegenInstance,
        mir: &MirUnit,
        initial_value: Option<ConstantValueId>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<ConstantValueId, ConcreteConstantCallable>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let constants = self.codegen_constant_values(owner, mir, initial_value, cancellation)?;
        let mut callables = BTreeMap::new();

        for constant in constants {
            let data = values.constant_value_data(constant);

            let ConstantValueKind::Callable(callable) = data.kind() else {
                continue;
            };

            let instance = match callable {
                ConstantCallable::Declaration { callable, implementation } => {
                    let function = self.concrete_codegen_constant_function(
                        owner,
                        values.callable_instance_data(*callable),
                        *implementation,
                        target,
                        cancellation,
                    )?;

                    // The value doesn't say whether a path through a trait selected the function.
                    self.entered_through_trait(function, cancellation)?
                }
                ConstantCallable::Code(lambda) => self.concrete_codegen_lambda(owner, lambda, target, cancellation)?,
            };

            let TypeData::Callable(ty) = values.type_data(data.ty()) else {
                panic!("a callable value has a callable type: {data:?}");
            };

            callables.insert(constant, ConcreteConstantCallable { instance, execution: ty.execution() });
        }

        Ok(callables)
    }

    /// Returns the function of a lambda expression, as the declaration around it creates it.
    fn concrete_codegen_lambda(
        &self,
        owner: &ConcreteCodegenInstance,
        lambda: &ConstantCode,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let reference = match self.constant_code_unit(lambda) {
            Some(unit) => MirAnonymousCallableReference::bound(unit),
            None => MirAnonymousCallableReference::imported(MirImportedExecutableKey::new(
                lambda.owner,
                MirExecutableTemplateId::new(lambda.ordinal),
            )),
        };

        let template = match &reference {
            MirAnonymousCallableReference::Bound(unit) => MirUnitKey::Bound(unit.clone()),
            MirAnonymousCallableReference::Imported(key) => MirUnitKey::ImportedExecutable(*key),
        };

        let binding_context = self.binding_context(cancellation)?;
        let mut around = Some(lambda.owner);

        // The function around a default value has the constraints.
        while let Some(symbol) = around
            && CallableDefinitionId::try_new(symbol).is_none()
        {
            around = binding_context.containing_symbol(symbol).map_err(binding_query_error)?;
        }

        let declaration = around.unwrap_or(lambda.owner);

        let substitution = self.realize_codegen_substitution(lambda.substitution)?;

        let implementation = lambda
            .subject
            .map(|subject| self.concrete_codegen_code_implementation(owner, lambda, subject, cancellation))
            .transpose()?;

        let mut witnesses = self.concrete_codegen_forwarded_constraint_witnesses(
            owner,
            declaration,
            substitution,
            implementation.as_slice(),
            cancellation,
        )?;

        witnesses.extend(implementation);

        let around = ConcreteCodegenInstance::specialized_helper(
            template,
            substitution,
            self.codegen_specialization(substitution)?,
            &self.concrete_codegen_witnesses(witnesses, cancellation)?,
            implementation,
            MirTargetContract::new(target.profile().clone(), self.selected_target().target().runtime_abi()),
        );

        self.concrete_codegen_anonymous_callable(&around, &reference, lambda.ty)
    }

    /// Returns the implementation whose `Self` some code of a trait runs with.
    fn concrete_codegen_code_implementation(
        &self,
        owner: &ConcreteCodegenInstance,
        code: &ConstantCode,
        subject: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationInstanceId, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;

        let Some(SelfTypeContext::Trait(definition)) = binding_context
            .enclosing_self_type_context(code.owner)
            .map_err(binding_query_error)?
        else {
            panic!("only the code of a trait keeps what `Self` stands for: {code:?}");
        };

        let around = values.generic_substitution_data(code.substitution);

        let (parameters, arguments): (Vec<_>, Vec<_>) =
            visible_generic_parameters(binding_context.symbols(), definition.into())
                .into_iter()
                .map(|parameter| {
                    let argument = around
                        .argument_for(parameter)
                        .expect("the arguments of a member include those of its trait");

                    (parameter, argument)
                })
                .unzip();

        let substitution = GenericSubstitutionData::try_new(
            GenericOwnerId::try_new(definition.into()).expect("a trait can be generic"),
            parameters,
            arguments,
        )
        .expect("each parameter of the trait has its argument")
        .with_choices(
            // The nested choices are shared.
            around
                .choices()
                .iter()
                .filter(|choice| choice.constraint().declaration().symbol() == definition.into())
                .cloned(),
        );

        let application = values
            .intern_generic_substitution(substitution)
            .and_then(|substitution| {
                values.intern_trait_application(TraitApplicationData::new(definition, substitution))
            })
            .map_err(FactQueryError::SemanticValueStore)?;

        self.concrete_codegen_requirement_witness(
            owner.implementation_witnesses().iter().copied(),
            ImplementationRequirementKey::new(subject, application),
            cancellation,
        )
    }
}
