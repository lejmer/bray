//! Predicates that a trait declares: what a name stands for inside the trait and its implementations, and which
//! declaration says what one means for a type.

use std::collections::BTreeSet;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::TypeNormalizer;
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, ConstantTermData, ConstantTermId, GenericOwnerId, ImplementationCoherenceQuery,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSymbolId, MemberLookupResult,
    PredicateDefinitionState, PredicateDefinitionSymbolId, PredicateDomain, PredicateInstanceData,
    PredicateSignatureTemplateQuery, SelfTypeContext, SemanticReference, SemanticValue, SemanticValueStore,
    SemanticValueStoreError, SymbolQueryRequest, TraitApplicationData, TraitPredicateMemberSymbolId, TraitSymbolId,
    TypeData, TypeId,
};

use super::Compilation;
use super::binder::{BindingQueryResult, CompilationBindingContext, visible_generic_parameters};
use super::implementation::{implementation_fulfillments, instantiate_fulfillment, selected_predicate};
use super::substitution::{identity_substitution, substitution_for_owner};
use super::trait_refinement::refined_trait_application;
use crate::fact::{CancellationToken, FactQueryError};

/// Returns the type and the trait that the members of a trait are named on inside the trait: its `Self` and the trait
/// with its own generic parameters. A refinement names the members of the trait that it refines.
pub(in crate::compilation) fn own_requirement(
    context: &CompilationBindingContext<'_>,
    definition: TraitSymbolId,
) -> Result<ImplementationRequirementKey, FactQueryError> {
    let values = context.semantic_values();
    let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

    if let Some(refined) = refined_trait_application(context, definition).map_err(super::binder::binding_query_error)? {
        return Ok(ImplementationRequirementKey::new(subject, refined));
    }

    let owner = GenericOwnerId::try_new(definition.into()).expect("a trait can be generic");
    let parameters = visible_generic_parameters(context.symbols(), definition.into());
    let substitution = identity_substitution(values, owner, &parameters)?;

    Ok(ImplementationRequirementKey::new(
        subject,
        values.intern_trait_application(TraitApplicationData::new(definition, substitution))?,
    ))
}

/// Finds the predicate that `name` alone means inside `member`, a member of a trait or of an implementation, with the
/// type and the trait that it is named on.
pub(in crate::compilation) fn own_trait_predicate(
    context: &CompilationBindingContext<'_>,
    member: AnySymbolId,
    name: &str,
) -> BindingQueryResult<Option<(TraitPredicateMemberSymbolId, ImplementationRequirementKey)>> {
    let symbols = context.symbols();
    let mut owner = symbols.containing_symbol(member);

    while let Some(symbol) = owner {
        let requirement = if let AnySymbolId::Trait(definition) = symbol {
            Some(own_requirement(context, definition).map_err(super::binder::binder_error)?)
        } else if let Some(implementation) = ImplementationSymbolId::try_from_any(symbol) {
            let coherence = context
                .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))?;

            let subject = coherence.value().subject();

            coherence
                .value()
                .trait_application()
                .map(|application| ImplementationRequirementKey::new(subject, application))
        } else {
            owner = symbols.containing_symbol(symbol);

            continue;
        };

        let Some(requirement) = requirement else {
            return Ok(None);
        };

        let definition = context
            .semantic_values()
            .trait_application_data(requirement.trait_application())
            .definition();

        let found = context.lookup_member(definition.into(), name)?;

        return Ok(match found {
            MemberLookupResult::Found(AnySymbolId::TraitPredicateMember(predicate)) => Some((predicate, requirement)),
            _ => None,
        });
    }

    Ok(None)
}

/// The declaration that says what a predicate means, and what `Self` stands for there.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::compilation) struct PredicateBody {
    /// The predicate with the body, for the generic arguments of the use.
    pub(in crate::compilation) predicate: PredicateInstanceData,
    subject: Option<(SelfTypeContext, TypeId)>,
}

impl PredicateBody {
    /// Returns the body of a predicate that a condition calls by its own name.
    pub(in crate::compilation) const fn of(predicate: PredicateInstanceData) -> Self {
        Self { predicate, subject: None }
    }

    /// Whether naming `self` inside the body of `earlier` leads back to it: it is the same one, or the same declaration
    /// for other constants or for types that contain those of the earlier one, which doesn't end.
    pub(in crate::compilation) fn repeats(&self, earlier: &Self, values: &SemanticValueStore) -> bool {
        let (new, old) = (self.predicate.substitution(), earlier.predicate.substitution());

        let same_subject = match (self.subject, earlier.subject) {
            (Some((_, new)), Some((_, old))) => values.names_type(new, old),
            _ => true,
        };

        self.predicate.definition() == earlier.predicate.definition()
            && (new == old || values.enlarges(old, new))
            && same_subject
    }

    /// Writes the condition of the body for the generic arguments and the `Self` of the use.
    fn condition(
        &self,
        values: &SemanticValueStore,
        condition: ConstantTermId,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        let condition = values.substitute_constant_term(condition, self.predicate.substitution())?;

        match self.subject {
            Some((context, subject)) => values.substitute_contextual_self_in_constant_term(condition, context, subject),
            None => Ok(condition),
        }
    }

    /// Writes a predicate that the body names for the generic arguments and the `Self` of the use.
    fn named(
        &self,
        values: &SemanticValueStore,
        named: PredicateInstanceData,
    ) -> Result<PredicateInstanceData, SemanticValueStoreError> {
        let named = values.substitute_value(&named, self.predicate.substitution())?;

        match self.subject {
            Some((context, subject)) => values.substitute_contextual_self_in_value(&named, context, subject),
            None => Ok(named),
        }
    }
}

impl Compilation {
    /// Returns the predicate that says what a trait's predicate means for the type of `implementation`: the one of the
    /// implementation, or the trait's own where the trait defines it. An implementation with errors can lack it.
    pub(in crate::compilation) fn implemented_predicate(
        &self,
        predicate: PredicateInstanceData,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<Option<PredicateInstanceData>, FactQueryError> {
        let PredicateDefinitionSymbolId::TraitMember(member) = predicate.definition() else {
            panic!("only a trait's predicate has implementations: {predicate:?}");
        };

        if self.trait_defines_predicate(member, cancellation)? {
            return Ok(Some(predicate.with_requirement(None)));
        }

        let context = self.binding_context(cancellation)?;
        let values = context.semantic_values();
        let instance = values.implementation_instance_data(implementation);
        let fulfillments = implementation_fulfillments(&context, instance.definition())?;

        let Some(selected) = selected_predicate(&context, fulfillments.predicates, member)? else {
            return Ok(None);
        };

        let substitution = substitution_for_owner(values, selected.into(), [instance.substitution()])?;

        let substitution =
            instantiate_fulfillment(&context, (selected.into(), substitution), predicate.substitution())?;

        Ok(Some(PredicateInstanceData::new(selected.into(), substitution)))
    }

    /// Whether the trait says what its predicate means, for every implementation.
    fn trait_defines_predicate(
        &self,
        predicate: TraitPredicateMemberSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        // The body can name the predicate that it defines, so it isn't read here.
        if self.predicate_definition_key(predicate.into())?.is_some() {
            return Ok(true);
        }

        if self.symbol_graph()?.symbol_key(predicate.into()).is_some() {
            return Ok(false);
        }

        let definition = self.predicate_definition_with_cancellation(predicate.into(), cancellation)?;

        Ok(matches!(definition.value(), PredicateDefinitionState::Defined(_)))
    }

    /// Writes a type from the signature of a predicate for a use of it.
    pub(in crate::compilation) fn predicate_type(
        &self,
        ty: TypeId,
        predicate: PredicateInstanceData,
    ) -> Result<TypeId, FactQueryError> {
        let values = self.semantic_value_store()?;
        let ty = values.substitute_type(ty, predicate.substitution())?;

        let Some(requirement) = predicate.requirement() else {
            return Ok(ty);
        };

        let definition = values.trait_application_data(requirement.trait_application()).definition();

        Ok(values.substitute_contextual_self(ty, SelfTypeContext::Trait(definition), requirement.subject())?)
    }

    /// Whether a predicate is declared `trusted`.
    pub(in crate::compilation) fn declares_trusted_predicate(
        &self,
        predicate: PredicateDefinitionSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(predicate))
            .map_err(super::binder::binding_query_error)?;

        Ok(signature.value().is_trusted())
    }

    /// Returns the body of a predicate's own declaration, for its own generic parameters.
    pub(in crate::compilation) fn own_predicate_body(
        &self,
        definition: PredicateDefinitionSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<PredicateBody, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let owner = GenericOwnerId::try_new(definition.into_any()).expect("a predicate can be generic");
        let parameters = visible_generic_parameters(context.symbols(), definition.into_any());
        let substitution = identity_substitution(context.semantic_values(), owner, &parameters)?;

        Ok(PredicateBody::of(PredicateInstanceData::new(definition, substitution)))
    }

    /// Returns the declaration that says what a predicate means, or `None` when the type that it is named on doesn't
    /// tell yet. `constraints` hold where it is named.
    pub(in crate::compilation) fn predicate_body(
        &self,
        predicate: PredicateInstanceData,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<PredicateBody>, FactQueryError> {
        let (Some(requirement), PredicateDefinitionSymbolId::TraitMember(member)) =
            (predicate.requirement(), predicate.definition())
        else {
            return Ok(Some(PredicateBody::of(predicate)));
        };

        let context = self.checker_context(cancellation)?;
        let mut normalizer = TypeNormalizer::new(&context, None);

        let requirement = ImplementationRequirementKey::new(
            normalizer.normalize_type(self.self_subject(requirement.subject(), cancellation)?)?,
            normalizer.normalize_trait_application(requirement.trait_application())?,
        );

        if self.trait_defines_predicate(member, cancellation)? {
            let definition = self
                .semantic_value_store()?
                .trait_application_data(requirement.trait_application())
                .definition();

            return Ok(Some(PredicateBody {
                predicate: predicate.with_requirement(None),
                subject: Some((SelfTypeContext::Trait(definition), requirement.subject())),
            }));
        }

        let Some(implementation) = self.selected_implementation(requirement, constraints, cancellation)? else {
            return Ok(None);
        };

        let Some(predicate) = self.implemented_predicate(predicate, implementation, cancellation)? else {
            return Ok(None);
        };

        let definition = self
            .semantic_value_store()?
            .implementation_instance_data(implementation)
            .definition();

        Ok(Some(PredicateBody {
            predicate,
            subject: Some((SelfTypeContext::Implementation(definition), requirement.subject())),
        }))
    }

    /// Returns the declaration that says what a predicate means and the condition over its parameters that it states, or
    /// `None` when nothing is known about it.
    pub(in crate::compilation) fn predicate_meaning(
        &self,
        predicate: PredicateInstanceData,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<(PredicateDefinitionSymbolId, ConstantTermId)>, FactQueryError> {
        let Some(body) = self.predicate_body(predicate, constraints, cancellation)? else {
            return Ok(None);
        };

        let definition = body.predicate.definition();
        let state = self.predicate_definition_with_cancellation(definition, cancellation)?;

        let PredicateDefinitionState::Defined(meaning) = state.value() else {
            return Ok(None);
        };

        // Only trust establishes a trusted predicate.
        if meaning.domain() != PredicateDomain::Value {
            return Ok(None);
        }

        meaning
            .condition()
            .map(|condition| Ok((definition, body.condition(self.semantic_value_store()?, condition)?)))
            .transpose()
    }

    /// Returns the predicates that the body of `body` names, for its generic arguments.
    pub(in crate::compilation) fn predicates_named_by(
        &self,
        body: PredicateBody,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<PredicateInstanceData>, FactQueryError> {
        let definition = body.predicate.definition();

        let named = if let Some(key) = self.predicate_definition_key(definition)? {
            let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

            super::execution_guarantees::selected_predicates(semantics.result().value())
        } else {
            let state = self.predicate_definition_with_cancellation(definition, cancellation)?;

            match state.value() {
                PredicateDefinitionState::Defined(meaning) => self.predicates_in(meaning.condition())?,
                _ => BTreeSet::new(),
            }
        };

        let values = self.semantic_value_store()?;

        named.into_iter().map(|predicate| Ok(body.named(values, predicate)?)).collect()
    }

    /// Returns the predicates that a condition names.
    fn predicates_in(
        &self,
        condition: Option<ConstantTermId>,
    ) -> Result<BTreeSet<PredicateInstanceData>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut predicates = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut pending = condition.into_iter().collect::<Vec<_>>();

        while let Some(term) = pending.pop() {
            if !seen.insert(term) {
                continue;
            }

            let data = values.constant_term_data(term);

            if let ConstantTermData::PredicateCall { predicate, .. } = data {
                predicates.insert(*predicate);
            }

            data.references(&mut |reference| {
                if let SemanticReference::ConstantTerm(term) = reference {
                    pending.push(term);
                }
            });
        }

        Ok(predicates)
    }
}
