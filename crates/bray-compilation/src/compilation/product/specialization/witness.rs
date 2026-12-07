use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_codegen::CodegenImplementationWitness;
use bray_symbols::{
    CallableInstanceData, CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, GenericSubstitutionId,
    ImplementationInstanceData, ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection,
    ImplementationSymbolId, SymbolQueryRequest,
};

use super::instance::ConcreteCodegenInstance;
use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::implementation::implementation_instance_requirement;
use crate::compilation::product::realization::substitute_contextual_self_in_substitution;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn concrete_codegen_matching_witness(
        &self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<ImplementationInstanceId>, CodegenPreparationError> {
        for witness in witnesses {
            if requirement == self.concrete_codegen_witness_requirement(witness, cancellation)? {
                return Ok(Some(witness));
            }
        }

        Ok(None)
    }

    fn concrete_codegen_witness_requirement(
        &self,
        witness: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationRequirementKey, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;

        implementation_instance_requirement(&binding_context, witness).map_err(CodegenPreparationError::from)
    }

    pub(super) fn concrete_codegen_forwarded_constraint_witnesses(
        &self,
        owner: &ConcreteCodegenInstance,
        callable: &CallableInstanceData,
        direct_witnesses: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let symbol = callable.definition().callable_symbol().into_any();
        let binding_context = self.binding_context(cancellation)?;

        // An implementation member also dispatches through its implementation's constraints.
        let implementation = binding_context
            .containing_symbol(symbol)
            .map_err(binding_query_error)?
            .and_then(ImplementationSymbolId::try_from_any)
            .map(ImplementationSymbolId::into_any);

        let mut requirements = Vec::new();

        for generic_owner in [Some(symbol), implementation]
            .into_iter()
            .flatten()
            .filter_map(GenericOwnerId::try_new)
        {
            requirements.extend(self.concrete_codegen_constraint_requirements(
                generic_owner,
                callable.substitution(),
                cancellation,
            )?);
        }

        let mut forwarded = Vec::new();

        for requirement in requirements {
            let available = direct_witnesses
                .iter()
                .copied()
                .chain(owner.implementation_witnesses().iter().copied());

            let witness = self.concrete_codegen_requirement_witness(available, requirement, cancellation)?;

            forwarded.push(witness);
        }

        Ok(forwarded)
    }

    pub(super) fn concrete_codegen_implementation_constraint_witnesses(
        &self,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let instance = values.implementation_instance_data(implementation);

        let owner = GenericOwnerId::try_new(instance.definition().into_any()).ok_or_else(|| {
            ProductQueryFailure::missing(
                ProductQueryContext::Implementation(implementation),
                ProductDataKind::GenericOwner,
            )
        })?;

        let requirements =
            self.concrete_codegen_constraint_requirements(owner, instance.substitution(), cancellation)?;

        let mut witnesses = Vec::new();

        for requirement in requirements {
            witnesses.push(self.concrete_codegen_requirement_witness(std::iter::empty(), requirement, cancellation)?);
        }

        Ok(witnesses)
    }

    pub(in crate::compilation::product) fn concrete_codegen_requirement_witness(
        &self,
        available: impl IntoIterator<Item = ImplementationInstanceId>,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationInstanceId, CodegenPreparationError> {
        let available = available.into_iter().collect::<Vec<_>>();

        let context = self
            .checker_context(cancellation)?
            .with_implementation_witnesses(available.iter().copied());

        let mut normalizer = bray_checker::TypeNormalizer::new(&context, None);

        let subject = normalizer
            .normalize_type(requirement.subject())
            .map_err(crate::compilation::product::realization::codegen_checker_error)?;

        let application = normalizer
            .normalize_trait_application(requirement.trait_application())
            .map_err(crate::compilation::product::realization::codegen_checker_error)?;

        let diagnostics = normalizer.take_diagnostics();

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let requirement = ImplementationRequirementKey::new(subject, application);

        if let Some(witness) = self.concrete_codegen_matching_witness(available, requirement, cancellation)? {
            return Ok(witness);
        }

        let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

        if selection.diagnostics().has_errors() {
            return Err(CodegenPreparationError::Diagnostics(selection.diagnostics().clone()));
        }

        let ImplementationSelection::Selected(witness) = selection.value() else {
            panic!(
                "product ImplementationSelectionMismatch construction failed: requirement={:?}, actual={:?}",
                requirement,
                selection.value()
            );
        };

        Ok(*witness)
    }

    pub(in crate::compilation::product) fn concrete_codegen_constraint_requirements(
        &self,
        owner: GenericOwnerId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationRequirementKey>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let constraints = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        if constraints.diagnostics().has_errors() {
            return Err(CodegenPreparationError::Diagnostics(constraints.diagnostics().clone()));
        }

        let context = crate::compilation::checker::CompilationCheckerContext::new(binding_context);
        let mut requirements = Vec::new();

        for constraint in constraints.value().constraints() {
            let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
                continue;
            };

            let subject = values
                .substitute_type(subject, substitution)
                .map_err(FactQueryError::SemanticValueStore)?;

            let application = values
                .substitute_trait_application(application, substitution)
                .map_err(FactQueryError::SemanticValueStore)?;

            let application_data = values.trait_application_data(application);

            if bray_checker::built_in_trait_operation(&context, subject, application).is_some()
                || self.is_copyable_trait(application_data.definition())?
            {
                continue;
            }

            requirements.push(ImplementationRequirementKey::new(subject, application));
        }

        Ok(requirements)
    }

    pub(super) fn concrete_codegen_demand_witnesses(
        &self,
        witnesses: &[ImplementationInstanceId],
        owner_substitution: Option<GenericSubstitutionId>,
        contextual_self: Option<(bray_symbols::SelfTypeContext, bray_symbols::TypeId)>,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        witnesses
            .iter()
            .map(|witness| -> Result<_, CodegenPreparationError> {
                let data = values.implementation_instance_data(*witness);

                let substitution = match owner_substitution {
                    Some(owner) => values
                        .substitute_generic_substitution(data.substitution(), owner)
                        .map_err(FactQueryError::SemanticValueStore)?,
                    None => data.substitution(),
                };

                let substitution = substitute_contextual_self_in_substitution(values, substitution, contextual_self)?;

                let substitution = self.realize_codegen_substitution(substitution)?;

                values
                    .intern_implementation_instance(ImplementationInstanceData::new(data.definition(), substitution))
                    .map_err(|error| FactQueryError::SemanticValueStore(error).into())
            })
            .collect()
    }

    pub(in crate::compilation::product) fn concrete_codegen_witnesses(
        &self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(CodegenImplementationWitness, ImplementationInstanceId)>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let mut concrete = BTreeMap::new();

        for witness in witnesses {
            let data = values.implementation_instance_data(witness);

            let definition = self.portable_codegen_symbol_key(&binding_context, data.definition().into_any())?;

            let specialization = self.codegen_specialization(data.substitution())?;

            let identity =
                CodegenImplementationWitness::try_new(definition.clone(), specialization).unwrap_or_else(|| {
                    let actual = definition.kind();

                    panic!(
                        "implementation witness requires an implementation key: key={definition:?}, actual={actual:?}"
                    );
                });

            match concrete.insert(identity.clone(), witness) {
                Some(existing) if existing != witness => {
                    panic!(
                        "product ConflictingImplementationWitness construction failed: identity={:?}, existing={:?}, actual={:?}",
                        identity, existing, witness
                    );
                }
                Some(_) | None => {}
            }
        }

        Ok(concrete.into_iter().collect())
    }
}
