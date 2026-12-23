use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableSignatureQuery, ExternalDeclarationIdentity,
    ExternalSymbolKeyData, GenericArgument, GenericOwnerId, GenericSubstitutionData, GenericSubstitutionId,
    ImplementationCoherenceQuery, ImplementationInstanceId, ImplementationRequirementKey, ImplementationSymbolId,
    SymbolKeyData, SymbolQueryRequest, TraitApplicationData, TraitCallableFulfillmentSymbolId,
    TraitCallableMemberSymbolId, TraitSymbolId, TraitTypeFulfillmentSymbolId, TraitTypeFulfillmentValueQuery,
    TraitTypeMemberSymbolId, TypeData, TypeId,
};

use super::super::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

#[derive(Clone, Copy)]
pub(in crate::compilation) struct ImplementationFulfillments<'symbols> {
    pub(in crate::compilation) callables: &'symbols [TraitCallableFulfillmentSymbolId],
    pub(in crate::compilation) types: &'symbols [TraitTypeFulfillmentSymbolId],
    pub(in crate::compilation) constants: &'symbols [bray_symbols::TraitConstantFulfillmentSymbolId],
    pub(in crate::compilation) predicates: &'symbols [bray_symbols::TraitPredicateFulfillmentSymbolId],
}

pub(in crate::compilation) enum TypeValuedMemberResolution {
    Resolved(TypeId),
    Invalid,
    Deferred,
}

pub(in crate::compilation) fn implementation_requirement(
    values: &bray_symbols::SemanticValueStore,
    subject: TypeId,
    definition: TraitSymbolId,
    parameters: impl IntoIterator<Item = bray_symbols::GenericParameterSymbolId>,
    arguments: impl IntoIterator<Item = GenericArgument>,
) -> Result<bray_symbols::ImplementationRequirementKey, FactQueryError> {
    let symbol = definition.into();

    let owner = GenericOwnerId::try_new(symbol).ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(symbol),
            crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                expected: crate::compilation::SemanticSymbolCategory::GenericOwner,
                actual: symbol.kind(),
            },
        )
    })?;

    let substitution = GenericSubstitutionData::try_new(owner, parameters, arguments)
        .map_err(|cause| crate::compilation::SemanticQueryFailure::GenericSubstitution { owner: Some(owner), cause })?;

    let substitution = values
        .intern_generic_substitution(substitution)
        .map_err(FactQueryError::SemanticValueStore)?;

    let application = values
        .intern_trait_application(TraitApplicationData::new(definition, substitution))
        .map_err(FactQueryError::SemanticValueStore)?;

    Ok(bray_symbols::ImplementationRequirementKey::new(subject, application))
}

pub(in crate::compilation) fn matching_implementation_witness(
    context: &CompilationBindingContext<'_>,
    requirement: ImplementationRequirementKey,
    witnesses: &[ImplementationInstanceId],
) -> Result<Option<ImplementationInstanceId>, FactQueryError> {
    for witness in witnesses.iter().copied() {
        if implementation_instance_requirement(context, witness)? == requirement {
            return Ok(Some(witness));
        }
    }

    Ok(None)
}

pub(in crate::compilation) fn implementation_instance_requirement(
    binding_context: &CompilationBindingContext<'_>,
    instance: ImplementationInstanceId,
) -> Result<ImplementationRequirementKey, FactQueryError> {
    let values = binding_context.semantic_values();

    let instance = values.implementation_instance_data(instance);

    let coherence = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(instance.definition()))
        .map_err(binding_query_error)?;

    let application = coherence.value().trait_application().ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(instance.definition().into_any()),
            crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::TraitApplication),
        )
    })?;

    let subject = values
        .substitute_type(coherence.value().subject(), instance.substitution())
        .map_err(FactQueryError::SemanticValueStore)?;

    let application = values
        .substitute_trait_application(application, instance.substitution())
        .map_err(FactQueryError::SemanticValueStore)?;

    Ok(ImplementationRequirementKey::new(subject, application))
}

pub(in crate::compilation) fn selected_type_valued_member(
    binding_context: &CompilationBindingContext<'_>,
    substitution: bray_symbols::GenericSubstitutionId,
    fulfillments: &[TraitTypeFulfillmentSymbolId],
    member: TraitTypeMemberSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<TypeValuedMemberResolution, FactQueryError> {
    let Some(fulfillment) = selected_type_fulfillment(binding_context, fulfillments, member)? else {
        return Ok(TypeValuedMemberResolution::Invalid);
    };

    let ty = match fulfilled_type(binding_context, fulfillment, diagnostics)? {
        TypeValuedMemberResolution::Resolved(ty) => ty,
        unresolved => return Ok(unresolved),
    };

    let values = binding_context.semantic_values();

    if binding_context
        .compilation()
        .type_member_names_itself(binding_context, fulfillment, ty)?
    {
        return values
            .intern_type(TypeData::Error)
            .map(TypeValuedMemberResolution::Resolved)
            .map_err(FactQueryError::SemanticValueStore);
    }

    values
        .substitute_type(ty, substitution)
        .map(TypeValuedMemberResolution::Resolved)
        .map_err(FactQueryError::SemanticValueStore)
}

/// Returns the declaration in an implementation that gives a type member of the trait its type.
pub(in crate::compilation) fn selected_type_fulfillment(
    binding_context: &CompilationBindingContext<'_>,
    fulfillments: &[TraitTypeFulfillmentSymbolId],
    member: TraitTypeMemberSymbolId,
) -> Result<Option<TraitTypeFulfillmentSymbolId>, FactQueryError> {
    let expected_name = fulfillment_name(binding_context, member.into())?.ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(member.into()),
            crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::MemberName),
        )
    })?;

    matching_fulfillment(binding_context, fulfillments, expected_name)
}

/// Returns the type that an implementation writes for a type member, with its generic parameters still open.
pub(in crate::compilation) fn fulfilled_type(
    binding_context: &CompilationBindingContext<'_>,
    fulfillment: TraitTypeFulfillmentSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<TypeValuedMemberResolution, FactQueryError> {
    let result = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<TraitTypeFulfillmentValueQuery>::new(fulfillment))
        .map_err(binding_query_error)?;

    *diagnostics = diagnostics.merged(result.diagnostics());

    if result.diagnostics().has_errors() {
        return Ok(TypeValuedMemberResolution::Invalid);
    }

    let checked = binding_context.compilation().checked_constant_terms(result.value())?;

    *diagnostics = diagnostics.merged(checked.diagnostics());

    Ok(bray_checker::resolve_type_expression_template(
        binding_context.semantic_values(),
        result.value(),
        checked.value(),
    )
    .map_or(TypeValuedMemberResolution::Deferred, TypeValuedMemberResolution::Resolved))
}

pub(in crate::compilation) fn implementation_fulfillments<'binding_context>(
    binding_context: &'binding_context CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
) -> Result<ImplementationFulfillments<'binding_context>, FactQueryError> {
    let source = match implementation {
        ImplementationSymbolId::Inherent(id) => {
            binding_context
                .symbols()
                .inherent_implementation(id)
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                })
        }
        ImplementationSymbolId::UnnamedTrait(id) => {
            binding_context
                .symbols()
                .unnamed_trait_implementation(id)
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                })
        }
        ImplementationSymbolId::NamedTrait(id) => {
            binding_context
                .symbols()
                .named_trait_implementation(id)
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                })
        }
    };

    if let Some(fulfillments) = source {
        return Ok(fulfillments);
    }

    let imported = binding_context.imported_symbols().map_err(binding_query_error)?;

    let imported =
        match implementation {
            ImplementationSymbolId::Inherent(id) => imported
                .and_then(|symbols| symbols.inherent_implementation(id))
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                }),
            ImplementationSymbolId::UnnamedTrait(id) => imported
                .and_then(|symbols| symbols.unnamed_trait_implementation(id))
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                }),
            ImplementationSymbolId::NamedTrait(id) => imported
                .and_then(|symbols| symbols.named_trait_implementation(id))
                .map(|symbol| ImplementationFulfillments {
                    callables: symbol.callable_fulfillments(),
                    types: symbol.type_fulfillments(),
                    constants: symbol.constant_fulfillments(),
                    predicates: symbol.predicate_fulfillments(),
                }),
        };

    imported.ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(implementation.into_any()),
            crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Implementation),
        )
        .into()
    })
}

pub(in crate::compilation) fn selected_callable(
    binding_context: &CompilationBindingContext<'_>,
    fulfillments: &[TraitCallableFulfillmentSymbolId],
    member: TraitCallableMemberSymbolId,
) -> Result<Option<TraitCallableFulfillmentSymbolId>, FactQueryError> {
    let name =
        fulfillment_name(binding_context, member.into())?.expect("checked trait callable member retains its name");

    matching_fulfillment(binding_context, fulfillments, name)
}

/// Returns the predicate that an implementation has for a predicate of its trait.
pub(in crate::compilation) fn selected_predicate(
    binding_context: &CompilationBindingContext<'_>,
    fulfillments: &[bray_symbols::TraitPredicateFulfillmentSymbolId],
    member: bray_symbols::TraitPredicateMemberSymbolId,
) -> Result<Option<bray_symbols::TraitPredicateFulfillmentSymbolId>, FactQueryError> {
    let name = fulfillment_name(binding_context, member.into())?.expect("a trait's predicate has a name");

    matching_fulfillment(binding_context, fulfillments, name)
}

/// Returns the trait member that an implementation's callable fulfills, or `None` when the implementation is invalid.
pub(in crate::compilation) fn fulfilled_callable(
    binding_context: &CompilationBindingContext<'_>,
    fulfillment: TraitCallableFulfillmentSymbolId,
) -> Result<Option<TraitCallableMemberSymbolId>, FactQueryError> {
    let implementation = binding_context
        .containing_symbol(fulfillment.into())
        .map_err(binding_query_error)?
        .and_then(ImplementationSymbolId::try_from_any)
        .expect("a fulfillment belongs to an implementation");

    let coherence = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
        .map_err(binding_query_error)?;

    let Some(application) = coherence.value().trait_application() else {
        return Ok(None);
    };

    let definition = binding_context
        .semantic_values()
        .trait_application_data(application)
        .definition();

    let members = match binding_context.symbols().trait_symbol(definition) {
        Some(symbol) => symbol.callable_members(),
        None => binding_context
            .imported_symbols()
            .map_err(binding_query_error)?
            .and_then(|symbols| symbols.trait_symbol(definition))
            .expect("an applied trait has a declaration")
            .callable_members(),
    };

    // A member without a name is a syntax error already.
    let Some(name) = fulfillment_name(binding_context, fulfillment.into())? else {
        return Ok(None);
    };

    matching_fulfillment(binding_context, members, name)
}

fn matching_fulfillment<T: Copy + Into<AnySymbolId>>(
    binding_context: &CompilationBindingContext<'_>,
    fulfillments: &[T],
    expected_name: &str,
) -> Result<Option<T>, FactQueryError> {
    let mut selected = None;

    for fulfillment in fulfillments.iter().copied() {
        if fulfillment_name(binding_context, fulfillment.into())? != Some(expected_name) {
            continue;
        }

        if selected.is_some() {
            return Ok(None);
        }

        selected = Some(fulfillment);
    }

    Ok(selected)
}

#[derive(Clone, Copy)]
pub(in crate::compilation) struct ImplementationCallableInstance {
    instance: CallableInstanceData,
    uses_trait_default: bool,
}

impl ImplementationCallableInstance {
    pub(in crate::compilation) const fn new(instance: CallableInstanceData, uses_trait_default: bool) -> Self {
        Self { instance, uses_trait_default }
    }

    pub(in crate::compilation) const fn instance(self) -> CallableInstanceData {
        self.instance
    }

    pub(in crate::compilation) const fn uses_trait_default(self) -> bool {
        self.uses_trait_default
    }
}

pub(in crate::compilation) fn implementation_callable_instance(
    binding_context: &CompilationBindingContext<'_>,
    fulfillments: &[TraitCallableFulfillmentSymbolId],
    member: TraitCallableMemberSymbolId,
    trait_substitution: bray_symbols::GenericSubstitutionId,
    implementation_substitution: bray_symbols::GenericSubstitutionId,
) -> Result<Option<ImplementationCallableInstance>, FactQueryError> {
    let values = binding_context.semantic_values();

    match selected_callable(binding_context, fulfillments, member)? {
        Some(fulfillment) => {
            callable_instance(values, fulfillment.into(), [trait_substitution, implementation_substitution])
                .map(|instance| Some(ImplementationCallableInstance::new(instance, false)))
        }
        None => {
            let signature = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(member.into()))
                .map_err(binding_query_error)?;

            if !signature.value().has_body() {
                return Ok(None);
            }

            callable_instance(values, member.into(), [trait_substitution])
                .map(|instance| Some(ImplementationCallableInstance::new(instance, true)))
        }
    }
}

/// Transfers a trait member's inferred arguments to the selected implementation's parameters.
pub(in crate::compilation) fn instantiate_implementation_member(
    binding_context: &CompilationBindingContext<'_>,
    selected: CallableInstanceData,
    member: CallableInstanceData,
) -> Result<CallableInstanceData, FactQueryError> {
    let definition = selected.definition();

    let substitution = instantiate_fulfillment(
        binding_context,
        (definition.symbol(), selected.substitution()),
        member.substitution(),
    )?;

    Ok(CallableInstanceData::new(definition, substitution))
}

/// Returns the arguments of an implementation's member `selected` for a use of the trait's member with
/// `member_substitution`: those of the implementation, with the use's arguments for the generic parameters of the
/// member itself.
pub(in crate::compilation) fn instantiate_fulfillment(
    binding_context: &CompilationBindingContext<'_>,
    (selected, substitution): (AnySymbolId, GenericSubstitutionId),
    member_substitution: GenericSubstitutionId,
) -> Result<GenericSubstitutionId, FactQueryError> {
    let values = binding_context.semantic_values();
    let member_substitution = values.generic_substitution_data(member_substitution);
    let selected_substitution = values.generic_substitution_data(substitution);

    let member_parameters = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::GenericDeclarationTemplateQuery>::new(
            member_substitution.owner(),
        ))
        .map_err(binding_query_error)?;

    let selected_parameters = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::GenericDeclarationTemplateQuery>::new(
            selected_substitution.owner(),
        ))
        .map_err(binding_query_error)?;

    let arguments = member_parameters
        .value()
        .parameters()
        .iter()
        .map(|parameter| match member_substitution.argument_for(*parameter) {
            Some(argument) => Ok(argument),
            None => values
                .intern_generic_parameter_argument(*parameter)
                .map_err(FactQueryError::SemanticValueStore),
        })
        .collect::<Result<Vec<_>, _>>()?;

    let own = GenericSubstitutionData::try_new(
        selected_substitution.owner(),
        selected_parameters.value().parameters().iter().copied(),
        arguments,
    )
    .map_err(|cause| crate::compilation::SemanticQueryFailure::GenericSubstitution {
        owner: Some(selected_substitution.owner()),
        cause,
    })?;

    let own = values
        .intern_generic_substitution(own)
        .map_err(FactQueryError::SemanticValueStore)?;

    super::super::substitution::substitution_for_owner(values, selected, [substitution, own])
}

pub(in crate::compilation) fn callable_instance(
    values: &bray_symbols::SemanticValueStore,
    callable: AnySymbolId,
    substitutions: impl IntoIterator<Item = bray_symbols::GenericSubstitutionId>,
) -> Result<CallableInstanceData, FactQueryError> {
    let definition = CallableDefinitionId::try_new(callable).ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(callable),
            crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                expected: crate::compilation::SemanticSymbolCategory::Callable,
                actual: callable.kind(),
            },
        )
    })?;

    let substitution = super::super::substitution::substitution_for_owner(values, callable, substitutions)?;

    Ok(CallableInstanceData::new(definition, substitution))
}

/// Returns an implementation for its own generic parameters.
pub(in crate::compilation) fn own_implementation_instance(
    context: &CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
) -> Result<ImplementationInstanceId, FactQueryError> {
    let values = context.semantic_values();
    let symbol = implementation.into_any();
    let owner = bray_symbols::GenericOwnerId::try_new(symbol).expect("an implementation can have generic parameters");
    let parameters = crate::compilation::binder::visible_generic_parameters(context.symbols(), symbol);
    let substitution = crate::compilation::substitution::identity_substitution(values, owner, &parameters)?;

    values
        .intern_implementation_instance(bray_symbols::ImplementationInstanceData::new(implementation, substitution))
        .map_err(FactQueryError::SemanticValueStore)
}

pub(in crate::compilation) fn implementation_constant_instance(
    context: &CompilationBindingContext<'_>,
    fulfillments: &[bray_symbols::TraitConstantFulfillmentSymbolId],
    member: bray_symbols::TraitConstantMemberSymbolId,
    trait_substitution: bray_symbols::GenericSubstitutionId,
    witness: ImplementationInstanceId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<bray_symbols::ConstantInstanceKey>, FactQueryError> {
    let name = fulfillment_name(context, member.into())?.expect("trait constant member retains its declared name");

    let selected = matching_fulfillment(context, fulfillments, name)?;
    let values = context.semantic_values();
    let implementation = values.implementation_instance_data(witness);

    let (definition, substitutions) = match selected {
        Some(selected) => (
            bray_symbols::AnyConstantDefinitionId::TraitFulfillment(selected),
            vec![trait_substitution, implementation.substitution()],
        ),
        None => {
            let default = context
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::TraitConstantMemberDefinitionQuery>::new(
                    member,
                ))
                .map_err(binding_query_error)?;

            *diagnostics = diagnostics.merged(default.diagnostics());

            if !matches!(default.value(), bray_symbols::ConstantDefinitionState::Defined(_)) {
                return Ok(None);
            }

            (
                bray_symbols::AnyConstantDefinitionId::TraitMember(member),
                vec![trait_substitution],
            )
        }
    };

    let substitution =
        crate::compilation::substitution::substitution_for_owner(values, definition.into_any(), substitutions)?;

    Ok(Some(bray_symbols::ConstantInstanceKey::new(
        definition,
        substitution,
        Some(witness),
    )))
}

fn fulfillment_name<'binding_context>(
    binding_context: &'binding_context CompilationBindingContext<'_>,
    fulfillment: AnySymbolId,
) -> Result<Option<&'binding_context str>, FactQueryError> {
    if let Some(name) = binding_context.symbols().member_name(fulfillment) {
        return Ok(Some(name.as_str()));
    }

    let Some(key) = binding_context.symbol_key(fulfillment).map_err(binding_query_error)? else {
        return Ok(None);
    };

    let SymbolKeyData::External(key) = key.data() else {
        return Ok(None);
    };

    let ExternalSymbolKeyData::Declaration {
        identity: ExternalDeclarationIdentity::Name(name), ..
    } = key.data()
    else {
        return Ok(None);
    };

    Ok(Some(name.as_str()))
}

/// Whether `callable` declares the result `T` where the trait member it stands for returns `T?`. The callable is a
/// trait implementation member or a member that a refinement restates.
///
/// Such a callable returns the trait member's `T?` at runtime, so calls through the trait member and through the
/// implementation share one function. Its body produces the present state, and a call that expects `T` reads it.
pub(in crate::compilation) fn presents_optional_trait_result(
    binding_context: &CompilationBindingContext<'_>,
    callable: bray_symbols::CallableSymbolId,
) -> Result<bool, FactQueryError> {
    let member = match callable {
        bray_symbols::CallableSymbolId::TraitFulfillment(fulfillment) => {
            match fulfilled_callable(binding_context, fulfillment)? {
                Some(member) => member,
                None => return Ok(false),
            }
        }
        bray_symbols::CallableSymbolId::TraitMember(member) => {
            let refined = crate::compilation::trait_refinement::refined_trait_member(binding_context, member)?;

            if refined == member {
                return Ok(false);
            }

            refined
        }
        _ => return Ok(false),
    };

    let result = |callable: bray_symbols::CallableSymbolId| {
        binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map(|signature| signature.value().result().clone())
            .map_err(binding_query_error)
    };

    let values = binding_context.semantic_values();

    Ok(is_nullable_template(values, &result(member.into())?) && !is_nullable_template(values, &result(callable)?))
}

/// Whether a declared type is `T?` for some `T`.
pub(in crate::compilation) fn is_nullable_template(
    values: &bray_symbols::SemanticValueStore,
    ty: &bray_symbols::TypeExpressionTemplate,
) -> bool {
    match ty {
        bray_symbols::TypeExpressionTemplate::Nullable(_) => true,
        bray_symbols::TypeExpressionTemplate::Resolved(ty) => {
            matches!(values.type_data(*ty), bray_symbols::TypeData::Nullable(_))
        }
        _ => false,
    }
}
