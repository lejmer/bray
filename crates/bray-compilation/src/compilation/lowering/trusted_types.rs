use std::collections::{BTreeMap, BTreeSet, HashMap};

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{BodyClauses, BodyTypes, KnownCallees, PredicateCondition, trusted_predicates};
use bray_ir::{MirOperationKind, MirPredicateReference, MirUnit};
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
                    .map(|input| self.predicate_type(input.ty, predicate))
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
        cancellation: &CancellationToken,
    ) -> Result<BodyTypes, FactQueryError> {
        let pointer_free = self.types_without(types.described(), TypeContents::raw_pointers())?;
        let kept_by_const = self.types_without(types.described(), TypeContents::unshared_raw_pointers())?;

        let values = self.semantic_value_store()?;

        let mut reached = types
            .described()
            .iter()
            .map(|ty| values.unborrowed_type(*ty))
            .collect::<BTreeSet<_>>();

        let unchanged_through_shared = self.types_without(&reached, TypeContents::shared_changes())?;

        reached.extend(analysis.mir.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::Memory(memory) => memory.kind().stored_type(),
            _ => None,
        }));

        let mut plain = BTreeSet::new();

        for ty in reached {
            if self.is_plain_data(ty, cancellation)? {
                plain.insert(ty);
            }
        }

        let parameters =
            self.trusted_predicate_parameters(analysis.mir, clauses, analysis.predicates, callees, cancellation)?;

        let context = self.checker_context_for(analysis.context.key(), cancellation)?;

        Ok(types.with_trusted(
            (&context, analysis.context),
            [pointer_free, kept_by_const, unchanged_through_shared, plain],
            parameters,
        )?)
    }

    /// Returns those of some types that can't contain what a search looks for.
    pub(super) fn types_without(
        &self,
        types: &BTreeSet<TypeId>,
        mut contents: TypeContents,
    ) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let mut without = BTreeSet::new();

        for ty in types {
            if !self.may_contain(*ty, &mut contents)? {
                without.insert(*ty);
            }
        }

        Ok(without)
    }
}
