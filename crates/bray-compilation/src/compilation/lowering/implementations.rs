//! The check that the subject type of an implementation keeps what the trait requires of every value.

use std::collections::{BTreeMap, HashMap};

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::{
    BodyFacts, BodyLoans, BodyTerms, BorrowRules, Obligations, Postcondition, UnprovenValue,
    unproven_subject_diagnostics,
};
use bray_checker::{DeclaredUnitContext, SemanticUnitContext};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    ImplementationCoherenceQuery, ImplementationSymbolId, PredicateDomain, SelfTypeContext, SymbolQueryRequest,
};

use super::super::Compilation;
use super::clauses::OwnClauses;
use super::elaboration::BodyAnalysis;
use super::limited::BodyScope;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks that what the subject type of a trait implementation requires of its values proves what the trait
    /// requires of them.
    ///
    /// The proof is one for a body that gets a value and does nothing with it. All that it knows about the value is what
    /// every value of the type satisfies. The implementation has no errors of its own.
    pub(in crate::compilation) fn implementation_requirement_diagnostics(
        &self,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let coherence = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
            .map_err(binding_query_error)?;

        let application = coherence
            .value()
            .trait_application()
            .expect("an implementation without errors names its trait");

        let values = self.semantic_value_store()?;
        let application = values.trait_application_data(application);
        let declaration = application.definition().into();
        let required = self.declared_type_requirements(declaration, cancellation)?;

        if required.value().is_empty() {
            return Ok(DiagnosticBag::new());
        }

        let foreign = self.foreign_requirement_errors([declaration], cancellation)?;

        if foreign.has_errors() {
            return Ok(foreign);
        }

        let subject = coherence.value().subject();

        let ensures = required
            .value()
            .iter()
            .map(|requirement| {
                let condition = requirement
                    .condition()
                    .map(|condition| {
                        let condition = values.substitute_constant_term(condition, application.substitution())?;
                        let context = SelfTypeContext::Trait(application.definition());

                        values.substitute_contextual_self_in_constant_term(condition, context, subject)
                    })
                    .transpose()?;

                Ok(Postcondition {
                    condition,
                    trusted: requirement.domain() == PredicateDomain::Trusted,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(FactQueryError::SemanticValueStore)?;

        let symbols = self.symbol_graph()?;
        let owner = implementation.into_any();

        let anchor = symbols
            .declaration_syntax_anchor(owner)
            .expect("a source implementation keeps its declaration syntax");

        let name = symbols.symbol_key(owner).expect("a declared implementation has a key").clone();
        let source = self.bound_source(anchor)?;
        let key = BoundUnitKey::contract_clause(name, source).expect("a source declaration can have clauses");

        let mut own_clauses = OwnClauses {
            constraints: self.constraint_conditions(&key, cancellation)?,
            inputs: vec![subject],
            ensures,
            ..OwnClauses::default()
        };

        let held = self.held_thread_conditions(&own_clauses.inputs, cancellation)?;

        own_clauses.constraints.extend(held);

        let mir = bray_lowering::lower_empty_body(&key, self.mir_target()).map_err(FactQueryError::MirCapacity)?;
        let facts = BodyFacts::new(&mir);
        let loans = BodyLoans::new(&mir, &facts, values, BorrowRules::EMPTY_BODY);
        let terms = BodyTerms::new(&mir, &facts, values, &loans, &|_| None);
        let context = SemanticUnitContext::Constraint(DeclaredUnitContext::new(key.clone(), owner, owner));

        let analysis = BodyAnalysis {
            context: &context,
            mir: &mir,
            own: None,
            facts: &facts,
            loans: &loans,
            terms: &terms,
            predicates: &HashMap::new(),
            defaults: &BTreeMap::new(),
            scope: BodyScope::default(),
        };

        let (types, callees) = self.proof_types(&analysis, &mut own_clauses, false, None, cancellation)?;

        let clauses = own_clauses.as_body_clauses(false);

        let unproven = Obligations::new(&mir, &facts, &terms, values, clauses, types, &callees)
            .unproven_clauses()
            .map_err(FactQueryError::SemanticValueStore)?
            .postconditions
            .into_iter()
            .map(|postcondition| {
                let requirement = &required.value()[postcondition.clause];

                // The error shows the condition as the trait states it.
                UnprovenValue {
                    source: Some(source),
                    declaration,
                    condition: requirement.condition(),
                    trusted: requirement.domain() == PredicateDomain::Trusted,
                }
            })
            .collect::<Vec<_>>();

        Ok(unproven_subject_diagnostics(
            &self.checker_context_for(&key, cancellation)?,
            &unproven,
        )?)
    }
}
