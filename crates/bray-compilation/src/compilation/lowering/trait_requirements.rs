//! What a body knows about values of types that it only knows through a trait.
//!
//! Checking what a trait requires of a value runs the functions that its conditions call. Code that such a function runs
//! can't rely on the conditions, because they would then follow from themselves. The functions that the conditions call
//! themselves, and the default bodies that these call, therefore don't get the conditions. Any other body that gets them
//! counts as one that calls those functions, so the check for endless calls finds the remaining circles.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::SemanticUnitContext;
use bray_checker::body::{ConstantCallee, TypeRequirement, TypeRequirements, condition_callees};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirOperationKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CheckedConstraintKind, ConstantTermId, GenericDeclarationTemplateQuery,
    GenericOwnerId, PredicateDomain, SelfTypeContext, SymbolQueryRequest, TraitApplicationData, TraitApplicationId,
    TraitSymbolId, TypeData, TypeId,
};

use super::super::Compilation;
use crate::compilation::binder::{binding_query_error, symbol_ancestry};
use crate::compilation::substitution::identity_substitution;
use crate::compilation::trait_refinement::applied_refined_trait_application;
use crate::fact::{CancellationToken, FactQueryError};

/// A type that a body knows to implement a trait with requirements.
pub(super) type RequiringTrait = (TypeId, TraitApplicationId);

impl Compilation {
    /// Returns which types the declarations around a body say to implement a trait with requirements, without the traits
    /// whose requirements the body can't rely on.
    pub(super) fn requiring_traits(
        &self,
        context: &SemanticUnitContext,
        cancellation: &CancellationToken,
    ) -> Result<Vec<RequiringTrait>, FactQueryError> {
        let key = context.key();
        let checker = self.checker_context_for(key, cancellation)?;
        let evidence = bray_checker::active_constraint_evidence(&checker, context, &mut DiagnosticBag::new())?;

        let mut found = evidence
            .iter()
            .filter_map(|constraint| match constraint {
                CheckedConstraintKind::TraitSatisfaction { subject, application } => Some((*subject, *application)),
                _ => None,
            })
            .chain(self.own_trait(key, cancellation)?)
            .collect::<Vec<_>>();

        self.retain_requiring(&mut found, key, cancellation)?;

        Ok(found)
    }

    /// Returns the traits with requirements that a type is known to implement because it is a view of them, without those
    /// whose requirements a body can't rely on.
    pub(super) fn viewed_requiring_traits(
        &self,
        ty: TypeId,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<RequiringTrait>, FactQueryError> {
        let TypeData::TraitView(application) = *self.semantic_value_store()?.type_data(ty) else {
            return Ok(Vec::new());
        };

        let context = self.binding_context(cancellation)?;
        let refined = applied_refined_trait_application(&context, application).map_err(binding_query_error)?;
        let mut found = vec![(ty, refined.unwrap_or(application))];

        self.retain_requiring(&mut found, key, cancellation)?;

        Ok(found)
    }

    /// Adds what their traits require of the values of some types. `traits` says which traits they implement besides
    /// those that they are views of.
    pub(super) fn add_trait_requirements(
        &self,
        requirements: &mut TypeRequirements,
        types: impl IntoIterator<Item = TypeId>,
        traits: &[RequiringTrait],
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;

        for ty in types.into_iter().map(|ty| values.unborrowed_type(ty)).collect::<BTreeSet<_>>() {
            let viewed = self.viewed_requiring_traits(ty, key, cancellation)?;

            for implemented in viewed.iter().chain(traits).filter(|(subject, _)| *subject == ty) {
                let declaration = values.trait_application_data(implemented.1).definition().into();

                let requirement = requirements.entry(ty).or_insert_with(|| TypeRequirement {
                    declaration,
                    conditions: Vec::new(),
                    trusted: Vec::new(),
                    implied: Vec::new(),
                    implied_trusted: Vec::new(),
                });

                for (condition, domain) in self.required_by_trait(*implemented, cancellation)? {
                    if domain == PredicateDomain::Trusted {
                        requirement.implied_trusted.push(condition);
                    } else {
                        requirement.implied.push(condition);
                    }
                }
            }
        }

        Ok(())
    }

    /// Returns the functions that a trait's requirements of a value call.
    pub(super) fn requirement_calls(
        &self,
        implemented: RequiringTrait,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableInstanceData>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut called = Vec::new();

        for (condition, _) in self.required_by_trait(implemented, cancellation)? {
            for callee in condition_callees(values, condition).map_err(FactQueryError::SemanticValueStore)? {
                if let ConstantCallee::Function(function, _) = callee {
                    called.push(function);
                }
            }
        }

        Ok(called)
    }

    /// Returns the conditions that a trait requires of the values of an implementing type.
    fn required_by_trait(
        &self,
        (subject, application): RequiringTrait,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(ConstantTermId, PredicateDomain)>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let application = values.trait_application_data(application);
        let context = SelfTypeContext::Trait(application.definition());

        self.declared_type_requirements(application.definition().into(), cancellation)?
            .value()
            .iter()
            .filter_map(|requirement| Some((requirement.condition()?, requirement.domain())))
            .map(|(condition, domain)| {
                let condition = values.substitute_constant_term(condition, application.substitution())?;
                let condition = values.substitute_contextual_self_in_constant_term(condition, context, subject)?;

                Ok((condition, domain))
            })
            .collect::<Result<_, _>>()
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns the trait around a body as one that `Self` implements.
    fn own_trait(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<RequiringTrait>, FactQueryError> {
        let Some(definition) = self.enclosing_symbols(key)?.into_iter().find_map(|symbol| match symbol {
            AnySymbolId::Trait(definition) => Some(definition),
            _ => None,
        }) else {
            return Ok(None);
        };

        let values = self.semantic_value_store()?;
        let owner = GenericOwnerId::try_new(definition.into()).expect("a trait owns generic parameters");

        let declaration = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        let application = values.intern_trait_application(TraitApplicationData::new(
            definition,
            identity_substitution(values, owner, declaration.value().parameters())?,
        ))?;

        let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

        Ok(Some((subject, application)))
    }

    /// Keeps the traits that require something that a body can rely on.
    fn retain_requiring(
        &self,
        traits: &mut Vec<RequiringTrait>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut kept = Vec::new();

        for implemented in traits.drain(..) {
            let definition = values.trait_application_data(implemented.1).definition();

            if !self
                .declared_type_requirements(definition.into(), cancellation)?
                .value()
                .is_empty()
                && !self.states_requirements(definition, key, cancellation)?
            {
                kept.push(implemented);
            }
        }

        *traits = kept;

        Ok(())
    }

    /// Whether a body is a requirement of a trait, or a function that these requirements run.
    fn states_requirements(
        &self,
        definition: TraitSymbolId,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let around = self.enclosing_symbols(key)?;

        if around.first() == Some(&definition.into()) {
            return Ok(true);
        }

        let own = self.own_requirement_calls(definition, cancellation)?;

        Ok(around.iter().any(|symbol| own.contains(symbol)))
    }

    /// Returns the functions that a trait's requirements call, with the default bodies of the trait that these call.
    fn own_requirement_calls(
        &self,
        definition: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<AnySymbolId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.symbol_graph()?;
        let mut pending = Vec::new();

        for requirement in self.declared_type_requirements(definition.into(), cancellation)?.value() {
            let Some(condition) = requirement.condition() else {
                continue;
            };

            for callee in condition_callees(values, condition).map_err(FactQueryError::SemanticValueStore)? {
                if let ConstantCallee::Function(function, _) = callee {
                    pending.push(function.definition().callable_symbol());
                }
            }
        }

        let mut found = BTreeSet::new();

        while let Some(callable) = pending.pop() {
            let symbol = callable.into_any();

            if !found.insert(symbol) || symbols.containing_symbol(symbol) != Some(definition.into()) {
                continue;
            }

            let Some(body) = self.declared_unit_key(symbol, BoundUnitKind::CallableBody)? else {
                continue;
            };

            // A body with errors has its own diagnostics.
            let mir = self.unchecked_mir(&body, cancellation)?.ok().map(|(mir, _)| mir);

            pending.extend(mir.iter().flat_map(MirUnit::operations).filter_map(|operation| {
                let MirOperationKind::Call(call) = operation.kind() else {
                    return None;
                };

                let callee = call.callable_selection()?.reference().instance().definition().callable_symbol();

                (symbols.containing_symbol(callee.into_any()) == Some(definition.into())).then_some(callee)
            }));
        }

        Ok(found)
    }

    /// Returns the declaration that a body belongs to and those around it, from the inside out.
    fn enclosing_symbols(&self, key: &BoundUnitKey) -> Result<Vec<AnySymbolId>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let own = symbols
            .symbol_for_key(key.declared_owner())
            .expect("a unit belongs to a declaration");

        Ok(symbol_ancestry(symbols, own))
    }
}
