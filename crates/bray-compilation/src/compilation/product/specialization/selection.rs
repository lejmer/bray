use bray_codegen::{
    CodegenImplementationWitness, CodegenInstanceKey, CodegenSpecialization, CodegenTarget, DemandedCallableInstance,
    IntrinsicCall,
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
use crate::compilation::product::specialization_identity::encoding::structural_type_identity;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

pub(in crate::compilation::product) enum ConcreteCodegenCallee {
    Instance(ConcreteCodegenInstance),
    Intrinsic(IntrinsicCall),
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
            MirTargetContract::new(target.profile().clone(), self.selected_target().target().runtime_abi()),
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

        let target = MirTargetContract::new(target.profile().clone(), self.selected_target().target().runtime_abi());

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
            &callable,
            &witnesses,
            cancellation,
        )?);

        self.concrete_codegen_callable_with_context(callable, witnesses, None, default_provider, target, cancellation)
            .map(ConcreteCodegenCallee::Instance)
    }

    fn concrete_codegen_generic_callee(
        &self,
        owner: &ConcreteCodegenInstance,
        demand: &DemandedCallableInstance,
        default_provider: Option<bray_symbols::DefaultValueProvider>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenCallee, CodegenPreparationError> {
        let dispatch = demand
            .trait_dispatch()
            .expect("generic callable demand retains checked dispatch");

        let owner_substitution = owner.substitution().expect("generic dispatch retains its owner substitution");

        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let requirement = crate::compilation::implementation::dispatch_requirement(&binding_context, dispatch)
            .map_err(crate::compilation::product::realization::codegen_checker_error)?;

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

        let requirement = ImplementationRequirementKey::new(subject, application);

        let mut witnesses =
            self.concrete_codegen_demand_witnesses(demand.witnesses(), Some(owner_substitution), contextual_self)?;

        let witness = self.concrete_codegen_matching_witness(
            witnesses
                .iter()
                .copied()
                .chain(owner.implementation_witnesses().iter().copied()),
            requirement,
            cancellation,
        )?;

        let Some(witness) = witness else {
            if dispatch.trait_default_requirement().is_some() {
                return Err(ProductQueryFailure::missing(
                    ProductQueryContext::ImplementationRequirement(requirement),
                    ProductDataKind::ImplementationWitness,
                )
                .into());
            }

            let intrinsic = demand.intrinsic().ok_or_else(|| {
                ProductQueryFailure::missing(ProductQueryContext::CallSite(demand.site()), ProductDataKind::Intrinsic)
            })?;

            let context = crate::compilation::checker::CompilationCheckerContext::new(binding_context);

            assert!(
                bray_checker::built_in_trait_operation(&context, subject, application).is_some(),
                "an intrinsic call without an implementation must be a built-in operation: {requirement:?}"
            );

            let intrinsic = match intrinsic {
                bray_ir::MirCallIntrinsic::Unary(operator) => IntrinsicCall::Unary(operator),
                bray_ir::MirCallIntrinsic::Binary(operator) => {
                    let data = values.type_data(subject);

                    let operand = match data {
                        bray_symbols::TypeData::Borrow { target, .. } => *target,
                        _ => subject,
                    };

                    let representation = self.available_compiler_known_symbols().type_representation(values, operand);

                    IntrinsicCall::Binary(match representation {
                        Some(role) if role.complex_component().is_some() => operator.for_complex(),
                        Some(role) if role.real_format().is_some() => operator.for_real(),
                        _ => operator,
                    })
                }
                bray_ir::MirCallIntrinsic::Comparison { less, equal, greater } => {
                    IntrinsicCall::Comparison { less, equal, greater }
                }
                bray_ir::MirCallIntrinsic::Conversion(target) => {
                    let target = values
                        .substitute_type(target, owner_substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let target = substitute_contextual_self(values, target, contextual_self)?;

                    let conversion = bray_checker::built_in_conversion_plan_for_context(&context, subject, target)
                        .ok_or_else(|| {
                            ProductQueryFailure::missing(
                                ProductQueryContext::ImplementationRequirement(requirement),
                                ProductDataKind::ConversionPlan,
                            )
                        })?;

                    IntrinsicCall::Conversion(conversion)
                }
            };

            return Ok(ConcreteCodegenCallee::Intrinsic(intrinsic));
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

        let implementation = values.implementation_instance_data(witness);

        let fulfillments = implementation_fulfillments(&binding_context, implementation.definition())?;

        let application = values.trait_application_data(application);

        let callable = implementation_callable_instance(
            &binding_context,
            fulfillments.callables,
            member,
            application.substitution(),
            implementation.substitution(),
        )?
        .ok_or_else(|| {
            ProductQueryFailure::missing(
                ProductQueryContext::Implementation(witness),
                ProductDataKind::CallableFulfillment,
            )
        })?;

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
        .map(ConcreteCodegenCallee::Instance)
    }

    pub(in crate::compilation::product) fn concrete_codegen_callable_data(
        &self,
        owner: &ConcreteCodegenInstance,
        callable: &CallableInstanceData,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let callable = substitute_callable_instance(values, *callable, owner.substitution(), contextual_self)?;

        let callable = self.normalize_codegen_callable_arguments(callable, owner, cancellation)?;

        let witnesses = self.concrete_codegen_forwarded_constraint_witnesses(owner, &callable, &[], cancellation)?;

        self.concrete_codegen_callable(callable, witnesses, target, cancellation)
    }
}
