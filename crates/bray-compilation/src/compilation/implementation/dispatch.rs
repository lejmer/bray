use bray_binder::BindingQueryContext;

use bray_symbols::{ExactSymbolId, ImplementationRequirementKey};

use super::fulfillment::{implementation_callable_instance, implementation_fulfillments};
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::checker::checker_query_error;
use crate::compilation::trait_refinement::{applied_refined_trait_application, refined_trait_member};
use crate::fact::FactQueryError;

type CheckerQueryResult<T> = bray_checker::CheckerQueryResult<T, FactQueryError>;

pub(in crate::compilation) fn witness_callable(
    binding_context: &CompilationBindingContext<'_>,
    callable: bray_symbols::CallableInstanceId,
    requirement: ImplementationRequirementKey,
    witness: bray_symbols::ImplementationInstanceId,
) -> CheckerQueryResult<
    Option<(
        bray_symbols::CallableInstanceData,
        bray_symbols::SelfTypeContext,
        bray_symbols::ImplementationInstanceId,
    )>,
> {
    let values = binding_context.semantic_values();

    let instance = values.implementation_instance_data(witness);

    let abstract_callable = values.callable_instance_data(callable);

    // The implementation of the refined application provides the members that a refinement restates.
    let application = applied_refined_trait_application(binding_context, requirement.trait_application())
        .map_err(binding_query_error)
        .map_err(checker_query_error)?
        .unwrap_or(requirement.trait_application());

    let member = bray_symbols::TraitCallableMemberSymbolId::try_from_any(
        abstract_callable.definition().symbol(),
    ).unwrap_or_else(|| panic!("witness_callable requires retained checked input: bray_symbols::TraitCallableMemberSymbolId::try_from_any( abstract_callable.definition().symbol(), ), callable: {callable:?}"));

    let member = refined_trait_member(binding_context, member).map_err(checker_query_error)?;

    let fulfillments =
        implementation_fulfillments(binding_context, instance.definition()).map_err(checker_query_error)?;

    let application = values.trait_application_data(application);

    let selected = implementation_callable_instance(
        binding_context,
        fulfillments.callables,
        member,
        application.substitution(),
        instance.substitution(),
    )
    .map_err(checker_query_error)?;

    selected
        .map(|selected| {
            let context = if selected.uses_trait_default() {
                bray_symbols::SelfTypeContext::Trait(application.definition())
            } else {
                bray_symbols::SelfTypeContext::Implementation(instance.definition())
            };

            super::fulfillment::instantiate_implementation_member(
                binding_context,
                selected.instance(),
                *abstract_callable,
            )
            .map(|instance| (instance, context, witness))
            .map_err(checker_query_error)
        })
        .transpose()
}
