use std::sync::Arc;

use bray_binder::{
    BindingQueryContext, BindingQueryError, PredicateClauseBindingContext, bind_predicate_clause_expressions,
};
use bray_bound_tree::{BoundExpressionId, BoundReferenceTarget, BoundSourceAnchor, BoundUnitId, BoundUnitKey};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{AnySymbolId, ConstantValueId, PredicateDomain, PredicateSemanticSummary};
use bray_syntax::{ExpressionSyntax, RequiresClauseSyntax, SyntaxNodeView};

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

impl Compilation {
    /// Returns the normalized entries of the contract clause unit `key` with the diagnostics of
    /// the clause and of its assertions. The unit is a declaration's contract clause, constraint
    /// or predicate definition, or a clause of a callable type or anonymous callable.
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

        let context = self.binding_context(cancellation)?;

        // A predicate body is itself a condition, so its trusted parts need no prefix.
        if key.kind() != bray_bound_tree::BoundUnitKind::PredicateDefinition {
            unmarked_trusted_predicates(&context, bound.value(), semantics.value(), &predicates, &mut diagnostics)
                .map_err(crate::compilation::binder::binding_query_error)?;
        }

        // A clause that owns its inputs names them. The clause of a declared callable reads them through its storage
        // plan.
        let storage = if key.has_local_inputs() {
            constants.extend(named_inputs(&inputs));

            None
        } else {
            Some((storage.result().value(), body.result().value().storage_flow()))
        };

        // The clause of a callable type binds the guards of its `when` groups first.
        let guards = match key.callable_type_header() {
            Some(header) => {
                let syntax = self.execution_declaration_node(header.syntax())?;

                super::callable_type::callable_clause_guards(syntax, bound.value(), key.source().syntax())
            }
            None => std::collections::BTreeSet::new(),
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

/// Reports each call of a predicate declared `trusted` that a contract clause makes without `trusted` in front of it.
fn unmarked_trusted_predicates(
    context: &CompilationBindingContext<'_>,
    unit: &bray_bound_tree::BoundUnit,
    semantics: &bray_bound_tree::CheckedExpressionSemantics,
    predicates: &std::collections::BTreeMap<bray_symbols::PredicateInstanceData, bray_checker::PredicateConditionInput>,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    use bray_bound_tree::{
        AnyBoundNodeId, BoundExpression, BoundStructuredExpressionKind, BoundWalkControl, BoundWalkEvent,
        SemanticSelection,
    };

    use bray_diagnostics::{
        Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
        DiagnosticNote, DiagnosticNoteKind, SeverityKind,
    };

    let roots = match unit.root() {
        bray_bound_tree::BoundUnitRoot::Expression(expression) => vec![expression],
        bray_bound_tree::BoundUnitRoot::ExpressionSequence(block) => unit
            .view()
            .block(block)
            .expect("a clause keeps its entries")
            .items()
            .iter()
            .filter_map(|item| item.expression())
            .collect(),
        root => panic!("contract clause {:?} has unexpected root {root:?}", unit.key()),
    };

    let mut unmarked = Vec::new();

    for expression in roots {
        bray_bound_tree::walk_bound_unit_view(unit.view(), expression, |event| {
            let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
                return BoundWalkControl::Continue;
            };

            if matches!(unit.view().expression(expression), Some(BoundExpression::Structured(operation))
                if operation.kind() == BoundStructuredExpressionKind::TrustBoundary)
            {
                return BoundWalkControl::SkipChildren;
            }

            let predicate = match semantics.selections().expression(expression) {
                // An execution requirement such as `main_thread_execution()` is a condition of its own kind.
                Some(SemanticSelection::Call(call))
                    if call
                        .implementation_hook()
                        .is_some_and(bray_compiler_known::ImplementationHook::is_execution_requirement) =>
                {
                    None
                }
                Some(SemanticSelection::Call(call)) => match call.target() {
                    bray_bound_tree::BoundCallableTarget::Predicate(predicate) => Some(predicate),
                    _ => None,
                },
                Some(SemanticSelection::Predicate(predicate)) => Some(bray_symbols::PredicateInstanceData::new(
                    predicate.predicate(),
                    predicate.substitution(),
                )),
                _ => None,
            };

            if let Some(predicate) = predicate
                && predicates
                    .get(&predicate)
                    .is_some_and(|input| input.domain() == PredicateDomain::Trusted)
            {
                unmarked.push((expression, predicate));
            }

            BoundWalkControl::Continue
        });
    }

    let node = |expression| {
        let origin = unit
            .view()
            .expression(expression)
            .expect("a walked expression belongs to its unit")
            .origin();

        super::super::surface::syntax_node_for_anchor(context, origin.source_anchor().syntax())
    };

    for (expression, predicate) in unmarked {
        // A built-in condition and a predicate whose body uses trusted parts are trusted too, but only a predicate
        // declared `trusted` needs the prefix.
        let signature = bray_binder::SymbolQueryProvider::resolve_symbol_query(
            context,
            bray_symbols::SymbolQueryRequest::<bray_symbols::PredicateSignatureTemplateQuery>::new(
                predicate.definition(),
            ),
        )?;

        if !signature.value().is_trusted() {
            continue;
        }

        // The span reaches from the predicate's name to the end of its arguments.
        let call = node(expression)?;

        let start = match unit.view().expression(expression) {
            Some(BoundExpression::Call(call)) => node(call.callee())?.range().start(),
            _ => call.range().start(),
        };

        let span = bray_source::SourceSpan::new(
            call.source().source_id(),
            bray_source::TextRange::new(start, call.range().end()),
        );

        let name = context
            .member_name(predicate.definition().into_any())?
            .expect("a selected predicate has a name");

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::new(span.start().bytes()),
                DiagnosticKind::CheckingTrustedPredicateNotMarked,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
            .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&name)))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::MarkTrustedPredicate)),
        );
    }

    Ok(())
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

    let has_local_inputs = key.has_local_inputs();

    let computation = if has_local_inputs {
        let requirement = clause
            .cast::<RequiresClauseSyntax>()
            .expect("a clause whose inputs are its own is a type's requirement");

        super::clause_inputs::bind_type_requirement(context, BoundUnitId::new(0), key, &requirement)
    } else {
        bind_predicate_clause_expressions(context, BoundUnitId::new(0), key, expressions)
    }
    .map_err(crate::compilation::unit::map_binding_error)
    .map_err(super::super::binding::binder_error)?;

    let bound = computation.result().value();
    let declared = crate::compilation::binder::bind_declared_value_type_templates(context, bound)?;

    let ((semantics, patterns), mut diagnostics) =
        super::shared::checked_bound_contract(context, bound, declared.value(), Some(clause))?.into_parts();

    diagnostics.add_range(declared.into_parts().1);

    let mut constants = compilation
        .execution_constant_inputs(bound, &semantics, context.cancellation, &mut diagnostics)
        .map_err(super::super::binding::binder_error)?;

    let inputs = if has_local_inputs {
        let inputs = crate::compilation::execution_guarantees::local_unit_inputs(bound);

        constants.extend(named_inputs(&inputs));

        inputs
    } else {
        compilation
            .execution_callable_inputs(owner, context.cancellation)
            .map_err(super::super::binding::binder_error)?
    };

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

/// Names the inputs that a clause owns, so that its conditions read them as they were when the clause applies.
fn named_inputs(
    inputs: &[BoundReferenceTarget],
) -> impl Iterator<Item = (bray_checker::ExecutionPlace, bray_checker::ExecutionCondition)> + '_ {
    inputs.iter().map(|reference| {
        let place = bray_checker::ExecutionPlace::from(*reference);

        let condition = bray_checker::ExecutionCondition::new(bray_checker::ExecutionConditionKind::Input(
            bray_checker::ValueName::initial(&place),
        ));

        (place, condition)
    })
}
