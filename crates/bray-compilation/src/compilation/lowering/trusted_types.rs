use std::collections::{BTreeMap, BTreeSet, HashMap};

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::{BodyClauses, BodyTypes, KnownCallees, PredicateCondition, trusted_predicates};
use bray_ir::{MirPredicateReference, MirUnit};
use bray_symbols::{PredicateInstanceData, PredicateSignatureTemplateQuery, SymbolQueryRequest, TypeId};

use super::super::Compilation;
use super::borrows::TypeContents;
use super::elaboration::BodyAnalysis;
use crate::compilation::binder::binding_query_error;
use crate::compilation::template::predicate_template_inputs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the types of the parameters of each trusted predicate that a body and its calls speak of.
    fn trusted_predicate_parameters(
        &self,
        mir: &MirUnit,
        clauses: &BodyClauses<'_>,
        predicates: &HashMap<MirPredicateReference, PredicateCondition>,
        callees: &KnownCallees,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<PredicateInstanceData, Vec<TypeId>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        trusted_predicates(values, mir, clauses, predicates.values(), callees)
            .map_err(FactQueryError::SemanticValueStore)?
            .into_iter()
            .map(|predicate| {
                let signature = context
                    .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(
                        predicate.definition(),
                    ))
                    .map_err(binding_query_error)?;

                let parameters = predicate_template_inputs(self, signature.value(), Vec::new())?
                    .into_iter()
                    .map(|input| Ok(values.substitute_type(input.ty, predicate.substitution())?))
                    .collect::<Result<_, FactQueryError>>()?;

                Ok((predicate, parameters))
            })
            .collect()
    }

    /// Adds what the proofs of trusted conditions need to know about the types of a body.
    pub(super) fn with_trusted_types(
        &self,
        types: BodyTypes,
        analysis: &BodyAnalysis<'_>,
        clauses: &BodyClauses<'_>,
        callees: &KnownCallees,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BodyTypes, FactQueryError> {
        let pointer_free = self.pointer_free_types(types.described())?;

        let parameters =
            self.trusted_predicate_parameters(analysis.mir, clauses, analysis.predicates, callees, cancellation)?;

        self.check_unit(key, cancellation, |request| {
            types.with_trusted(request, pointer_free, parameters)
        })
    }

    /// Returns those of some types whose values lead to no raw memory.
    fn pointer_free_types(&self, types: &BTreeSet<TypeId>) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let mut pointers = TypeContents::raw_pointers();
        let mut free = BTreeSet::new();

        for ty in types {
            if !self.may_contain(*ty, &mut pointers)? {
                free.insert(*ty);
            }
        }

        Ok(free)
    }
}
