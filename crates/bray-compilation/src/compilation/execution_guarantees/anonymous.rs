use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundReferenceTarget, BoundUnitKey, BoundUnitRoot};
use bray_checker::ExecutionCondition;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;

use crate::compilation::{Compilation, binder};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn execution_unit_inputs(
        &self,
        owner: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<BoundReferenceTarget>, FactQueryError> {
        if owner.callable_type_header().is_some() {
            let bound = self.bound_unit_with_cancellation(owner.clone(), cancellation)?;

            let mut parameters = bound
                .result()
                .value()
                .local_symbols()
                .bindings()
                .iter()
                .filter_map(|binding| {
                    binding
                        .key()
                        .ordinal()
                        .map(|ordinal| (ordinal, BoundReferenceTarget::Local(binding.id().into())))
                })
                .collect::<Vec<_>>();

            parameters.sort_by_key(|(ordinal, _)| *ordinal);

            return Ok(parameters
                .into_iter()
                .map(|(_, reference)| reference)
                .collect());
        }

        if owner.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
            return Ok(self
                .default_template_inputs(owner, cancellation)?
                .into_iter()
                .filter_map(|input| input.target)
                .collect());
        }

        if owner.kind() != bray_bound_tree::BoundUnitKind::AnonymousCallable {
            let symbol = self
                .symbol_graph()?
                .symbol_for_key(owner.declared_owner())
                .expect("checked unit retains its declaration owner");

            return self.execution_callable_inputs(symbol, cancellation);
        }

        let bound = self.bound_unit_with_cancellation(owner.clone(), cancellation)?;

        let BoundUnitRoot::AnonymousCallable { callable, .. } = bound.result().value().root()
        else {
            panic!("anonymous contract owner retains its own callable root");
        };

        Ok(bound
            .result()
            .value()
            .local_symbols()
            .anonymous_callable(callable)
            .expect("anonymous body owns its parameter identities")
            .parameters()
            .iter()
            .map(|parameter| BoundReferenceTarget::Local((*parameter).into()))
            .collect())
    }

    /// Mentions of the owner's inputs in one postcondition entry, in the owner's reference space.
    pub(super) fn postcondition_input_references(
        &self,
        owner: &BoundUnitKey,
        anchor: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bray_checker::PostconditionInputReference>, FactQueryError> {
        let source = self.bound_source(anchor)?;

        // An anonymous callable binds its clauses over the parameters of its own header.
        let clause = if owner.kind() == bray_bound_tree::BoundUnitKind::AnonymousCallable {
            BoundUnitKey::callable_type_clause(owner.declared_owner().clone(), owner.source(), source)
        } else {
            BoundUnitKey::contract_clause(owner.declared_owner().clone(), source)
                .expect("a declared postcondition entry has a contract clause unit")
        };

        let bound = self.bound_unit_with_cancellation(clause.clone(), cancellation)?;
        let clause_inputs = self.execution_unit_inputs(&clause, cancellation)?;
        let owner_inputs = self.execution_unit_inputs(owner, cancellation)?;
        let syntax = self.syntax_tree();

        let references = bound.result().value().tree().expressions().filter_map(|(_, expression)| {
            let bray_bound_tree::BoundExpression::Name(name) = expression else { return None; };

            let bray_bound_tree::BoundNodeOrigin::Source(origin) = name.origin() else { return None; };

            // An anonymous callable's clause unit binds its `when` guards first. They read the
            // inputs at entry, so only mentions inside the entry itself count.
            if !anchor.range().contains_range(origin.syntax().range()) {
                return None;
            }

            let index = clause_inputs.iter().position(|input| *input == name.target())?;
            let name_anchor = origin.syntax();

            let node = syntax
                .find_node(
                    name_anchor.source_id(),
                    name_anchor.syntax_kind(),
                    name_anchor.full_range(),
                    name_anchor.is_recovered(),
                )
                .expect("a bound source name retains its syntax");

            // A selection path such as `item.count` binds its leading name to the input.
            let token = node.tokens().find(bray_syntax::SyntaxToken::is_present)
                .expect("a bound source name has its name token");

            Some(bray_checker::PostconditionInputReference {
                input: owner_inputs[index],
                source: SourceSpan::new(name_anchor.source_id(), token.range()),
            })
        });

        Ok(references.collect())
    }

    /// Normalizes the selected clauses of an anonymous callable or callable type like those of a
    /// declaration. Each guard is its own entry, and each asserted entry carries its own span.
    pub(super) fn callable_predicate_condition_inputs(
        &self,
        owner: &BoundUnitKey,
        anchors: &[SyntaxAnchor],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<super::condition::DomainPostcondition>>, FactQueryError> {
        let references = self.execution_unit_inputs(owner, cancellation)?;
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let lexical_owner = context
            .symbols()
            .symbol_for_key(owner.declared_owner())
            .expect("callable clause retains its lexical declaration");

        let header = owner
            .callable_type_header()
            .map_or_else(|| owner.source().syntax(), |header| header.syntax());

        let syntax = self.execution_declaration_node(header)?;

        let mut conditions = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        for anchor in anchors {
            let (clause, clause_diagnostics) =
                binder::callable_clause_entries(&context, lexical_owner, syntax, *anchor)
                    .map_err(binder::binding_query_error)?
                    .into_parts();

            let span = SourceSpan::new(anchor.source_id(), anchor.range());

            if clause_diagnostics.has_errors() {
                conditions.push((
                    ExecutionCondition::unknown(),
                    bray_symbols::PredicateDomain::Value,
                    span,
                ));

                diagnostics.add_range(clause_diagnostics);

                continue;
            }

            // The guards of the clause's groups are conditions of its domain.
            for entry in clause.entries.iter().filter(|entry| !entry.guard) {
                // The clause unit's inputs are the callable's parameters in the same order.
                let condition = bray_checker::execution_condition_term(
                    values,
                    &entry.condition,
                    &clause.inputs,
                    boolean,
                )?
                .map(|term| bray_checker::execution_condition_from_term(values, term, &references))
                .transpose()?
                .unwrap_or_else(ExecutionCondition::unknown);

                conditions.push((condition, entry.domain, entry.assertion.unwrap_or(span)));
            }

            diagnostics.add_range(clause_diagnostics);
        }

        Ok(DiagnosticResult::new(conditions, diagnostics))
    }
}
