use bray_codegen::{
    CodegenImplementationWitness, CodegenInstanceKey, CodegenSpecialization, CodegenTarget, DemandedCallableInstance,
};
use bray_ir::{MirGeneratedLifecycleKey, MirGeneratedLifecycleRole, MirHelperReference, MirTargetContract, MirUnitKey};
use bray_symbols::{
    CallableInstanceData, ExactSymbolId, ImplementationInstanceId, ImplementationRequirementKey, StaticInstanceKey,
    StaticReferenceSelection, TraitCallableMemberSymbolId,
};

use super::instance::ConcreteCodegenInstance;
use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::implementation::{implementation_callable_instance, implementation_fulfillments};
use crate::compilation::product::realization::{
    codegen_instance_contextual_self, substitute_callable_instance, substitute_contextual_self,
    substitute_contextual_self_in_application, substitute_contextual_self_in_substitution,
};
use crate::compilation::product::specialization::identity::encoding::structural_type_identity;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

pub(in crate::compilation::product) enum ConcreteCodegenCallee {
    Instance(ConcreteCodegenInstance),
    Conversion(bray_ir::SelectedConversion),
}

/// What a dispatch through a trait reaches.
struct CodegenDispatch {
    /// The type and the trait application that the dispatch asks for.
    requirement: ImplementationRequirementKey,
    /// The implementations that the call brings along.
    witnesses: Vec<ImplementationInstanceId>,
    /// The implementation of the requirement. Only a built-in conversion has none.
    implementation: Option<ImplementationInstanceId>,
}

type ConcreteStaticSelection = (
    StaticInstanceKey,
    CodegenSpecialization,
    Vec<(CodegenImplementationWitness, ImplementationInstanceId)>,
);

impl Compilation {
    pub(in crate::compilation::product) fn concrete_codegen_static_selection(
        &self,
        owner: &ConcreteCodegenInstance,
        reference: &StaticReferenceSelection,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteStaticSelection, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let declaration = reference.template().declaration();

        let (substitution, witnesses) = if reference.closed_instance().is_some() {
            (reference.substitution(), reference.selected_witnesses().to_vec())
        } else {
            let substitution = match owner.substitution() {
                Some(owner) => values
                    .substitute_generic_substitution(reference.substitution(), owner)
                    .map_err(FactQueryError::SemanticValueStore)?,
                None => reference.substitution(),
            };

            let binding_context = self.binding_context(cancellation)?;
            let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

            let substitution = substitute_contextual_self_in_substitution(values, substitution, contextual_self)?;

            let selected_witnesses =
                if reference.selected_witnesses().is_empty() && owner.static_declaration() == Some(declaration) {
                    owner.implementation_witnesses()
                } else {
                    reference.selected_witnesses()
                };

            let witnesses =
                self.concrete_codegen_demand_witnesses(selected_witnesses, owner.substitution(), contextual_self)?;

            (substitution, witnesses)
        };

        let substitution = self.realize_codegen_substitution(substitution)?;

        let instance =
            StaticInstanceKey::new(declaration, substitution, witnesses.iter().copied(), reference.target().clone());

        let specialization = self.codegen_specialization(substitution)?;
        let witnesses = self.concrete_codegen_witnesses(witnesses, cancellation)?;

        Ok((instance, specialization, witnesses))
    }

    pub(in crate::compilation::product) fn concrete_codegen_anonymous_callable(
        &self,
        owner: &ConcreteCodegenInstance,
        reference: &bray_ir::MirAnonymousCallableReference,
        callable_type: bray_symbols::TypeId,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        ConcreteCodegenInstance::anonymous_callable(owner, reference, callable_type).ok_or_else(|| {
            ProductQueryFailure::missing(
                ProductQueryContext::Instance(owner.key().clone()),
                ProductDataKind::AnonymousCallableInstance,
            )
            .into()
        })
    }

    pub(in crate::compilation::product) fn concrete_codegen_bound_helper(
        &self,
        owner: &ConcreteCodegenInstance,
        unit: bray_bound_tree::BoundUnitKey,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        ConcreteCodegenInstance::inherited_helper(owner, MirUnitKey::Bound(unit)).ok_or_else(|| {
            ProductQueryFailure::missing(
                ProductQueryContext::Instance(owner.key().clone()),
                ProductDataKind::BoundHelperInstance,
            )
            .into()
        })
    }

    pub(in crate::compilation::product) fn concrete_codegen_lifecycle(
        &self,
        reference: MirHelperReference,
        target: &CodegenTarget,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let reference = self.canonical_lifecycle_reference(reference, &self.state.cancellation)?;

        let role = MirGeneratedLifecycleRole::from_reference(&reference).unwrap_or_else(|| {
            panic!("checked native MissingHelperInstance contract failed: {:?}", reference);
        });

        let ty = reference.lifecycle_type().unwrap_or_else(|| {
            panic!("checked native MissingHelperInstance contract failed: {:?}", reference);
        });

        let binding_context = self.binding_context(&self.state.cancellation)?;

        let identity = structural_type_identity(self.semantic_value_store()?, &binding_context, ty)?;

        let key = CodegenInstanceKey::new(
            MirUnitKey::GeneratedLifecycle(MirGeneratedLifecycleKey::new(role, identity).with_execution(
                if matches!(reference, MirHelperReference::LifecycleFrame { .. }) {
                    bray_symbols::CallableExecution::Asynchronous
                } else {
                    bray_symbols::CallableExecution::Synchronous
                },
            )),
            CodegenSpecialization::NonGeneric,
            [],
            MirTargetContract::new(target.profile().clone(), self.selected_target().runtime_abi()),
        );

        let context = ProductQueryContext::Instance(key.clone());

        ConcreteCodegenInstance::try_generated_lifecycle(key, reference).ok_or_else(|| {
            panic!(
                "product Conflict construction failed: context={:?}, data={:?}",
                context,
                ProductDataKind::GeneratedLifecycleInstance
            );
        })
    }

    pub(in crate::compilation::product) fn concrete_codegen_callable(
        &self,
        callable: CallableInstanceData,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        self.concrete_codegen_callable_with_context(callable, witnesses, None, None, target, cancellation)
    }

    fn concrete_codegen_callable_with_context(
        &self,
        callable: CallableInstanceData,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        contextual_self_witness: Option<ImplementationInstanceId>,
        default_provider: Option<bray_symbols::DefaultValueProvider>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        cancellation.check()?;

        let substitution = self.realize_codegen_substitution(callable.substitution())?;
        let callable = CallableInstanceData::new(callable.definition(), substitution);
        let callable = self.called_function(callable, cancellation)?;

        let template = match default_provider {
            Some(provider) => self.runtime_default_template(
                provider.symbol(),
                &MirHelperReference::DefaultValue(provider),
                cancellation,
            )?,
            None => self.codegen_callable_template(callable.definition(), cancellation)?,
        };

        let specialization = self.codegen_specialization(callable.substitution())?;
        let witnesses = self.concrete_codegen_witnesses(witnesses, cancellation)?;

        let target = MirTargetContract::new(target.profile().clone(), self.selected_target().runtime_abi());

        if default_provider.is_some() {
            return Ok(ConcreteCodegenInstance::specialized_helper(
                template,
                substitution,
                specialization,
                &witnesses,
                contextual_self_witness,
                target,
            ));
        }

        let key = ConcreteCodegenInstance::specialization_key(
            template,
            specialization.clone(),
            &witnesses,
            contextual_self_witness,
            target,
        );

        let context = ProductQueryContext::Instance(key.clone());

        ConcreteCodegenInstance::try_callable(key, callable, specialization, witnesses, contextual_self_witness)
            .ok_or_else(|| {
                panic!(
                    "product Conflict construction failed: context={:?}, data={:?}",
                    context,
                    ProductDataKind::ConcreteInstance
                );
            })
    }

    pub(in crate::compilation::product) fn concrete_codegen_callee(
        &self,
        owner: &ConcreteCodegenInstance,
        demand: &DemandedCallableInstance,
        default_provider: Option<bray_symbols::DefaultValueProvider>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenCallee, CodegenPreparationError> {
        let callee = self.concrete_codegen_selected_callee(owner, demand, default_provider, target, cancellation)?;

        Ok(match callee {
            ConcreteCodegenCallee::Instance(callee) if demand.completes_directly() => {
                ConcreteCodegenCallee::Instance(callee.with_direct_completion(true))
            }
            callee => callee,
        })
    }

    fn concrete_codegen_selected_callee(
        &self,
        owner: &ConcreteCodegenInstance,
        demand: &DemandedCallableInstance,
        default_provider: Option<bray_symbols::DefaultValueProvider>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenCallee, CodegenPreparationError> {
        if demand.trait_dispatch().is_some() {
            return self.concrete_codegen_generic_callee(owner, demand, default_provider, target, cancellation);
        }

        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;
        let reference = demand.reference();
        let callable = reference.instance();

        let substitution = match owner.substitution() {
            Some(owner_substitution) => values
                .substitute_generic_substitution(callable.substitution(), owner_substitution)
                .map_err(FactQueryError::SemanticValueStore)?,
            None => callable.substitution(),
        };

        let mut witnesses =
            self.concrete_codegen_demand_witnesses(demand.witnesses(), owner.substitution(), contextual_self)?;

        let substitution = substitute_contextual_self_in_substitution(values, substitution, contextual_self)?;

        let callable = CallableInstanceData::new(callable.definition(), substitution);
        let callable = self.normalize_codegen_callable_arguments(callable, owner, cancellation)?;

        witnesses.extend(self.concrete_codegen_forwarded_constraint_witnesses(
            owner,
            callable.definition().symbol(),
            callable.substitution(),
            &witnesses,
            cancellation,
        )?);

        self.concrete_codegen_callable_with_context(callable, witnesses, None, default_provider, target, cancellation)
            .map(ConcreteCodegenCallee::Instance)
    }

    /// Selects the implementation that a dispatch through a trait reaches from `owner`.
    fn concrete_codegen_dispatch(
        &self,
        owner: &ConcreteCodegenInstance,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
        is_conversion: bool,
        cancellation: &CancellationToken,
    ) -> Result<CodegenDispatch, CodegenPreparationError> {
        let owner_substitution = owner.substitution().expect("generic dispatch retains its owner substitution");

        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let subject = requirement.subject();
        let application = requirement.trait_application();

        let subject = values
            .substitute_type(subject, owner_substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let application = values
            .substitute_trait_application(application, owner_substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let subject = substitute_contextual_self(values, subject, contextual_self)?;

        let application = substitute_contextual_self_in_application(values, application, contextual_self)?;

        // The implementation of the refined application provides the members that a refinement restates.
        let application =
            crate::compilation::trait_refinement::applied_refined_trait_application(&binding_context, application)
                .map_err(crate::compilation::binder::binding_query_error)?
                .unwrap_or(application);

        let witnesses = self.concrete_codegen_demand_witnesses(witnesses, Some(owner_substitution), contextual_self)?;

        let available = witnesses
            .iter()
            .chain(owner.implementation_witnesses())
            .copied()
            .collect::<Vec<_>>();

        let requirement = self.normalize_codegen_requirement(
            &available,
            ImplementationRequirementKey::new(subject, application),
            cancellation,
        )?;

        let implementation = if is_conversion {
            let realized = self.realize_codegen_requirement(requirement)?;

            self.concrete_codegen_matching_witness(available, realized, cancellation)?
        } else {
            Some(self.concrete_codegen_requirement_witness(available, requirement, cancellation)?)
        };

        Ok(CodegenDispatch { requirement, witnesses, implementation })
    }

    /// Returns a trait's own declaration of the member that a call dispatches to, with the implementation that the call
    /// reaches. The conditions that the trait member states speak of that implementation.
    pub(in crate::compilation::product) fn concrete_codegen_dispatched_declaration(
        &self,
        owner: &ConcreteCodegenInstance,
        callable: CallableInstanceData,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<(CallableInstanceData, Vec<ImplementationInstanceId>, ImplementationInstanceId), CodegenPreparationError>
    {
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let CodegenDispatch { requirement, mut witnesses, implementation } =
            self.concrete_codegen_dispatch(owner, requirement, witnesses, false, cancellation)?;

        let implementation = implementation
            .unwrap_or_else(|| panic!("a call of a trait member reaches an implementation: {requirement:?}"));

        witnesses.extend(self.concrete_codegen_implementation_constraint_witnesses(implementation, cancellation)?);
        witnesses.push(implementation);

        let declaration = substitute_callable_instance(
            self.semantic_value_store()?,
            callable,
            owner.substitution(),
            contextual_self,
        )?;

        let declaration = self.normalize_codegen_callable_arguments(declaration, owner, cancellation)?;
        let substitution = self.realize_codegen_substitution(declaration.substitution())?;

        Ok((
            CallableInstanceData::new(declaration.definition(), substitution),
            witnesses,
            implementation,
        ))
    }

    fn concrete_codegen_generic_callee(
        &self,
        owner: &ConcreteCodegenInstance,
        demand: &DemandedCallableInstance,
        default_provider: Option<bray_symbols::DefaultValueProvider>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenCallee, CodegenPreparationError> {
        let requirement = demand
            .trait_dispatch()
            .expect("generic callable demand retains checked dispatch");

        let owner_substitution = owner.substitution().expect("generic dispatch retains its owner substitution");

        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let CodegenDispatch { requirement, mut witnesses, implementation } = self.concrete_codegen_dispatch(
            owner,
            requirement,
            demand.witnesses(),
            demand.conversion().is_some(),
            cancellation,
        )?;

        let subject = requirement.subject();
        let application = requirement.trait_application();

        // Only a built-in conversion has no implementation.
        let Some(witness) = implementation else {
            let requirement = self.realize_codegen_requirement(requirement)?;

            let target = demand.conversion().expect("only a conversion can go without an implementation");

            let target = values
                .substitute_type(target, owner_substitution)
                .map_err(FactQueryError::SemanticValueStore)?;

            let target = substitute_contextual_self(values, target, contextual_self)?;

            let context = crate::compilation::checker::CompilationCheckerContext::new(binding_context);

            let conversion = bray_checker::built_in_conversion_plan_for_context(&context, subject, target)
                .map_err(FactQueryError::from)?
                .ok_or_else(|| {
                    ProductQueryFailure::missing(
                        ProductQueryContext::ImplementationRequirement(requirement),
                        ProductDataKind::ConversionPlan,
                    )
                })?;

            return Ok(ConcreteCodegenCallee::Conversion(conversion));
        };

        witnesses.extend(self.concrete_codegen_implementation_constraint_witnesses(witness, cancellation)?);

        witnesses.push(witness);

        let declaration = substitute_callable_instance(
            values,
            demand.reference().instance(),
            Some(owner_substitution),
            contextual_self,
        )?;

        let declaration = self.normalize_codegen_callable_arguments(declaration, owner, cancellation)?;

        if default_provider.is_some() {
            return self
                .concrete_codegen_callable_with_context(
                    declaration,
                    witnesses,
                    Some(witness),
                    default_provider,
                    target,
                    cancellation,
                )
                .map(ConcreteCodegenCallee::Instance);
        }

        let member_symbol = declaration.definition().symbol();

        let member = TraitCallableMemberSymbolId::try_from_any(member_symbol)
            .expect("checked generic dispatch selects a trait callable member");

        let member = crate::compilation::trait_refinement::refined_trait_member(&binding_context, member)?;

        let implementation = values.implementation_instance_data(witness);

        let fulfillments = implementation_fulfillments(&binding_context, implementation.definition())?;

        let application = values.trait_application_data(application);

        let callable = implementation_callable_instance(
            &binding_context,
            fulfillments.callables,
            member,
            application.substitution(),
            implementation.substitution(),
        )?;

        let Some(callable) = callable else {
            // The check of the implementation reports a member that it doesn't have.
            self.reject_package_errors(cancellation)?;

            return Err(ProductQueryFailure::missing(
                ProductQueryContext::Implementation(witness),
                ProductDataKind::CallableFulfillment,
            )
            .into());
        };

        let selected = crate::compilation::implementation::instantiate_implementation_member(
            &binding_context,
            callable.instance(),
            declaration,
        )?;

        let selected = self.normalize_codegen_callable_arguments(selected, owner, cancellation)?;

        self.concrete_codegen_callable_with_context(
            selected,
            witnesses,
            callable.uses_trait_default().then_some(witness),
            None,
            target,
            cancellation,
        )
        .and_then(|callee| self.entered_through_trait(callee, cancellation))
        .map(ConcreteCodegenCallee::Instance)
    }

    /// Returns the definition of a function that a call enters through a trait. It is a definition of its own only when
    /// the function asserts something that the trait doesn't state.
    pub(in crate::compilation::product) fn entered_through_trait(
        &self,
        callee: ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let Some(callable) = callee.callable_instance() else {
            return Ok(callee);
        };

        let checked = crate::compilation::implementation::entry_checked_requirements(
            &self.binding_context(cancellation)?,
            callable.definition().callable_symbol(),
        )
        .map_err(crate::compilation::binder::binding_query_error)?;

        Ok(if checked.is_empty() {
            callee
        } else {
            callee.with_entry_checks()
        })
    }

    pub(in crate::compilation::product) fn concrete_codegen_callable_data(
        &self,
        owner: &ConcreteCodegenInstance,
        callable: &CallableInstanceData,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        self.concrete_codegen_constant_function(owner, callable, None, target, cancellation)
    }

    /// Returns the function that a constant holds. `implementation` is the one that keeps its body from the trait.
    pub(in crate::compilation::product) fn concrete_codegen_constant_function(
        &self,
        owner: &ConcreteCodegenInstance,
        callable: &CallableInstanceData,
        implementation: Option<ImplementationInstanceId>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let mut witnesses =
            self.concrete_codegen_demand_witnesses(implementation.as_slice(), owner.substitution(), contextual_self)?;

        let implementation = witnesses.first().copied();

        if let Some(implementation) = implementation {
            witnesses.extend(self.concrete_codegen_implementation_constraint_witnesses(implementation, cancellation)?);
        }

        let callable = substitute_callable_instance(values, *callable, owner.substitution(), contextual_self)?;

        let callable = self.normalize_codegen_callable_arguments(callable, owner, cancellation)?;

        witnesses.extend(self.concrete_codegen_forwarded_constraint_witnesses(
            owner,
            callable.definition().symbol(),
            callable.substitution(),
            &witnesses,
            cancellation,
        )?);

        self.concrete_codegen_callable_with_context(callable, witnesses, implementation, None, target, cancellation)
    }
}
