use std::collections::BTreeMap;

use super::core::SemanticValueStore;
use crate::{
    ConstantTermData, ConstantTermId, SemanticReference, SemanticSymbol, SemanticValue, SemanticValueStoreError,
    SymbolIds,
};

impl SemanticValueStore {
    /// Numbers the path conditions that a value names from one, in order of first appearance, so that equal
    /// interfaces encode equally. Returns the renumbered value and how many path conditions it names.
    pub fn number_path_conditions<T>(&self, value: &T) -> Result<(T, u32), SemanticValueStoreError>
    where
        T: SemanticValue<SymbolIds, Mapped<SymbolIds> = T>,
    {
        let mut numbering = PathNumbering {
            store: self,
            paths: BTreeMap::new(),
            terms: BTreeMap::new(),
        };

        let value = value.map_ids(&mut numbering)?;
        let count = u32::try_from(numbering.paths.len()).expect("path condition count fits");

        Ok((value, count))
    }

    /// The highest path condition that a value names, or zero for none.
    pub fn last_path_condition(&self, value: &impl SemanticValue<SymbolIds>) -> u32 {
        let mut terms = Vec::new();

        value.references(|reference| {
            if let SemanticReference::ConstantTerm(term) = reference {
                terms.push(term);
            }
        });

        self.last_path_condition_in(terms)
    }

    /// The highest path condition that some of these terms name, or zero for none.
    pub fn last_path_condition_in(&self, terms: impl IntoIterator<Item = ConstantTermId>) -> u32 {
        let mut terms = terms.into_iter().collect::<Vec<_>>();
        let mut visited = std::collections::HashSet::new();
        let mut last = 0;

        while let Some(term) = terms.pop() {
            if !visited.insert(term) {
                continue;
            }

            let data = self.constant_term_data(term);

            if let ConstantTermData::PathCondition(path) = data {
                last = last.max(*path);
            }

            data.references(|reference| {
                if let SemanticReference::ConstantTerm(term) = reference {
                    terms.push(term);
                }
            });
        }

        last
    }
}

/// Renames path conditions densely and keeps every other identity.
struct PathNumbering<'a> {
    store: &'a SemanticValueStore,
    paths: BTreeMap<u32, u32>,
    terms: BTreeMap<ConstantTermId, ConstantTermId>,
}

impl crate::IdMap<SymbolIds, SymbolIds> for PathNumbering<'_> {
    type Error = SemanticValueStoreError;

    fn ty(&mut self, id: &crate::TypeId) -> Result<crate::TypeId, Self::Error> {
        Ok(*id)
    }

    fn constant_value(&mut self, id: &crate::ConstantValueId) -> Result<crate::ConstantValueId, Self::Error> {
        Ok(*id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<ConstantTermId, Self::Error> {
        if let Some(term) = self.terms.get(id) {
            return Ok(*term);
        }

        let data = match self.store.constant_term_data(*id) {
            ConstantTermData::PathCondition(path) => {
                let next = u32::try_from(self.paths.len() + 1).expect("path condition count fits");

                ConstantTermData::PathCondition(*self.paths.entry(*path).or_insert(next))
            }
            data => data.map_ids(self)?,
        };

        let term = self.store.intern_constant_term(data)?;

        self.terms.insert(*id, term);

        Ok(term)
    }

    fn substitution(&mut self, id: &crate::GenericSubstitutionId) -> Result<crate::GenericSubstitutionId, Self::Error> {
        Ok(*id)
    }

    fn trait_application(&mut self, id: &crate::TraitApplicationId) -> Result<crate::TraitApplicationId, Self::Error> {
        Ok(*id)
    }

    fn dependency_contract(
        &mut self,
        id: &crate::DependencyContractTemplateId,
    ) -> Result<crate::DependencyContractTemplateId, Self::Error> {
        Ok(*id)
    }

    fn callable_instance(&mut self, id: &crate::CallableInstanceId) -> Result<crate::CallableInstanceId, Self::Error> {
        Ok(*id)
    }

    fn implementation_instance(
        &mut self,
        id: &crate::ImplementationInstanceId,
    ) -> Result<crate::ImplementationInstanceId, Self::Error> {
        Ok(*id)
    }

    fn implementation_requirement(
        &mut self,
        id: &crate::ImplementationRequirementKey,
    ) -> Result<crate::ImplementationRequirementKey, Self::Error> {
        Ok(*id)
    }

    fn symbol<S: SemanticSymbol>(&mut self, id: &S) -> Result<S, Self::Error> {
        Ok(*id)
    }

    fn static_reference(&mut self, id: &crate::StaticReferenceId) -> Result<crate::StaticReferenceId, Self::Error> {
        Ok(*id)
    }

    fn static_selection(
        &mut self,
        selection: &crate::StaticReferenceSelection,
    ) -> Result<crate::StaticReferenceSelection, Self::Error> {
        Ok(selection.clone())
    }
}
