use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_checker::{execution_condition_follows, execution_condition_from_type_term};
use bray_symbols::{
    CallableContractClause, CallableContractClauseKind, CallablePredicateContractsQuery, CallableSignatureQuery,
    CallableSymbolId, ConstantProjection, ConstantProjectionKind, ConstantTermData, ConstantTermId, GenericArgument,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData,
    GenericSubstitutionId, ImplementationCoherenceQuery, ImplementationInstanceId, ImplementationSymbolId,
    MemberLookupResult, PredicateSemanticSummary, SelfTypeContext, SemanticValue, SymbolIds, SymbolOrdinal,
    SymbolQueryRequest, TraitApplicationData, TypeData, TypeId,
};

use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, binder_error, is_guarded_postcondition,
};
use crate::compilation::implementation::presents_optional_trait_result;
use crate::compilation::trait_refinement::restated_from;

/// The trait member that an implementation member fulfills, and what turns the trait member's view of its contract
/// into the implementation member's: the implementation's `Self`, the trait's arguments and the member's own generic
/// parameters stand where the trait member's were. Inputs keep their positions, and the result stands for the value
/// where only one of the two returns `T?`.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) struct FulfilledMember {
    pub(in crate::compilation) requirement: CallableSymbolId,
    trait_self: SelfTypeContext,
    own_self: TypeId,
    application: GenericSubstitutionId,
    member: Option<GenericSubstitutionId>,
    /// The trait member's result, and what it is in terms of the declaration's when only one of them returns `T?`.
    result: Option<(ConstantTermId, ConstantTermId)>,
}

impl FulfilledMember {
    /// Finds the trait member that `fulfillment` fulfills. A member that fulfills none, or whose generic parameters
    /// don't line up with the trait member's, has none. Conformance reports such a member.
    pub(in crate::compilation) fn of(
        context: &CompilationBindingContext<'_>,
        fulfillment: CallableSymbolId,
    ) -> BindingQueryResult<Option<Self>> {
        if !matches!(fulfillment, CallableSymbolId::TraitFulfillment(_)) {
            return Ok(None);
        }

        let Some(implementation) = context
            .containing_symbol(fulfillment.into_any())?
            .and_then(ImplementationSymbolId::try_from_any)
        else {
            return Ok(None);
        };

        let coherence =
            context.resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))?;

        let Some(application) = coherence.value().trait_application() else {
            return Ok(None);
        };

        let values = context.semantic_values();
        let application = values.trait_application_data(application);

        let name = match context.symbols().member_name(fulfillment.into_any()) {
            Some(name) => Some(name),
            None => context
                .imported_symbols()?
                .and_then(|symbols| symbols.member_name(fulfillment.into_any())),
        };

        // A member without a name is a syntax error already.
        let Some(name) = name else {
            return Ok(None);
        };

        let MemberLookupResult::Found(requirement) =
            context.lookup_member(application.definition().into(), name.as_str())?
        else {
            return Ok(None);
        };

        let Some(requirement) = CallableSymbolId::try_from_any(requirement) else {
            return Ok(None);
        };

        let own_self =
            SelfTypeContext::try_new(implementation.into_any()).expect("an implementation gives its members a `Self`");

        let own_self = values
            .intern_type(TypeData::ContextualSelf(own_self))
            .map_err(BindingQueryError::SemanticValue)?;

        Self::of_application(context, requirement, fulfillment, (own_self, application))
    }

    /// Finds the trait member whose contract clauses `declaration` takes on: what an implementation member fulfills, or
    /// what a member of a trait refinement restates.
    pub(in crate::compilation) fn inherited_by(
        context: &CompilationBindingContext<'_>,
        declaration: CallableSymbolId,
    ) -> BindingQueryResult<Option<Self>> {
        match declaration {
            CallableSymbolId::TraitMember(member) => restated_from(context, member),
            _ => Self::of(context, declaration),
        }
    }

    /// Relates a member of a trait to the declaration that stands for it where a type meets an application of the trait.
    pub(in crate::compilation) fn of_application(
        context: &CompilationBindingContext<'_>,
        requirement: CallableSymbolId,
        fulfillment: CallableSymbolId,
        (own_self, application): (TypeId, &TraitApplicationData),
    ) -> BindingQueryResult<Option<Self>> {
        let Some(related) = Self::of_inputs(context, requirement, fulfillment, (own_self, application))? else {
            return Ok(None);
        };

        let result = result_substitution(context, requirement, fulfillment)?;

        Ok(Some(Self { result, ..related }))
    }

    /// Relates a member of a trait to the declaration that stands for it, for what speaks only of the inputs. This doesn't
    /// need the declaration's signature.
    pub(in crate::compilation) fn of_inputs(
        context: &CompilationBindingContext<'_>,
        requirement: CallableSymbolId,
        fulfillment: CallableSymbolId,
        (own_self, application): (TypeId, &TraitApplicationData),
    ) -> BindingQueryResult<Option<Self>> {
        let Some(member) = member_substitution(context, requirement, fulfillment)? else {
            return Ok(None);
        };

        Ok(Some(Self {
            requirement,
            trait_self: SelfTypeContext::Trait(application.definition()),
            own_self,
            application: application.substitution(),
            member,
            result: None,
        }))
    }

    /// Relates a declaration of an implementation to one instance of the implementation: the arguments and the type of
    /// the instance stand where the implementation's generic parameters and its `Self` were.
    pub(in crate::compilation) fn of_instance(
        context: &CompilationBindingContext<'_>,
        declaration: CallableSymbolId,
        instance: ImplementationInstanceId,
        subject: TypeId,
    ) -> Self {
        let instance = context.semantic_values().implementation_instance_data(instance);

        Self {
            requirement: declaration,
            trait_self: SelfTypeContext::Implementation(instance.definition()),
            own_self: subject,
            application: instance.substitution(),
            member: None,
            result: None,
        }
    }

    /// Returns the generic arguments that stand where the parameters around the member were.
    pub(in crate::compilation) const fn arguments(&self) -> GenericSubstitutionId {
        self.application
    }

    /// Returns the trait member.
    pub(in crate::compilation) const fn requirement(&self) -> CallableSymbolId {
        self.requirement
    }

    /// Writes a part of the trait member's contract for the implementation member.
    pub(in crate::compilation) fn apply<T: SemanticValue<SymbolIds, Mapped<SymbolIds> = T>>(
        &self,
        context: &CompilationBindingContext<'_>,
        value: &T,
    ) -> BindingQueryResult<T> {
        let values = context.semantic_values();

        let value = values
            .substitute_value(value, self.application)
            .and_then(|value| values.substitute_contextual_self_in_value(&value, self.trait_self, self.own_self))
            .map_err(BindingQueryError::SemanticValue)?;

        let value = match self.member {
            Some(member) => values
                .substitute_value(&value, member)
                .map_err(BindingQueryError::SemanticValue)?,
            None => value,
        };

        match self.result {
            Some((required, provided)) => values
                .replace_callable_argument(&value, required, provided)
                .map_err(BindingQueryError::SemanticValue),
            None => Ok(value),
        }
    }
}

/// Returns the contract clauses that a declaration takes on from the trait member that it fulfills or restates, written
/// for the declaration and numbered as in the trait member. A trait member whose contract has errors gives none: they are
/// reported at the trait member. An implementation member states the postconditions of a `when(...)` group itself, and a
/// restated member all of its postconditions, so those aren't among them.
pub(in crate::compilation) fn inherited_contract_clauses(
    context: &CompilationBindingContext<'_>,
    declaration: CallableSymbolId,
) -> BindingQueryResult<Vec<CallableContractClause>> {
    let Some(fulfilled) = FulfilledMember::inherited_by(context, declaration)? else {
        return Ok(Vec::new());
    };

    let required = context.resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(
        fulfilled.requirement,
    ))?;

    if required.diagnostics().has_errors() || !has_inputs_of(context, declaration, fulfilled.requirement)? {
        return Ok(Vec::new());
    }

    let states_postconditions = matches!(declaration, CallableSymbolId::TraitMember(_));

    required
        .value()
        .iter()
        .filter(|clause| !states_postconditions || clause.kind() == CallableContractClauseKind::Requires)
        .map(|clause| (clause, clause.predicate().expect("a predicate contract holds predicates")))
        .filter(|(_, predicate)| {
            !predicate
                .condition()
                .is_some_and(|condition| is_guarded_postcondition(context.semantic_values(), condition))
        })
        .map(|(clause, predicate)| {
            Ok(CallableContractClause::new(
                clause.ordinal(),
                clause.kind(),
                fulfilled.apply(context, &predicate)?,
            ))
        })
        .collect()
}

/// Returns what an implementation member asserts of its inputs beyond the requirements of the trait member that it
/// fulfills. A caller that goes through the trait doesn't know these conditions, so the member checks them itself.
pub(in crate::compilation) fn entry_checked_requirements(
    context: &CompilationBindingContext<'_>,
    member: CallableSymbolId,
) -> BindingQueryResult<Vec<(SymbolOrdinal, PredicateSemanticSummary)>> {
    if !matches!(member, CallableSymbolId::TraitFulfillment(_)) {
        return Ok(Vec::new());
    }

    let required = |clauses: &[CallableContractClause]| {
        clauses
            .iter()
            .filter(|clause| clause.kind() == CallableContractClauseKind::Requires)
            .filter_map(|clause| Some((clause.ordinal(), clause.predicate()?)))
            .collect::<Vec<_>>()
    };

    let declared = context.resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(member))?;

    let mut asserted = required(declared.value());

    asserted.retain(|(_, predicate)| predicate.requires_runtime_check());

    if asserted.is_empty() {
        return Ok(asserted);
    }

    let signature = context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(member))?;
    let signature = signature.value();
    let inputs = usize::from(signature.receiver().is_some()) + signature.parameters().len();

    let decoded = |predicate: &PredicateSemanticSummary| {
        predicate
            .condition()
            .map(|condition| execution_condition_from_type_term(context.semantic_values(), condition, inputs))
            .transpose()
            .map_err(BindingQueryError::SemanticValue)
    };

    let mut established = Vec::new();

    for (_, predicate) in required(&inherited_contract_clauses(context, member)?) {
        established.extend(decoded(&predicate)?);
    }

    let mut checked = Vec::with_capacity(asserted.len());

    for (ordinal, predicate) in asserted {
        let is_established =
            decoded(&predicate)?.is_some_and(|condition| execution_condition_follows(&condition, &established));

        if !is_established {
            checked.push((ordinal, predicate));
        }
    }

    Ok(checked)
}

/// Whether a declaration has the inputs that the conditions of a trait member can name. Conformance reports one that has
/// not.
fn has_inputs_of(
    context: &CompilationBindingContext<'_>,
    declaration: CallableSymbolId,
    requirement: CallableSymbolId,
) -> BindingQueryResult<bool> {
    let signature =
        |callable| context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable));

    let (declared, required) = (signature(declaration)?, signature(requirement)?);

    let (declared, required) = (declared.value(), required.value());

    Ok(declared.receiver().is_some() == required.receiver().is_some()
        && declared.parameters().len() >= required.parameters().len())
}

/// Returns the result of a member of a trait or a refinement, and what it is in terms of the result of the declaration
/// that stands for the member. There is nothing to replace when both of them return the same type.
fn result_substitution(
    context: &CompilationBindingContext<'_>,
    requirement: CallableSymbolId,
    fulfillment: CallableSymbolId,
) -> BindingQueryResult<Option<(ConstantTermId, ConstantTermId)>> {
    let values = context.semantic_values();
    let presents = |callable| presents_optional_trait_result(context, callable).map_err(binder_error);

    let (required, provided) = (presents(requirement)?, presents(fulfillment)?);

    if required == provided {
        return Ok(None);
    }

    let signature = context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(requirement))?;

    // The result follows the receiver and the parameters.
    let inputs = usize::from(signature.value().receiver().is_some()) + signature.value().parameters().len();
    let result = SymbolOrdinal::new(u32::try_from(inputs).expect("a callable has fewer than 2^32 inputs"));
    let intern = |term| values.intern_constant_term(term).map_err(BindingQueryError::SemanticValue);
    let result = intern(ConstantTermData::CallableArgument(result))?;

    let stands_for = if provided {
        ConstantTermData::NullablePresent(result)
    } else {
        ConstantTermData::Projection(ConstantProjection::new(result, ConstantProjectionKind::NullableValue))
    };

    Ok(Some((result, intern(stands_for)?)))
}

/// Returns what puts the implementation member's generic parameters in place of the trait member's, or `None` when they
/// don't line up. `Some(None)` means that neither has any.
fn member_substitution(
    context: &CompilationBindingContext<'_>,
    requirement: CallableSymbolId,
    fulfillment: CallableSymbolId,
) -> BindingQueryResult<Option<Option<GenericSubstitutionId>>> {
    let values = context.semantic_values();

    let (Some(requirement), Some(fulfillment)) = (
        GenericOwnerId::try_new(requirement.into_any()),
        GenericOwnerId::try_new(fulfillment.into_any()),
    ) else {
        return Ok(Some(None));
    };

    let required =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(requirement))?;

    let provided =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(fulfillment))?;

    let (required, provided) = (required.value().parameters(), provided.value().parameters());

    if required.is_empty() && provided.is_empty() {
        return Ok(Some(None));
    }

    if required.len() != provided.len() {
        return Ok(None);
    }

    let mut arguments = Vec::with_capacity(provided.len());

    for (required, provided) in required.iter().zip(provided) {
        arguments.push(match (required, provided) {
            (GenericParameterSymbolId::Type(_), GenericParameterSymbolId::Type(provided)) => GenericArgument::Type(
                values
                    .intern_type(TypeData::TypeParameter(*provided))
                    .map_err(BindingQueryError::SemanticValue)?,
            ),
            (GenericParameterSymbolId::Const(_), GenericParameterSymbolId::Const(provided)) => {
                GenericArgument::Constant(
                    values
                        .intern_constant_term(ConstantTermData::Parameter(*provided))
                        .map_err(BindingQueryError::SemanticValue)?,
                )
            }
            _ => return Ok(None),
        });
    }

    let substitution = GenericSubstitutionData::try_new(requirement, required.iter().copied(), arguments)
        .expect("parameters of matching kinds make a valid substitution");

    values
        .intern_generic_substitution(substitution)
        .map(|substitution| Some(Some(substitution)))
        .map_err(BindingQueryError::SemanticValue)
}
