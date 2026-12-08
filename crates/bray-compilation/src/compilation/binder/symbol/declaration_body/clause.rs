use std::sync::Arc;

use bray_binder::{
    BindingQueryContext, BindingQueryError, PredicateClauseBindingContext, bind_predicate_clause_expressions,
};
use bray_bound_tree::{BoundExpressionId, BoundReferenceTarget, BoundSourceAnchor, BoundUnitId, BoundUnitKey};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{AnySymbolId, ConstantValueId, PredicateDomain, PredicateSemanticSummary};
use bray_syntax::{ExpressionSyntax, SyntaxNodeView};

use crate::compilation::Compilation;
use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// The normalized entries of one contract clause, over the inputs of the clause's unit.
#[derive(Debug, Hash)]
pub(in crate::compilation) struct ContractClauseEntries {
    /// The inputs that the conditions read, receiver first. A callable-type clause reads the
    /// callable's parameters in order.
    pub(in crate::compilation) inputs: Vec<BoundReferenceTarget>,
    /// The entries in source order. The guards of the `when` groups that enclose a callable-type
    /// clause come first.
    pub(in crate::compilation) entries: Vec<ContractClauseEntry>,
}

/// One normalized entry of a contract clause.
#[derive(Debug, Hash)]
pub(in crate::compilation) struct ContractClauseEntry {
    /// The checked condition expression, inside any trust or assertion wrapper.
    pub(in crate::compilation) expression: BoundExpressionId,
    pub(in crate::compilation) condition: bray_checker::ExecutionCondition,
    pub(in crate::compilation) domain: PredicateDomain,
    /// Whether the entry is a guard of a `when` group that encloses the clause.
    pub(in crate::compilation) guard: bool,
    /// The source of the assertion that forms the whole entry, if it is one.
    pub(in crate::compilation) assertion: Option<SyntaxAnchor>,
    /// Whether the entry is a valid assertion, with its explicit message, if any.
    pub(in crate::compilation) message: Option<Option<ConstantValueId>>,
}

impl ContractClauseEntry {
    /// Returns where the source states the assertion that forms the whole entry, if it is one.
    pub(in crate::compilation) fn assertion_span(&self) -> Option<bray_source::SourceSpan> {
        self.assertion
            .map(|assertion| bray_source::SourceSpan::new(assertion.source_id(), assertion.range()))
    }
}

/// Returns the normalized entries of the contract clause unit `key` with the diagnostics that
/// the binder reports for the clause: its own and, when it has no errors, those of its predicate
/// eligibility.
pub(super) fn checked_clause_entries(
    context: &CompilationBindingContext<'_>,
    key: BoundUnitKey,
) -> BindingQueryResult<(Arc<PublishedUnitResult<ContractClauseEntries>>, DiagnosticBag)> {
    let compilation = context.compilation();

    let entries = compilation
        .contract_clause_entries(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let mut diagnostics = entries.result().diagnostics().clone();

    if !diagnostics.has_errors() {
        let eligibility = compilation
            .check_predicate_eligibility(&key, context.cancellation)
            .map_err(super::super::binding::binder_error)?;

        diagnostics.add_range(eligibility);
    }

    Ok((entries, diagnostics))
}

impl Compilation {
    /// Returns the normalized entries of the contract clause unit `key` with the diagnostics of
    /// the clause and of its assertions. The unit is a declaration's contract clause, constraint
    /// or predicate definition, or a clause of a callable type or anonymous callable. Predicate
    /// eligibility depends on certified execution, which reads these entries, so the binder
    /// checks it separately.
    pub(in crate::compilation) fn contract_clause_entries(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<ContractClauseEntries>>, FactQueryError> {
        self.unit_query(
            &self.state.contract_clause_entries,
            CompilationFactKey::ContractClauseEntries(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| Ok((self.normalized_contract_clause(&key, cancellation)?, Box::new([]))),
        )
    }

    /// Returns the unit of the clause `clause` of the anonymous callable or callable type that
    /// `owner` names. A callable-type clause unit names its callable type.
    pub(in crate::compilation) fn callable_clause_key(
        &self,
        owner: &BoundUnitKey,
        clause: SyntaxAnchor,
    ) -> Result<BoundUnitKey, FactQueryError> {
        Ok(BoundUnitKey::callable_type_clause(
            owner.declared_owner().clone(),
            owner.callable_type_header().unwrap_or_else(|| owner.source()),
            self.bound_source(clause)?,
        ))
    }

    fn normalized_contract_clause(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ContractClauseEntries>, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;
        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

        let (bound, semantics) = (bound.result(), semantics.result());

        let (bray_bound_tree::BoundUnitRoot::ExpressionSequence(_) | bray_bound_tree::BoundUnitRoot::Expression(_)) =
            bound.value().root()
        else {
            panic!("contract clause unit {key:?} has unexpected root {:?}", bound.value().root());
        };

        let mut diagnostics = DiagnosticBag::merged_all([
            bound.diagnostics(),
            semantics.diagnostics(),
            storage.result().diagnostics(),
            body.result().diagnostics(),
        ]);

        let inputs = self.execution_unit_inputs(key, cancellation)?;

        let mut constants =
            self.execution_constant_inputs(bound.value(), semantics.value(), cancellation, &mut diagnostics)?;

        let predicates = self.execution_predicate_inputs(semantics.value(), cancellation, &mut diagnostics)?;

        // A callable-type clause names its parameters as inputs and binds the guards of its `when`
        // groups first. A declaration clause reads its inputs through its storage plan.
        let (storage, guards) = match key.callable_type_header() {
            Some(header) => {
                constants.extend(inputs.iter().map(|reference| {
                    let place = bray_checker::ExecutionPlace::from(*reference);

                    let condition = bray_checker::ExecutionCondition::new(bray_checker::ExecutionConditionKind::Input(
                        bray_checker::ValueName::initial(&place),
                    ));

                    (place, condition)
                }));

                let syntax = self.execution_declaration_node(header.syntax())?;
                let guards = super::callable_type::callable_clause_guards(syntax, bound.value(), key.source().syntax());

                (None, guards)
            }
            None => (
                Some((storage.result().value(), body.result().value().storage_flow())),
                std::collections::BTreeSet::new(),
            ),
        };

        let normalized = bray_checker::predicate_conditions_with_inputs(
            bound.value(),
            semantics.value(),
            patterns.result().value(),
            self.semantic_value_store()?,
            self.available_compiler_known_symbols(),
            &constants,
            storage,
            Some(&predicates),
        )?;

        let context = self.binding_context(cancellation)?;
        let mut entries = Vec::with_capacity(normalized.len());

        for entry in normalized {
            let message =
                super::shared::contract_assertion(&context, bound.value(), semantics.value(), &entry, &mut diagnostics)
                    .map_err(crate::compilation::binder::binding_query_error)?;

            let assertion = entry.assertion.map(|assertion| {
                bound
                    .value()
                    .view()
                    .expression(assertion)
                    .expect("normalized contract assertion retains its expression")
                    .origin()
                    .source_anchor()
                    .syntax()
            });

            entries.push(ContractClauseEntry {
                guard: guards.contains(&entry.expression),
                expression: entry.expression,
                condition: entry.condition,
                domain: entry.domain,
                assertion,
                message,
            });
        }

        Ok(DiagnosticResult::new(ContractClauseEntries { inputs, entries }, diagnostics))
    }
}

/// Checks a predicate sequence through the shared binder, checker and condition normalization.
pub(in crate::compilation::binder::symbol) fn checked_bound_predicates(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    clause: SyntaxNodeView<'_>,
    expressions: Vec<ExpressionSyntax>,
    kind: PredicateClauseBindingContext,
) -> BindingQueryResult<DiagnosticResult<Vec<PredicateSemanticSummary>>> {
    let compilation = context.compilation();

    let owner_key = context
        .symbols()
        .symbol_key(owner)
        .expect("checked predicate owner has a semantic identity");

    let source = BoundSourceAnchor::new(bray_declarations::SyntaxAnchor::from_node(&clause), clause.source().version());

    // The bound unit retains its immutable declaration identity independently.
    let key = match kind {
        PredicateClauseBindingContext::GenericConstraint => BoundUnitKey::constraint(owner_key.clone(), source),
        PredicateClauseBindingContext::CallableContract(_) => BoundUnitKey::contract_clause(owner_key.clone(), source),
    }
    .expect("checked declaration owns its predicate clause");

    let computation = bind_predicate_clause_expressions(context, BoundUnitId::new(0), key, expressions)
        .map_err(crate::compilation::unit::map_binding_error)
        .map_err(super::super::binding::binder_error)?;

    let bound = computation.result().value();
    let declared = crate::compilation::binder::bind_declared_value_type_templates(context, bound)?;

    let ((semantics, patterns), mut diagnostics) =
        super::shared::checked_bound_contract(context, bound, declared.value(), Some(clause))?.into_parts();

    diagnostics.add_range(declared.into_parts().1);

    let constants = compilation
        .execution_constant_inputs(bound, &semantics, context.cancellation, &mut diagnostics)
        .map_err(super::super::binding::binder_error)?;

    let predicate_definitions = compilation
        .execution_predicate_inputs(&semantics, context.cancellation, &mut diagnostics)
        .map_err(super::super::binding::binder_error)?;

    let normalized = bray_checker::predicate_conditions_with_inputs(
        bound,
        &semantics,
        &patterns,
        context.semantic_values(),
        compilation.available_compiler_known_symbols(),
        &constants,
        None,
        Some(&predicate_definitions),
    )
    .map_err(BindingQueryError::SemanticValue)?;

    let inputs = compilation
        .execution_callable_inputs(owner, context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let boolean = compilation
        .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
        .map_err(super::super::binding::binder_error)?;

    let dependency = context
        .semantic_values()
        .empty_dependency_contract_template()
        .map_err(BindingQueryError::SemanticValue)?;

    let predicates = normalized
        .into_iter()
        .map(|entry| {
            bray_checker::execution_condition_term(context.semantic_values(), &entry.condition, &inputs, boolean)
                .map(|term| PredicateSemanticSummary::new(dependency).with_condition(term, entry.domain))
                .map_err(BindingQueryError::SemanticValue)
        })
        .collect::<BindingQueryResult<Vec<_>>>()?;

    Ok(DiagnosticResult::new(
        predicates,
        diagnostics.merged(computation.result().diagnostics()),
    ))
}
