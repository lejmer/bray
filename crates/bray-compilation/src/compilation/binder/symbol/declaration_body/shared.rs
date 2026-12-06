use crate::compilation::binder::{
    BindingQueryResult, semantic_contract_binding_error as binding_contract,
};
use bray_binder::{BindingQueryContext, BindingQueryError};
use bray_bound_tree::{
    BoundUnit, BoundUnitKey, BoundUnitRoot, CheckedBodySemantics, CheckedExpressionSemantics,
    SemanticSelection, StoragePlan,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{CallableExecutionRequirement, DependencyContractTemplateId, TypeId};

use super::dependency::portable_dependency_contract;
use crate::compilation::binder::CompilationBindingContext;
use crate::fact::PublishedUnitResult;

pub(super) fn checked_bound_contract(
    context: &CompilationBindingContext<'_>,
    bound: &BoundUnit,
    declared: &bray_bound_tree::DeclaredValueTypeTemplates,
    syntax: Option<bray_syntax::SyntaxNodeView<'_>>,
) -> BindingQueryResult<
    bray_diagnostics::DiagnosticResult<(
        CheckedExpressionSemantics,
        bray_bound_tree::CheckedPatterns,
    )>,
> {
    use bray_checker::{ExpressionSemanticChecker, PatternChecker};

    let compilation = context.compilation();

    let candidates =
        crate::compilation::unit::expression_candidates_in_syntax(context, bound, syntax)
            .map_err(super::super::binding::binder_error)?;

    let checker = compilation
        .checker_context(context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let semantic = bray_checker::semantic_unit_context(context.symbols(), bound);
    let mut request = bray_checker::CheckerUnitView::new(bound, &semantic, &checker);

    if let Some(syntax) = syntax {
        request = request.with_source_snapshot(syntax.source());
    }

    let operations =
        crate::compilation::operation::operation_expressions(context, bound, context.cancellation)
            .map_err(super::super::binding::binder_error)?;

    let mut resolutions = Vec::new();

    loop {
        let operation_input = crate::compilation::operation::selection_type_input(&resolutions);

        let checked = crate::compilation::checker::checker_result(
            bray_checker::DefaultExpressionSemanticChecker.check_expression_semantics(
                request,
                declared,
                &[],
                candidates.value(),
                &bray_checker::PatternCheckInput::new(),
                &operation_input,
            ),
        )
        .map_err(super::super::binding::binder_error)?;

        let ((types, selections, literals), diagnostics) = checked.into_parts();

        let semantics = CheckedExpressionSemantics::try_new(types, selections, literals)
            .expect("contract expression semantics describe the supplied bound unit");

        let (next, operation_diagnostics) = compilation
            .semantic_selection_inputs(
                bound.key(),
                bound,
                &semantics,
                &operations,
                &resolutions,
                context.cancellation,
            )
            .map_err(super::super::binding::binder_error)?;

        if next == resolutions {
            let (patterns, pattern_diagnostics) = crate::compilation::checker::checker_result(
                bray_checker::DefaultPatternChecker.check_patterns(
                    request,
                    semantics.types(),
                    &bray_checker::PatternCheckInput::new(),
                ),
            )
            .map_err(super::super::binding::binder_error)?
            .into_parts();

            return Ok(bray_diagnostics::DiagnosticResult::new(
                (semantics, patterns),
                DiagnosticBag::merged_all([
                    &diagnostics,
                    &pattern_diagnostics,
                    candidates.diagnostics(),
                    &operation_diagnostics,
                ]),
            ));
        }

        resolutions = next;
    }
}

pub(in crate::compilation) struct CheckedSourceExpression {
    pub(in crate::compilation) result: TypeId,
    pub(in crate::compilation) dependency_contract: DependencyContractTemplateId,
    pub(in crate::compilation) result_dependencies: DependencyContractTemplateId,
    pub(in crate::compilation) diagnostics: DiagnosticBag,
    pub(in crate::compilation) is_recovered: bool,
}

pub(in crate::compilation::binder::symbol) struct CheckedSourcePredicateSequence {
    pub(in crate::compilation::binder::symbol) predicates:
        Vec<bray_symbols::PredicateSemanticSummary>,
    pub(in crate::compilation::binder::symbol) execution_requirements:
        Vec<CallableExecutionRequirement>,
    pub(in crate::compilation::binder::symbol) diagnostics: DiagnosticBag,
}

pub(in crate::compilation) fn checked_source_expression(
    context: &CompilationBindingContext<'_>,
    key: BoundUnitKey,
) -> BindingQueryResult<CheckedSourceExpression> {
    let compilation = context.compilation();

    let bound = compilation
        .bound_unit_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let BoundUnitRoot::Expression(root) = bound.result().value().root() else {
        panic!(
            "checked expression unit {key:?} has unexpected root {:?}",
            bound.result().value().root()
        );
    };

    let semantics = compilation
        .expression_semantics_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let storage = compilation
        .storage_plan_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let body = compilation
        .body_semantics_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let result = semantics
        .result()
        .value()
        .types()
        .expression(root)
        .ok_or_else(|| {
            binding_contract(
                crate::compilation::SemanticQueryContext::Expression {
                    unit: key.clone(),
                    expression: root,
                },
                crate::compilation::SemanticQueryViolation::Missing(
                    crate::compilation::SemanticDataKind::Type,
                ),
            )
        })?;

    let expression = bound
        .result()
        .value()
        .view()
        .expression(root)
        .ok_or_else(|| {
            binding_contract(
                crate::compilation::SemanticQueryContext::Unit(key.clone()),
                crate::compilation::SemanticQueryViolation::MissingBoundNode(root.into()),
            )
        })?;

    let dependencies = body.result().value().dependencies();

    let contract = dependencies
        .expression(root)
        .and_then(|contract| dependencies.contract(contract))
        .unwrap_or_else(|| {
            panic!("checked expression {root:?} in {key:?} retains its dependency contract")
        });

    let dependency_contract =
        portable_dependency_contract(context, storage.result().value(), contract)?;

    let returned =
        super::super::result_dependencies::expression_result_dependencies(context, &key)?;

    let diagnostics = checked_source_diagnostics(&bound, &semantics, &storage, &body)
        .merged(returned.diagnostics());

    Ok(CheckedSourceExpression {
        result: result.ty(),
        dependency_contract,
        result_dependencies: *returned.value(),
        diagnostics,
        is_recovered: expression.is_recovered()
            || result.is_recovered()
            || dependencies.is_recovered(),
    })
}

pub(in crate::compilation::binder::symbol) fn checked_source_predicate_sequence(
    context: &CompilationBindingContext<'_>,
    key: BoundUnitKey,
) -> BindingQueryResult<CheckedSourcePredicateSequence> {
    let compilation = context.compilation();

    let bound = compilation
        .bound_unit_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let (BoundUnitRoot::ExpressionSequence(_) | BoundUnitRoot::Expression(_)) =
        bound.result().value().root()
    else {
        panic!(
            "checked predicate unit {key:?} has unexpected root {:?}",
            bound.result().value().root()
        );
    };

    let semantics = compilation
        .expression_semantics_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let storage = compilation
        .storage_plan_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let body = compilation
        .body_semantics_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let dependencies = body.result().value().dependencies();

    let owner = context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .expect("checked predicate clause must retain its declaration owner");

    let inputs = compilation
        .execution_callable_inputs(owner, context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let boolean = compilation
        .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
        .map_err(super::super::binding::binder_error)?;

    let mut diagnostics = checked_source_diagnostics(&bound, &semantics, &storage, &body);

    if !diagnostics.has_errors() {
        let eligibility = compilation
            .check_predicate_eligibility(&key, context.cancellation)
            .map_err(super::super::binding::binder_error)?;

        diagnostics.add_range(eligibility);
    }

    let constants = compilation
        .execution_constant_inputs(
            bound.result().value(),
            semantics.result().value(),
            context.cancellation,
            &mut diagnostics,
        )
        .map_err(super::super::binding::binder_error)?;

    let patterns = compilation
        .patterns_with_cancellation(key.clone(), context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let predicate_definitions = compilation
        .execution_predicate_inputs(
            semantics.result().value(),
            context.cancellation,
            &mut diagnostics,
        )
        .map_err(super::super::binding::binder_error)?;

    let normalized = bray_checker::predicate_conditions_with_inputs(
        bound.result().value(),
        semantics.result().value(),
        patterns.result().value(),
        context.semantic_values(),
        compilation.available_compiler_known_symbols(),
        &constants,
        Some((
            storage.result().value(),
            body.result().value().storage_flow(),
        )),
        Some(&predicate_definitions),
    )
    .map_err(|error| BindingQueryError::Binding(bray_binder::BindingError::SemanticValue(error)))?;

    let mut predicates = Vec::new();
    let mut execution_requirements = Vec::new();

    for entry in normalized {
        let assertion = contract_assertion(
            context,
            bound.result().value(),
            semantics.result().value(),
            &entry,
            &mut diagnostics,
        )?;

        let bray_checker::PredicateEntry { expression, condition, domain, .. } = entry;

        let contract = dependencies
            .expression(expression)
            .and_then(|contract| dependencies.contract(contract));

        let Some(contract) = contract else {
            panic!("checked predicate {expression:?} in {key:?} retains its dependency contract");
        };

        let dependency = portable_dependency_contract(context, storage.result().value(), contract)?;

        let term = bray_checker::execution_condition_term(
            context.semantic_values(),
            &condition,
            &inputs,
            boolean,
        )
        .map_err(|error| {
            BindingQueryError::Binding(bray_binder::BindingError::SemanticValue(error))
        })?;

        predicates.push(
            bray_symbols::PredicateSemanticSummary::new(dependency)
                .with_condition(term, domain)
                .with_assertion(assertion),
        );

        if let Some(requirement) = execution_requirement(
            semantics
                .result()
                .value()
                .selections()
                .expression(expression),
        ) {
            execution_requirements.push(requirement);
        }
    }

    Ok(CheckedSourcePredicateSequence {
        predicates,
        execution_requirements,
        diagnostics,
    })
}

/// Returns the explicit message of a contract assertion, `Some(None)` for an assertion without
/// one and `None` for an entry that isn't a valid assertion. Only the report of a failed check
/// names the condition of an assertion without a message.
pub(in crate::compilation::binder::symbol) fn contract_assertion(
    context: &CompilationBindingContext<'_>,
    bound: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    entry: &bray_checker::PredicateEntry,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<Option<Option<bray_symbols::ConstantValueId>>> {
    use bray_bound_tree::{BoundExpression, BoundLiteralKind, BoundStructuredExpressionKind};

    use bray_diagnostics::{
        Diagnostic, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, SeverityKind,
    };

    let Some(assertion) = entry.assertion else {
        return Ok(None);
    };

    let source = |expression| {
        let origin = bound.view().expression(expression).expect("checked contract entry retains its expressions").origin();

        super::super::surface::syntax_node_for_anchor(context, origin.source_anchor().syntax())
    };

    let Some(BoundExpression::Structured(structured)) = bound.view().expression(assertion) else {
        panic!("contract assertion {assertion:?} retains its assertion expression");
    };

    let message = structured.operands().get(1).copied();

    let literal = message.filter(|message| matches!(bound.view().expression(*message),
        Some(BoundExpression::Literal(literal)) if literal.kind() == BoundLiteralKind::String));

    let uncheckable = match entry.domain {
        bray_symbols::PredicateDomain::Value => None,
        bray_symbols::PredicateDomain::Trusted => Some(bray_diagnostics::DiagnosticUncheckableCondition::Trusted),
        bray_symbols::PredicateDomain::Execution => {
            Some(bray_diagnostics::DiagnosticUncheckableCondition::ExecutionRequirement)
        }
    };

    let failure = if let Some(condition) = uncheckable {
        Some((
            DiagnosticKind::CheckingContractAssertionNotCheckable,
            DiagnosticLabelKind::UncheckableContractAssertion,
            assertion,
            Some(bray_diagnostics::DiagnosticArg::uncheckable_condition(condition)),
        ))
    } else {
        message.filter(|message| literal.is_none() && !matches!(bound.view().expression(*message),
            Some(BoundExpression::Structured(absent)) if absent.kind() == BoundStructuredExpressionKind::Absence))
            .map(|message| {
                (
                    DiagnosticKind::CheckingContractAssertionMessageNotLiteral,
                    DiagnosticLabelKind::ContractAssertionMessage,
                    message,
                    None,
                )
            })
    };

    if let Some((kind, label, expression, argument)) = failure {
        let node = source(expression)?;
        let span = bray_source::SourceSpan::new(node.source().source_id(), node.range());

        let diagnostic = Diagnostic::new(DiagnosticId::new(span.start().bytes()), kind, SeverityKind::Error)
            .with_primary_span(span);

        // The uncheckable condition names its cause in the message and in the label.
        diagnostics.add(match argument {
            Some(argument) => diagnostic
                .with_arg(argument.clone())
                .with_label(DiagnosticLabel::primary(label, span).with_arg(argument)),
            None => diagnostic.with_label(DiagnosticLabel::primary(label, span)),
        });

        return Ok(None);
    }

    // An invalid literal has no value and already reports its own error.
    Ok(Some(literal.and_then(|literal| semantics.literals().expression(literal))))
}

fn execution_requirement(
    selection: Option<&SemanticSelection>,
) -> Option<CallableExecutionRequirement> {
    let SemanticSelection::Call(call) = selection? else {
        return None;
    };

    if !call.implementation_hook()?.is_execution_requirement() {
        return None;
    }

    let bray_bound_tree::BoundCallableTarget::Predicate(instance) = call.target() else {
        return None;
    };

    Some(CallableExecutionRequirement::new(
        instance.definition().into_any(),
    ))
}

fn checked_source_diagnostics(
    bound: &PublishedUnitResult<BoundUnit>,
    semantics: &PublishedUnitResult<CheckedExpressionSemantics>,
    storage: &PublishedUnitResult<StoragePlan>,
    body: &PublishedUnitResult<std::sync::Arc<CheckedBodySemantics>>,
) -> DiagnosticBag {
    DiagnosticBag::merged_all([
        bound.result().diagnostics(),
        semantics.result().diagnostics(),
        storage.result().diagnostics(),
        body.result().diagnostics(),
    ])
}

pub(super) fn syntax_diagnostics(
    context: &CompilationBindingContext<'_>,
    anchor: bray_declarations::SyntaxAnchor,
) -> DiagnosticBag {
    let mut diagnostics = DiagnosticBag::new();

    diagnostics.add_range(
        context
            .compilation()
            .syntax_tree_result()
            .diagnostics()
            .iter()
            .filter(|diagnostic| {
                diagnostic.primary_span().is_some_and(|span| {
                    span.source_id() == anchor.source_id()
                        && anchor.full_range().contains_range(span.range())
                })
            })
            .cloned(),
    );

    diagnostics
}
