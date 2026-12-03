use super::context::{Substitution, SubstitutionMap};
use crate::{SemanticValue, SymbolIds};

use super::super::{
    CallableDependencyContracts, ConstantTermData, GenericArgument,
    GenericSubstitutionData, GenericSubstitutionId, SemanticValueStore, SemanticValueStoreError,
    TypeData,
};
use crate::{GenericOwnerId, GenericParameterSymbolId};

impl SemanticValueStore {
    /// Rewrites type identities throughout a constant term without evaluating it.
    pub fn replace_term_types(
        &self,
        term: crate::ConstantTermId,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
    ) -> Result<crate::ConstantTermId, SemanticValueStoreError> {
        self.substitute_constant_term_data(term, &Substitution::Types(types))
    }

    /// Rewrites predicate type identities without changing its domain or value subjects.
    pub fn replace_predicate_types(
        &self,
        predicate: crate::PredicateSemanticSummary,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
    ) -> Result<crate::PredicateSemanticSummary, SemanticValueStoreError> {
        self.substitute_predicate_data(predicate, &Substitution::Types(types))
    }

    /// Rewrites types throughout phases using the same traversal as generic instantiation.
    pub fn replace_phase_types(
        &self,
        phases: &crate::CallablePhaseBehaviors,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
    ) -> Result<crate::CallablePhaseBehaviors, SemanticValueStoreError> {
        self.substitute_callable_phase_behaviors(phases, &Substitution::Types(types))
    }

    pub(super) fn substitute_predicate_data(
        &self,
        predicate: crate::PredicateSemanticSummary,
        substitution: &Substitution<'_>,
    ) -> Result<crate::PredicateSemanticSummary, SemanticValueStoreError> {
        Ok(crate::PredicateSemanticSummary::new(
            self.substitute_dependency_contract_data(
                predicate.dependency_contract(),
                substitution,
            )?,
        )
        .with_condition(
            predicate
                .condition()
                .map(|term| self.substitute_constant_term_data(term, substitution))
                .transpose()?,
            predicate.domain(),
        ))
    }

    pub(super) fn substitute_callable_phase_behaviors(
        &self,
        phases: &crate::CallablePhaseBehaviors,
        substitution: &Substitution<'_>,
    ) -> Result<crate::CallablePhaseBehaviors, SemanticValueStoreError> {
        let dependencies = self.substitute_callable_dependency_contracts(
            phases.dependency_contracts(),
            substitution,
        )?;

        // Phase behavior is immutable and Arc-backed. Preserve unchanged execution properties.
        let phase_behaviors = phases
            .clone()
            .try_with_dependency_contracts(dependencies)
            .expect("substitution preserves callable phase contracts");

        let body = phases
            .deferred_execution()
            .unwrap_or_else(|| phases.invocation());

        let phase_behaviors = phase_behaviors.with_receiver_cleanup(
            body.receiver_cleanup()
                .iter()
                .map(|ty| self.substitute_type_data(*ty, substitution))
                .collect::<Result<Vec<_>, _>>()?,
        );

        let phase_behaviors = phase_behaviors.with_predicates(
            phases
                .invocation()
                .predicate_requirements()
                .iter()
                .copied()
                .map(|predicate| self.substitute_predicate_data(predicate, substitution))
                .collect::<Result<Vec<_>, _>>()?,
            body.predicate_guarantees()
                .iter()
                .copied()
                .map(|predicate| self.substitute_predicate_data(predicate, substitution))
                .collect::<Result<Vec<_>, _>>()?,
        );

        Ok(phase_behaviors.with_execution_domains(
            body.execution_domains()
                .iter()
                .map(|domain| {
                    domain.try_map(|predicate| {
                        self.substitute_predicate_data(predicate, substitution)
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
        ))
    }

    /// Applies one generic substitution throughout a dependency contract.
    pub fn substitute_dependency_contract(
        &self,
        contract: super::super::DependencyContractTemplateId,
        substitution: GenericSubstitutionId,
    ) -> Result<super::super::DependencyContractTemplateId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_dependency_contract_data(contract, &Substitution::Generic(&substitution))
    }

    /// Replaces a declaration's `Self` throughout its returned-value and cleanup contract.
    pub fn substitute_contextual_self_in_dependency_contract(
        &self,
        contract: super::super::DependencyContractTemplateId,
        context: crate::SelfTypeContext,
        replacement: crate::TypeId,
    ) -> Result<super::super::DependencyContractTemplateId, SemanticValueStoreError> {
        let contextual = self.intern_type(TypeData::ContextualSelf(context))?;
        let types = std::collections::BTreeMap::from([(contextual, replacement)]);

        self.substitute_dependency_contract_data(contract, &Substitution::Types(&types))
    }

    /// Reports whether a generic parameter occurs anywhere in a dependency contract.
    pub fn dependency_contract_uses_parameter(
        &self,
        template: super::super::DependencyContractTemplateId,
        owner: GenericOwnerId,
        parameter: GenericParameterSymbolId,
    ) -> Result<bool, SemanticValueStoreError> {
        // Substitution is structural and does not evaluate terms. Replacing one parameter with a
        // closed value detects every occurrence using the same traversal as contract instantiation.
        let replacement = match parameter {
            GenericParameterSymbolId::Type(_) => {
                GenericArgument::Type(self.intern_type(TypeData::tuple([]))?)
            }
            GenericParameterSymbolId::Const(_) => {
                GenericArgument::Constant(self.intern_constant_term(ConstantTermData::tuple([]))?)
            }
        };

        let substitution = GenericSubstitutionData::try_new(owner, [parameter], [replacement])
            .expect("substitution preserves parameter kinds and arity");

        let substitution = self.intern_generic_substitution(substitution)?;

        Ok(self.substitute_dependency_contract(template, substitution)? != template)
    }

    pub(super) fn substitute_callable_dependency_contracts(
        &self,
        contracts: CallableDependencyContracts,
        substitution: &Substitution<'_>,
    ) -> Result<CallableDependencyContracts, SemanticValueStoreError> {
        let invocation =
            self.substitute_dependency_contract_data(contracts.invocation(), substitution)?;

        match contracts.deferred_execution() {
            Some(deferred) => Ok(CallableDependencyContracts::asynchronous(
                invocation,
                self.substitute_dependency_contract_data(deferred, substitution)?,
            )),
            None => Ok(CallableDependencyContracts::synchronous(invocation)),
        }
    }

    pub(super) fn substitute_dependency_contract_data(
        &self,
        template: super::super::DependencyContractTemplateId,
        substitution: &Substitution<'_>,
    ) -> Result<super::super::DependencyContractTemplateId, SemanticValueStoreError> {
        let template = self.dependency_contract_template_data(template);
        let mut map = SubstitutionMap { store: self, substitution };

        let requirements = map_each(template.requirements(), &mut map)?;
        let synchronous_cleanup = map_each(template.synchronous_cleanup(), &mut map)?;
        let effects = map_each(template.effects(), &mut map)?;

        // Substitution can make distinct destinations equal, so the constructors merge them again.
        let captured_values = template.captured_values().iter()
            .map(|outcome| outcome.map_ids(&mut map).map(super::super::CapturedValueOutcome::canonical))
            .collect::<Result<Vec<_>, _>>()?;

        let failures = template.failure_outcomes().map(|rows| map_each(rows, &mut map)).transpose()?;

        self.intern_dependency_contract_template(
            template.with_requirements(requirements).with_synchronous_cleanup(synchronous_cleanup)
                .with_captured_values(captured_values).with_failure_outcomes(failures)
                .with_possible_effects(effects),
        )
    }
}

fn map_each<T: SemanticValue<SymbolIds, Mapped<SymbolIds> = T>>(
    values: &[T],
    map: &mut SubstitutionMap<'_>,
) -> Result<Vec<T>, SemanticValueStoreError> {
    values.iter().map(|value| value.map_ids(map)).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{
        CallableDefinitionId, CallableInstanceData, CallablePhaseBehavior, CallablePhaseBehaviors,
        ConstantTermData, DependencyContractTemplateData, DependencyRequirement,
        DependencyRequirementKind, DependencySubject, DependencySubjectRoot, FunctionSymbolId,
        GenericArgument, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData,
        GenericTypeParameterSymbolId, PredicateDomain, PredicateSemanticSummary,
        SemanticValueStore, SymbolId, SymbolOrdinal, TypeData,
    };

    #[test]
    fn type_replacement_preserves_predicate_domains_and_value_subjects() {
        let store =
            SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let source_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let target_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(3));
        let formal = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(4));

        let source = store
            .intern_type(TypeData::TypeParameter(source_parameter))
            .expect("fixture type must be interned");

        let target = store
            .intern_type(TypeData::TypeParameter(target_parameter))
            .expect("fixture type must be interned");

        let definition = CallableDefinitionId::try_new(
            FunctionSymbolId::from_symbol_id(SymbolId::new(1)).into(),
        )
        .expect("fixture callable definition id must be valid");

        let owner = GenericOwnerId::try_new(definition.symbol())
            .expect("fixture generic owner id must be valid");

        let argument = store
            .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
            .expect("fixture constant term must be interned");

        let other = store
            .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)))
            .expect("fixture constant term must be interned");

        let condition = |ty, argument| {
            let substitution = store
                .intern_generic_substitution(
                    GenericSubstitutionData::try_new(
                        owner,
                        [GenericParameterSymbolId::Type(formal)],
                        [GenericArgument::Type(ty)],
                    )
                    .expect("fixture generic substitution data must be valid"),
                )
                .expect("fixture generic substitution must be interned");

            let callable = store
                .intern_callable_instance(CallableInstanceData::new(definition, substitution))
                .expect("fixture callable instance must be interned");

            store
                .intern_constant_term(ConstantTermData::call(callable, None, [], [argument]))
                .expect("fixture constant term must be interned")
        };

        let dependency = store
            .intern_dependency_contract_template(DependencyContractTemplateData::new([
                DependencyRequirement::direct(
                    DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(
                        0,
                    ))),
                    DependencyRequirementKind::StorageAlive,
                ),
            ]))
            .expect("fixture dependency contract must be interned");

        let replacements = BTreeMap::from([(source, target)]);

        for domain in [
            PredicateDomain::Value,
            PredicateDomain::Trusted,
            PredicateDomain::Execution,
        ] {
            let original = PredicateSemanticSummary::new(dependency)
                .with_condition(Some(condition(source, argument)), domain);

            let expected = PredicateSemanticSummary::new(dependency)
                .with_condition(Some(condition(target, argument)), domain);

            let different = PredicateSemanticSummary::new(dependency)
                .with_condition(Some(condition(target, other)), domain);

            assert_eq!(
                store
                    .replace_predicate_types(original, &replacements)
                    .expect("fixture `replace_predicate_types` call must succeed"),
                expected
            );

            assert_ne!(
                store
                    .replace_predicate_types(original, &replacements)
                    .expect("fixture `replace_predicate_types` call must succeed"),
                different
            );

            let phases = CallablePhaseBehaviors::asynchronous(
                CallablePhaseBehavior::empty(dependency),
                CallablePhaseBehavior::empty(dependency),
            )
            .with_predicates([original], [original])
            .with_receiver_cleanup([source]);

            let expected_phases = phases
                .clone()
                .with_predicates([expected], [expected])
                .with_receiver_cleanup([target]);

            assert_eq!(
                store
                    .replace_phase_types(&phases, &replacements)
                    .expect("fixture `replace_phase_types` call must succeed"),
                expected_phases
            );
        }
    }
}
