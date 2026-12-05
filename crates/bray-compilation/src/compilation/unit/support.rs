use bray_binder::{
    BinderDependency, BindingQueryContext, BoundUnitBindingError, BoundUnitComputation,
    bind_anonymous_callable, bind_callable_body, bind_constant_template, bind_constraint,
    bind_contract_clause, bind_embedded_constant, bind_predicate_definition, bind_runtime_default,
    bind_target_gate,
};
use bray_bound_tree::{
    AnyBoundNodeId, BoundUnit, BoundUnitKey, BoundUnitKind, BoundWalkControl, BoundWalkEvent,
    BoundWalkOutcome, CheckedControlFlow, CheckedExpressionSemantics, CheckedExpressionTypes,
    CheckedPatterns, DeclaredValueTypeTemplates, StoragePlan, walk_bound_unit_view,
};
use bray_checker::{
    ControlFlowChecker, DefaultControlFlowChecker, DefaultPatternChecker, DefaultStoragePlanner,
    PatternCheckInput, PatternChecker, SemanticUnitContext, StoragePlanner,
};
use bray_bound_tree::{ExpressionCandidateSet};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use crate::compilation::binder::{
    CompilationBindingContext, binding_error, binding_query_error, type_scope,
};
use crate::compilation::checker::{CompilationCheckerContext, checker_result};
use crate::fact::FactQueryError;

pub(super) fn bind_unit(
    binding_context: &CompilationBindingContext<'_>,
    unit: bray_bound_tree::BoundUnitId,
    key: BoundUnitKey,
) -> Result<BoundUnitComputation, BoundUnitBindingError<FactQueryError>> {
    if key.callable_type_header().is_some() {
        return crate::compilation::binder::bind_callable_clause_unit(binding_context, unit, key);
    }

    match key.kind() {
        BoundUnitKind::CallableBody => bind_callable_body(binding_context, unit, key),
        BoundUnitKind::AnonymousCallable => bind_anonymous_callable(binding_context, unit, key),
        BoundUnitKind::RuntimeDefault => bind_runtime_default(binding_context, unit, key),
        BoundUnitKind::ConstantTemplate => bind_constant_template(binding_context, unit, key),
        BoundUnitKind::EmbeddedConstant => bind_embedded_constant(binding_context, unit, key),
        BoundUnitKind::PredicateDefinition => bind_predicate_definition(binding_context, unit, key),
        BoundUnitKind::Constraint => bind_constraint(binding_context, unit, key),
        BoundUnitKind::ContractClause => bind_contract_clause(binding_context, unit, key),
        BoundUnitKind::TargetGate => bind_target_gate(binding_context, unit, key),
    }
}

pub(super) fn check_control_flow(
    bound: &BoundUnit,
    semantic_context: &SemanticUnitContext,
    context: &CompilationCheckerContext<'_>,
) -> Result<
    (
        DiagnosticResult<CheckedControlFlow>,
        Box<[BinderDependency]>,
    ),
    FactQueryError,
> {
    let unit = bray_checker::CheckerUnitView::new(bound, semantic_context, context);

    let result = checker_result(DefaultControlFlowChecker.check_control_flow(unit))?
        .map(|result| result.into_control_flow());

    Ok((result, Box::new([])))
}

pub(in crate::compilation) fn expression_candidates(
    binding_context: &CompilationBindingContext<'_>,
    bound: &BoundUnit,
) -> Result<DiagnosticResult<Vec<ExpressionCandidateSet>>, FactQueryError> {
    expression_candidates_in_syntax(binding_context, bound, None)
}

pub(in crate::compilation) fn expression_candidates_in_syntax(
    binding_context: &CompilationBindingContext<'_>,
    bound: &BoundUnit,
    syntax: Option<bray_syntax::SyntaxNodeView<'_>>,
) -> Result<DiagnosticResult<Vec<ExpressionCandidateSet>>, FactQueryError> {
    let owner = binding_context
        .symbols()
        .symbol_for_key(bound.key().declared_owner())
        .ok_or_else(|| {
            unit_contract_failure(
                bound.key(),
                crate::compilation::SemanticQueryViolation::Missing(
                    crate::compilation::SemanticDataKind::Symbol,
                ),
            )
        })?;

    let type_scope = type_scope(binding_context, owner).map_err(binding_query_error)?;

    let mut candidates = Vec::new();
    let mut diagnostics = DiagnosticBag::new();
    let mut failure = None;

    let outcome = walk_bound_unit_view(bound.view(), bound.root(), |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
            return BoundWalkControl::Continue;
        };

        match bray_binder::bind_expression_candidates_with_syntax(
            binding_context,
            bound,
            expression,
            &type_scope,
            syntax,
        ) {
            Ok(result) => {
                let (candidate, candidate_diagnostics) = result.into_parts();

                if !matches!(candidate, ExpressionCandidateSet::NotApplicable(_)) {
                    candidates.push(candidate);
                }

                diagnostics.add_range(candidate_diagnostics);
            }
            Err(error) => {
                failure = Some(error);

                return BoundWalkControl::Stop;
            }
        }

        BoundWalkControl::Continue
    });

    if let Some(error) = failure {
        return Err(binding_query_error(error));
    }

    if outcome != BoundWalkOutcome::Completed {
        return Err(unit_walk_failure(bound.key(), outcome));
    }

    Ok(DiagnosticResult::new(candidates, diagnostics))
}

pub(super) fn unit_walk_failure(key: &BoundUnitKey, outcome: BoundWalkOutcome) -> FactQueryError {
    let violation = match outcome {
        BoundWalkOutcome::MissingNode(node) => {
            crate::compilation::SemanticQueryViolation::MissingBoundNode(node)
        }
        BoundWalkOutcome::Stopped | BoundWalkOutcome::Completed => {
            crate::compilation::SemanticQueryViolation::UnexpectedWalkOutcome(outcome)
        }
    };

    unit_contract_failure(key, violation)
}

pub(super) fn unit_contract_failure(
    key: &BoundUnitKey,
    violation: crate::compilation::SemanticQueryViolation,
) -> FactQueryError {
    crate::compilation::SemanticQueryFailure::contract(
        crate::compilation::SemanticQueryContext::Unit(key.clone()),
        violation,
    )
    .into()
}

pub(super) fn check_patterns(
    bound: &BoundUnit,
    semantic_context: &SemanticUnitContext,
    context: &CompilationCheckerContext<'_>,
    types: &CheckedExpressionTypes,
    input: &PatternCheckInput,
) -> Result<DiagnosticResult<CheckedPatterns>, FactQueryError> {
    let unit = bray_checker::CheckerUnitView::new(bound, semantic_context, context);

    checker_result(DefaultPatternChecker.check_patterns(unit, types, input))
}

pub(super) fn plan_storage(
    bound: &BoundUnit,
    semantic_context: &SemanticUnitContext,
    context: &CompilationCheckerContext<'_>,
    declared_types: &DeclaredValueTypeTemplates,
    expressions: &CheckedExpressionSemantics,
    patterns: &CheckedPatterns,
) -> Result<DiagnosticResult<StoragePlan>, FactQueryError> {
    let unit = bray_checker::CheckerUnitView::new(bound, semantic_context, context);

    checker_result(DefaultStoragePlanner.plan_storage(unit, declared_types, expressions, patterns))
}

pub(in crate::compilation) fn map_binding_error(
    error: BoundUnitBindingError<FactQueryError>,
) -> FactQueryError {
    match error {
        BoundUnitBindingError::Cancelled => FactQueryError::Cancelled,
        BoundUnitBindingError::Upstream(error) => error,
        BoundUnitBindingError::InvalidUnitKey => {
            panic!(
                "checked binding contract failed: {:?}",
                BoundUnitBindingError::<std::convert::Infallible>::InvalidUnitKey
            )
        }
        BoundUnitBindingError::MissingSyntax { source } => {
            panic!(
                "checked binding contract failed: {:?}",
                BoundUnitBindingError::<std::convert::Infallible>::MissingSyntax { source }
            )
        }
        BoundUnitBindingError::MissingOwner {
            source,
            owner,
            symbol,
        } => panic!(
            "checked binding contract failed: {:?}",
            BoundUnitBindingError::<std::convert::Infallible>::MissingOwner {
                source,
                owner,
                symbol,
            }
        ),
        BoundUnitBindingError::MissingModule { source, owner } => {
            panic!(
                "checked binding contract failed: {:?}",
                BoundUnitBindingError::<std::convert::Infallible>::MissingModule { source, owner }
            )
        }
        BoundUnitBindingError::InvalidSurfaceName { source, symbol } => {
            panic!(
                "checked binding contract failed: {:?}",
                BoundUnitBindingError::<std::convert::Infallible>::InvalidSurfaceName {
                    source,
                    symbol
                }
            )
        }
        BoundUnitBindingError::SemanticValue(error) => FactQueryError::SemanticValueStore(error),
        BoundUnitBindingError::Construction(error) => FactQueryError::BindingCapacity(error),
        BoundUnitBindingError::Binding(error) => binding_error(error),
    }
}
