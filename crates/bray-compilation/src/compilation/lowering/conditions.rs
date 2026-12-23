//! The check of conditions that exist only at compile time.

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundOperator, BoundStructuredExpressionKind, BoundUnitKey, BoundUnitKind,
    OperatorTarget, SelectedOperation, SemanticSelection, StorageProjection,
};
use bray_checker::body::CompletionClauses;
use bray_checker::predicate_block_diagnostics;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_lowering::CompileTimeUnit;
use bray_symbols::{
    CallableSymbolId, CheckedConstraintKind, ConstantTermData, ConstantTermId, GenericConstraintTemplate,
    GenericConstraintsQuery, GenericDeclarationTemplateQuery, GenericOwnerId, PredicateDomain, SymbolQueryRequest,
    TypeId,
};
use bray_syntax::SyntaxKind;

use super::super::Compilation;
use super::super::generic_constraint::enclosing_header_constraints;
use super::borrows::TypeContents;
use super::clauses::OwnClauses;
use super::limited::BodyScope;
use crate::compilation::binder::{
    ContractOwner, binding_query_error, callable_clause_conditions, clause_header, clauses_in_force, static_groups,
    symbol_ancestry,
};
use crate::fact::{CancellationToken, FactQueryError};

/// What a postcondition builds on, besides what holds where its declaration starts.
pub(super) struct CompletionPremises {
    result: TypeId,
    established: Vec<ConstantTermId>,
    changeable: Vec<u32>,
}

impl CompletionPremises {
    pub(super) fn as_clauses(&self) -> CompletionClauses<'_> {
        CompletionClauses {
            result: self.result,
            established: &self.established,
            changeable: &self.changeable,
        }
    }
}

/// Returns the condition over constants that a constraint states. A constraint on types states none.
pub(super) fn constant_condition(constraint: &CheckedConstraintKind) -> Option<ConstantTermId> {
    match constraint {
        CheckedConstraintKind::Predicate(predicate) => predicate.condition(),
        CheckedConstraintKind::TraitSatisfaction { .. }
        | CheckedConstraintKind::TypeEquality { .. }
        | CheckedConstraintKind::Condition { .. } => None,
    }
}

impl Compilation {
    /// Returns the errors of the body check for a predicate, a constraint, a clause of a contract, or the initializer of a
    /// constant.
    ///
    /// Such a unit never runs, so its MIR serves only the check.
    pub(super) fn condition_errors(
        &self,
        unit: &CompileTimeUnit,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let key = unit.key();

        if unit.states_conditions() {
            if !self.condition_needs_check(key, cancellation)? {
                return Ok(DiagnosticBag::new());
            }

            let blocks = self.check_unit(key, cancellation, |request| Ok(predicate_block_diagnostics(request)))?;

            if !blocks.is_empty() {
                return Ok(blocks);
            }
        } else if !self.initializer_needs_check(key, cancellation)? {
            return Ok(DiagnosticBag::new());
        }

        let mir = match self.unchecked_mir(key, cancellation)? {
            Ok((mir, _)) => mir,
            Err(diagnostics) => return Ok(diagnostics),
        };

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

        Ok(self
            .elaborate_lowered_body(mir, key, storage.result().value(), cancellation)?
            .err()
            .unwrap_or_default())
    }

    /// Whether the check of a constant's initializer finds errors that nothing else reports. One with a term contains only
    /// what the evaluation can compute, and always ends. The evaluation doesn't end values, so the check finds an owner
    /// that the initializer leaves behind.
    pub(in crate::compilation) fn initializer_needs_check(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if !key.computes_constant() {
            return Ok(false);
        }

        let term = self.symbolic_constant_term_with_cancellation(key.clone(), cancellation)?;

        // Code that waits for generic arguments is a term too, but only names what runs.
        let runs_code = match term.result().value() {
            Some(term) => matches!(
                self.semantic_value_store()?.constant_term_data(*term),
                ConstantTermData::Code(_)
            ),
            None => true,
        };

        Ok(!term.result().diagnostics().has_errors() && (runs_code || self.uses_owner(key, cancellation)?))
    }

    /// Whether a condition does more than read its inputs and compare numbers, so the body check could reject it.
    fn condition_needs_check(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

        let reads_payload = storage.result().value().accesses().iter().any(|access| {
            access
                .projections()
                .iter()
                .any(|projection| matches!(projection, StorageProjection::ActiveUnionPayloadField { .. }))
        });

        let selections = expressions.result().value().selections();

        let observes = |(id, expression): (BoundExpressionId, &BoundExpression)| {
            let is_structured = match expression {
                BoundExpression::Structured(structured) => matches!(
                    structured.kind(),
                    BoundStructuredExpressionKind::Unit
                        | BoundStructuredExpressionKind::Absence
                        | BoundStructuredExpressionKind::Tuple
                        | BoundStructuredExpressionKind::Conditional
                        | BoundStructuredExpressionKind::PatternTest
                        | BoundStructuredExpressionKind::Condition
                ),
                BoundExpression::Literal(_)
                | BoundExpression::Name(_)
                | BoundExpression::PatternReference(_)
                | BoundExpression::Unary(_)
                | BoundExpression::Binary(_)
                | BoundExpression::MemberAccess(_)
                | BoundExpression::LeadingDotVariant(_)
                | BoundExpression::UnqualifiedVariant(_) => true,
                _ => false,
            };

            is_structured
                && match selections.expression(id) {
                    None => true,
                    Some(SemanticSelection::Operation(SelectedOperation::Operator {
                        target: OperatorTarget::BuiltIn(operator),
                        ..
                    })) => !is_restricted(*operator),
                    Some(_) => false,
                }
        };

        Ok(reads_payload || !bound.result().value().tree().expressions().all(observes))
    }

    /// Returns what holds where a clause of a contract is read: the requirements, the guards of the `when` groups around
    /// the clause, and the clauses of its own kind before it.
    pub(super) fn clause_premises(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<OwnClauses, FactQueryError> {
        let clause = key.source().syntax();

        let symbols = self.symbol_graph()?;

        let owner = symbols
            .symbol_for_key(key.declared_owner())
            .expect("a clause belongs to a declaration");

        let contract = match key.callable_type_header() {
            Some(header) => header.syntax(),
            None => symbols
                .declaration_syntax_anchor(owner)
                .expect("a clause in source belongs to a declaration in source"),
        };

        let (inputs, result) = if key.has_local_inputs() {
            let context = self.binding_context(cancellation)?;
            let header = clause_header(&context, key).map_err(binding_query_error)?.into_parts().0;

            (header.inputs, header.result)
        } else {
            let callable = CallableSymbolId::try_from_any(owner).expect("a callable has the contract");

            let (inputs, result) = self.declared_inputs(callable, cancellation)?;

            (inputs, Some(result))
        };

        let is_postcondition = clause.syntax_kind() == SyntaxKind::EnsuresClause;
        let mut requires = Vec::new();
        let mut established = Vec::new();

        let context = self.binding_context(cancellation)?;

        let static_groups =
            static_groups(&context, ContractOwner::of_unit(&context, key)).map_err(binding_query_error)?;

        for other in clauses_in_force(self.execution_declaration_node(contract)?, &static_groups, clause) {
            let is_before = other.range().start() < clause.range().start();

            match other.syntax_kind() {
                SyntaxKind::EnsuresClause if is_postcondition && is_before => {
                    established.extend(self.stated_conditions(key, other, cancellation)?);
                }
                // A requirement counts for every clause of another kind.
                SyntaxKind::RequiresClause if is_before || clause.syntax_kind() != SyntaxKind::RequiresClause => {
                    requires.extend(self.stated_conditions(key, other, cancellation)?);
                }
                SyntaxKind::WhenClause if other != clause => {
                    requires.extend(self.stated_conditions(key, other, cancellation)?);
                }
                _ => {}
            }
        }

        let completion = if is_postcondition && let Some(result) = result {
            let mut types = TypeContents::mutable_borrows();
            let mut changeable = Vec::new();

            for (position, ty) in (0..).zip(&inputs) {
                if self.may_contain(*ty, &mut types)? {
                    changeable.push(position);
                }
            }

            Some(CompletionPremises { result, established, changeable })
        } else {
            None
        };

        Ok(OwnClauses {
            promises: self.own_promises(key, None, BodyScope::default(), cancellation)?,
            inputs,
            requires,
            completion,
            ..OwnClauses::default()
        })
    }

    /// Returns the conditions over constants that hold in a unit, because the generic declarations around it require
    /// them. A constraint builds only on those before it.
    pub(super) fn constraint_conditions(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstantTermId>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let context = self.binding_context(cancellation)?;

        let own = symbols
            .symbol_for_key(key.declared_owner())
            .expect("a unit belongs to a declaration");

        let mut conditions = Vec::new();

        for symbol in symbol_ancestry(symbols, own) {
            let Some(owner) = GenericOwnerId::try_new(symbol) else {
                continue;
            };

            if key.kind() == BoundUnitKind::Constraint && symbol == own {
                let template = context
                    .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
                    .map_err(binding_query_error)?;

                for constraint in template.value().constraints() {
                    if let GenericConstraintTemplate::Source { unit, .. } = constraint
                        && unit.range().start() < key.source().syntax().range().start()
                    {
                        conditions.extend(self.unit_conditions(self.constraint_unit_key(own, *unit)?, cancellation)?);
                    }
                }
            } else {
                let constraints = context
                    .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
                    .map_err(binding_query_error)?;

                conditions.extend(
                    constraints
                        .value()
                        .constraints()
                        .iter()
                        .filter_map(|constraint| constant_condition(&constraint.kind())),
                );
            }
        }

        conditions.extend(
            enclosing_header_constraints(&context, own)?
                .iter()
                .filter_map(constant_condition),
        );

        Ok(conditions)
    }

    /// Returns the conditions over values that a clause of the same contract as `key` states.
    fn stated_conditions(
        &self,
        key: &BoundUnitKey,
        clause: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstantTermId>, FactQueryError> {
        self.unit_conditions(self.clause_key(key, clause)?, cancellation)
    }

    /// Returns the conditions over values that a clause or a constraint states.
    fn unit_conditions(
        &self,
        unit: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstantTermId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let entries = self.contract_clause_entries(unit, cancellation)?;

        let conditions =
            callable_clause_conditions(&context, entries.result().value(), boolean).map_err(binding_query_error)?;

        Ok(conditions
            .into_iter()
            .filter(|(_, _, domain)| *domain != PredicateDomain::Execution)
            .filter_map(|(_, condition, _)| condition)
            .collect())
    }

    /// Returns the unit of a clause of the contract that `key` belongs to.
    pub(super) fn clause_key(&self, key: &BoundUnitKey, clause: SyntaxAnchor) -> Result<BoundUnitKey, FactQueryError> {
        // A lambda and a callable type bind their clauses over the parameters of their own header.
        if key.kind() == BoundUnitKind::AnonymousCallable || key.callable_type_header().is_some() {
            return self.callable_clause_key(key, clause);
        }

        Ok(
            BoundUnitKey::contract_clause(key.declared_owner().clone(), self.bound_source(clause)?)
                .expect("a clause of a declaration has a unit"),
        )
    }
}

/// Whether an operator on integers is defined for some operands only.
const fn is_restricted(operator: BoundOperator) -> bool {
    matches!(
        operator,
        BoundOperator::Divide
            | BoundOperator::Remainder
            | BoundOperator::Exponentiate
            | BoundOperator::ShiftLeft
            | BoundOperator::ShiftRight
    )
}
