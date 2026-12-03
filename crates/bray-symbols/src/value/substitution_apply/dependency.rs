use super::context::{Substitution, SubstitutionMap};
use crate::{SemanticValue, SymbolIds};

use super::super::{
    ConstantTermData, GenericArgument,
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
        self.substitute_value_data(&predicate, &Substitution::Types(types))
    }

    /// Rewrites types throughout phases using the same traversal as generic instantiation.
    pub fn replace_phase_types(
        &self,
        phases: &crate::CallablePhaseBehaviors,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
    ) -> Result<crate::CallablePhaseBehaviors, SemanticValueStoreError> {
        self.substitute_value_data(phases, &Substitution::Types(types))
    }

    /// Applies one generic substitution to every ID of a semantic value.
    pub fn substitute_value<T: SemanticValue<SymbolIds>>(
        &self,
        value: &T,
        substitution: GenericSubstitutionId,
    ) -> Result<T::Mapped<SymbolIds>, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_value_data(value, &Substitution::Generic(&substitution))
    }

    pub(super) fn substitute_value_data<T: SemanticValue<SymbolIds>>(
        &self,
        value: &T,
        substitution: &Substitution<'_>,
    ) -> Result<T::Mapped<SymbolIds>, SemanticValueStoreError> {
        value.map_ids(&mut SubstitutionMap { store: self, substitution })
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

    pub(super) fn substitute_dependency_contract_data(
        &self,
        template: super::super::DependencyContractTemplateId,
        substitution: &Substitution<'_>,
    ) -> Result<super::super::DependencyContractTemplateId, SemanticValueStoreError> {
        let template = self.dependency_contract_template_data(template);

        // Substitution can make distinct destinations equal, so the outcomes merge them again.
        let substituted = self.substitute_value_data(template, substitution)?.canonical();

        self.intern_dependency_contract_template(substituted)
    }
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
