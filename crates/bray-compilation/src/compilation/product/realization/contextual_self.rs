use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_symbols::{
    GenericSubstitutionId, ImplementationCoherenceQuery, ImplementationSymbolId, SelfTypeContext, SemanticValueStore,
    SymbolQueryRequest, TraitApplicationId, TypeId,
};

use super::super::super::binder::{CompilationBindingContext, binding_query_error};
use super::super::super::implementation::implementation_instance_requirement;
use super::super::super::substitution::open_named_type;
use super::super::specialization::ConcreteCodegenInstance;
use crate::compilation::{
    CodegenPreparationError, Compilation, ProductDataKind, ProductQueryContext, ProductQueryFailure,
};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation::product) fn concrete_mir_callables(
        &self,
        instance: &ConcreteCodegenInstance,
        unit: &bray_ir::MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<bray_ir::MirCallableReference, bray_ir::MirCallableReference>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding, instance)?;
        let mut callables = BTreeMap::new();

        for demand in bray_codegen::demanded_callable_instances_for_mir(unit) {
            let reference = demand.reference();

            let callable =
                substitute_callable_instance(values, reference.instance(), instance.substitution(), contextual_self)?;

            let concrete = bray_ir::MirCallableReference::new(callable, reference.abi());

            if concrete != reference {
                callables.insert(reference, concrete);
            }
        }

        Ok(callables)
    }
}

pub(in crate::compilation::product) fn substitute_contextual_self(
    values: &SemanticValueStore,
    ty: TypeId,
    substitution: Option<(SelfTypeContext, TypeId)>,
) -> Result<TypeId, FactQueryError> {
    let Some((context, replacement)) = substitution else {
        return Ok(ty);
    };

    values
        .substitute_contextual_self(ty, context, replacement)
        .map_err(FactQueryError::SemanticValueStore)
}

pub(in crate::compilation::product) fn substitute_contextual_self_in_application(
    values: &SemanticValueStore,
    application: TraitApplicationId,
    substitution: Option<(SelfTypeContext, TypeId)>,
) -> Result<TraitApplicationId, FactQueryError> {
    let Some((context, replacement)) = substitution else {
        return Ok(application);
    };

    values
        .substitute_contextual_self_in_application(application, context, replacement)
        .map_err(FactQueryError::SemanticValueStore)
}

pub(in crate::compilation::product) fn substitute_contextual_self_in_substitution(
    values: &SemanticValueStore,
    substitution: GenericSubstitutionId,
    contextual_self: Option<(SelfTypeContext, TypeId)>,
) -> Result<GenericSubstitutionId, FactQueryError> {
    let Some((context, replacement)) = contextual_self else {
        return Ok(substitution);
    };

    values
        .substitute_contextual_self_in_substitution(substitution, context, replacement)
        .map_err(FactQueryError::SemanticValueStore)
}

pub(in crate::compilation::product) fn substitute_callable_instance(
    values: &SemanticValueStore,
    callable: bray_symbols::CallableInstanceData,
    owner_substitution: Option<GenericSubstitutionId>,
    contextual_self: Option<(SelfTypeContext, TypeId)>,
) -> Result<bray_symbols::CallableInstanceData, FactQueryError> {
    let substitution = match owner_substitution {
        Some(owner) => values
            .substitute_generic_substitution(callable.substitution(), owner)
            .map_err(FactQueryError::SemanticValueStore)?,
        None => callable.substitution(),
    };

    let substitution = substitute_contextual_self_in_substitution(values, substitution, contextual_self)?;

    Ok(bray_symbols::CallableInstanceData::new(callable.definition(), substitution))
}

pub(in crate::compilation::product) fn codegen_instance_contextual_self(
    binding_context: &CompilationBindingContext<'_>,
    instance: &ConcreteCodegenInstance,
) -> Result<Option<(SelfTypeContext, TypeId)>, FactQueryError> {
    let values = binding_context.semantic_values();

    let declaration = match (instance.callable_instance(), instance.substitution()) {
        (Some(callable), _) => Some(callable.definition().symbol()),
        (None, Some(substitution)) => Some(values.generic_substitution_data(substitution).owner().symbol()),
        (None, None) => None,
    };

    let context = match declaration {
        Some(declaration) => match SelfTypeContext::try_new(declaration) {
            Some(context) => Some(context),
            None => binding_context
                .enclosing_self_type_context(declaration)
                .map_err(binding_query_error)?,
        },
        None => None,
    };

    if let Some(witness) = instance.contextual_self_witness() {
        let requirement = implementation_instance_requirement(binding_context, witness)?;

        let implemented =
            SelfTypeContext::Trait(values.trait_application_data(requirement.trait_application()).definition());

        assert!(
            instance.callable_instance().is_none() || context == Some(implemented),
            "a trait's own body runs for an implementation of that trait: {:?}",
            instance.key()
        );

        // A condition that a refinement restates speaks of the refinement's `Self`.
        let context = context
            .filter(|context| matches!(context, SelfTypeContext::Trait(_)))
            .unwrap_or(implemented);

        return Ok(Some((context, requirement.subject())));
    }

    let Some(context) = context else {
        return Ok(None);
    };

    let subject = match context {
        SelfTypeContext::NamedType(definition) => open_named_type(binding_context, definition)?,
        SelfTypeContext::Implementation(implementation) => implementation_subject(binding_context, implementation)?,
        SelfTypeContext::Trait(_) => {
            return Err(ProductQueryFailure::missing(
                ProductQueryContext::Instance(instance.key().clone()),
                ProductDataKind::ContextualSelfWitness,
            )
            .into());
        }
    };

    let subject = match instance.substitution() {
        Some(substitution) => values
            .substitute_type(subject, substitution)
            .map_err(FactQueryError::SemanticValueStore)?,
        None => subject,
    };

    Ok(Some((context, subject)))
}

pub(super) fn implementation_subject(
    binding_context: &CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
) -> Result<TypeId, FactQueryError> {
    binding_context
        .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
        .map(|coherence| coherence.value().subject())
        .map_err(binding_query_error)
}

#[cfg(test)]
mod tests {
    use bray_symbols::{
        ImplementationSymbolId, InherentImplementationSymbolId, SelfTypeContext, SemanticValueStore, SymbolId, TypeData,
    };

    use super::substitute_contextual_self;

    #[test]
    fn codegen_contextual_self_substitution_reaches_nested_type_forms() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let implementation =
            ImplementationSymbolId::Inherent(InherentImplementationSymbolId::from_symbol_id(SymbolId::new(1)));

        let context = SelfTypeContext::Implementation(implementation);

        let contextual = values
            .intern_type(TypeData::ContextualSelf(context))
            .unwrap_or_else(|error| panic!("test contextual type must intern: {error:?}"));

        let nested = values
            .intern_type(TypeData::Nullable(contextual))
            .unwrap_or_else(|error| panic!("test nested type must intern: {error:?}"));

        let replacement = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test replacement type must intern: {error:?}"));

        let substituted = substitute_contextual_self(&values, nested, Some((context, replacement)))
            .unwrap_or_else(|error| panic!("test contextual type must substitute: {error:?}"));

        let data = values.type_data(substituted);

        assert_eq!(data, &TypeData::Nullable(replacement));
    }
}
