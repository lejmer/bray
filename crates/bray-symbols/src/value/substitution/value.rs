use super::context::{Substitution, SubstitutionMap};
use crate::{IdMap, SemanticValue, SymbolIds};

use crate::value::{GenericSubstitutionId, SemanticValueStore, SemanticValueStoreError};

impl SemanticValueStore {
    /// Replaces types and constants throughout a type. What replaces them stays as it is.
    pub fn replace_members(
        &self,
        ty: crate::TypeId,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
        constants: &std::collections::BTreeMap<crate::ConstantTermId, crate::ConstantTermId>,
    ) -> Result<crate::TypeId, SemanticValueStoreError> {
        SubstitutionMap::new(self, &Substitution::Members { types, constants }).ty(&ty)
    }

    /// Rewrites type identities throughout a constant term without evaluating it.
    pub fn replace_term_types(
        &self,
        term: crate::ConstantTermId,
        types: &std::collections::BTreeMap<crate::TypeId, crate::TypeId>,
    ) -> Result<crate::ConstantTermId, SemanticValueStoreError> {
        SubstitutionMap::new(self, &Substitution::Types(types)).constant_term(&term)
    }

    /// Replaces constants throughout a constant term without evaluating it.
    pub fn replace_term_constants(
        &self,
        term: crate::ConstantTermId,
        constants: &std::collections::BTreeMap<crate::ConstantTermId, crate::ConstantTermId>,
    ) -> Result<crate::ConstantTermId, SemanticValueStoreError> {
        let types = std::collections::BTreeMap::new();

        SubstitutionMap::new(self, &Substitution::Members { types: &types, constants }).constant_term(&term)
    }

    /// Replaces an argument or the result of a callable throughout the conditions of its contract. What replaces it
    /// stays as it is.
    pub fn replace_callable_argument<T: SemanticValue<SymbolIds>>(
        &self,
        value: &T,
        argument: crate::ConstantTermId,
        replacement: crate::ConstantTermId,
    ) -> Result<T::Mapped<SymbolIds>, SemanticValueStoreError> {
        self.substitute_value_data(value, &Substitution::CallableArgument { argument, replacement })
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

        self.substitute_value_data(value, &Substitution::Generic(substitution))
    }

    pub(in crate::value) fn substitute_value_data<T: SemanticValue<SymbolIds>>(
        &self,
        value: &T,
        substitution: &Substitution<'_>,
    ) -> Result<T::Mapped<SymbolIds>, SemanticValueStoreError> {
        value.map_ids(&mut SubstitutionMap::new(self, substitution))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{
        CallableDefinitionId, CallableExecution, CallableInstanceData, CallablePhaseBehaviors, ConstantTermData,
        FunctionSymbolId, GenericArgument, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData,
        GenericTypeParameterSymbolId, PredicateDomain, PredicateSemanticSummary, SemanticValueStore, SymbolId,
        SymbolOrdinal, TypeData,
    };

    #[test]
    fn type_replacement_preserves_predicate_domains_and_value_subjects() {
        let store = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let source_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let target_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(3));
        let formal = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(4));

        let source = store
            .intern_type(TypeData::TypeParameter(source_parameter))
            .expect("fixture type must be interned");

        let target = store
            .intern_type(TypeData::TypeParameter(target_parameter))
            .expect("fixture type must be interned");

        let definition = CallableDefinitionId::try_new(FunctionSymbolId::from_symbol_id(SymbolId::new(1)).into())
            .expect("fixture callable definition id must be valid");

        let owner = GenericOwnerId::try_new(definition.symbol()).expect("fixture generic owner id must be valid");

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

        let replacements = BTreeMap::from([(source, target)]);

        for domain in [
            PredicateDomain::Value,
            PredicateDomain::Storage,
            PredicateDomain::Trusted,
            PredicateDomain::Execution,
        ] {
            let original = PredicateSemanticSummary::new().with_condition(Some(condition(source, argument)), domain);

            let expected = PredicateSemanticSummary::new().with_condition(Some(condition(target, argument)), domain);

            let different = PredicateSemanticSummary::new().with_condition(Some(condition(target, other)), domain);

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

            let phases =
                CallablePhaseBehaviors::empty(CallableExecution::Asynchronous).with_predicates([original], [original]);

            let expected_phases = phases.clone().with_predicates([expected], [expected]);

            assert_eq!(
                store
                    .replace_phase_types(&phases, &replacements)
                    .expect("fixture `replace_phase_types` call must succeed"),
                expected_phases
            );
        }
    }
}
