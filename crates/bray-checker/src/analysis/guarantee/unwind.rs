use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{CheckedExpressionSemantics, CheckedMemoryOperations, StoragePlan, UnwindBehavior};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::ExecutionProperty;

use super::super::model::{AnalysisExitKind, ControlFlowGraph};
use super::super::reachability::ReachabilityResult;
use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerUnitView};

/// Body-local unwind behavior with the selected dependencies that can still unwind.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct UnwindCandidate {
    behavior: UnwindBehavior,
    entry_conditions: BTreeSet<crate::ExecutionCondition>,
    dependencies: BTreeSet<crate::ExecutionDependencyTarget>,
    admissions: BTreeSet<crate::ExecutionDependencyTarget>,
    calls: BTreeMap<bray_bound_tree::BoundExpressionId, UnwindCall>,
}

impl UnwindCandidate {
    /// Execution-context conditions established at entry and unchanged by synchronous calls.
    pub fn entry_conditions(&self) -> &BTreeSet<crate::ExecutionCondition> {
        &self.entry_conditions
    }

    /// Local abnormal outcomes, independent of retained dependencies.
    pub const fn behavior(&self) -> UnwindBehavior {
        self.behavior
    }

    /// Selected invocations and their local and dependency outcomes.
    pub fn calls(&self) -> &BTreeMap<bray_bound_tree::BoundExpressionId, UnwindCall> {
        &self.calls
    }

    /// Call targets whose unwind behavior contributes to this body.
    pub fn dependencies(&self) -> &BTreeSet<crate::ExecutionDependencyTarget> {
        &self.dependencies
    }

    /// Lifecycle targets whose unwinding can fail an owner's cleanup admission.
    /// A failed admission panics, so these targets never contribute cancellation.
    pub fn admissions(&self) -> &BTreeSet<crate::ExecutionDependencyTarget> {
        &self.admissions
    }
}

/// The local panic bound and selected dependencies of one invocation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct UnwindCall {
    locally_non_unwinding: bool,
    dependencies: BTreeSet<crate::ExecutionDependencyTarget>,
}

impl UnwindCall {
    /// Whether local checks and argument conversions exclude abnormal completion.
    pub const fn locally_non_unwinding(&self) -> bool {
        self.locally_non_unwinding
    }

    /// The selected dependencies that may propagate an abnormal outcome.
    pub fn dependencies(&self) -> &BTreeSet<crate::ExecutionDependencyTarget> {
        &self.dependencies
    }
}

/// Infers abnormal completion from checked operations before ownership-flow analysis.
/// Termination is deliberately independent: a loop may run forever without unwinding.
pub fn check_unwind_candidate<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    prepared: &crate::PreparedBodyAnalysis,
    expressions: &CheckedExpressionSemantics,
    storage: &StoragePlan,
    memory: &CheckedMemoryOperations,
    entry_conditions: BTreeSet<crate::ExecutionCondition>,
) -> CheckerOutcome<UnwindCandidate, C::UpstreamError> {
    let graph = &prepared.graph;

    let excluded = graph
        .edges()
        .iter()
        .filter(|edge| edge.is_dependency_failure())
        .map(|edge| edge.id())
        .collect();

    let Some(reachable) = super::super::reachability::analyze_reachability_excluding(graph, request, &excluded) else {
        return CheckerOutcome::Cancelled;
    };

    let (mut may_unwind, mut cancellation) = local_exit_behavior(graph, &reachable);

    let mut dependencies = Vec::new();
    let mut admissions = Vec::new();
    let mut diagnostics = DiagnosticBag::new();
    let mut calls = BTreeMap::new();

    // A source expression can have several input, invocation and completion operations.
    // Check each reachable expression once, using the prepared graph's established reachability.
    let reachable_expressions = graph
        .blocks()
        .iter()
        .filter(|block| reachable.is_block_reachable(block.id()))
        .flat_map(|block| block.operations())
        .filter_map(|operation| {
            match graph
                .operation(*operation)
                .expect("reachable block retains its operation")
                .kind()
                .node()
            {
                bray_bound_tree::AnyBoundNodeId::Expression(expression) => Some(expression),
                _ => None,
            }
        })
        .collect::<BTreeSet<_>>();

    for expression in reachable_expressions {
        if request.is_cancelled() {
            return CheckerOutcome::Cancelled;
        }

        // Reuse the operation rules for normal completion without imposing total's termination rule.
        let first_dependency = dependencies.len();

        let valid = super::operation::check_expression(
            request,
            expression,
            super::operation::ExecutionGoal::NoUnwind,
            expressions.selections(),
            storage,
            None,
            memory,
            false,
            &mut dependencies,
        );

        may_unwind |= !valid;

        // Securing an owner's cleanup capacity fails only when an admitted lifecycle can unwind.
        let first_admission = admissions.len();

        match super::operation::check_cleanup_admission(
            request,
            expression,
            ExecutionProperty::Total,
            expressions,
            storage,
            &mut admissions,
            &mut diagnostics,
        ) {
            Ok(Some(admitted)) => {
                may_unwind |= !admitted;

                calls.insert(
                    expression,
                    UnwindCall {
                        locally_non_unwinding: admitted,
                        dependencies: admissions[first_admission..]
                            .iter()
                            .map(|dependency| dependency.target)
                            .collect(),
                    },
                );
            }
            Ok(None) => {}
            Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
            Err(CheckerQueryError::Upstream(error)) => {
                return CheckerOutcome::UpstreamFailure(error);
            }
        }

        if matches!(
            expressions.selections().expression(expression),
            Some(
                bray_bound_tree::SemanticSelection::Call(_)
                    | bray_bound_tree::SemanticSelection::Operation(
                        bray_bound_tree::SelectedOperation::Operator { .. }
                            | bray_bound_tree::SelectedOperation::CompoundAssignment(_)
                            | bray_bound_tree::SelectedOperation::Index { .. }
                            | bray_bound_tree::SelectedOperation::Conversion(_)
                    )
            )
        ) {
            if !valid {
                match expressions.selections().expression(expression) {
                    Some(bray_bound_tree::SemanticSelection::Call(call))
                        if matches!(call.resolution().result(), bray_bound_tree::BoundCallResult::Immediate(_)) =>
                    {
                        // A local access check can panic before this invocation.
                        // Retain the invocation's independent cancellation dependency.
                        dependencies.push(crate::ExecutionDependency {
                            target: crate::ExecutionDependencyTarget::selected(call),
                            obligation: crate::ExecutionObligation::Property(ExecutionProperty::Total, None),
                            occurrence: expression.into(),
                        });
                    }
                    Some(bray_bound_tree::SemanticSelection::Operation(_))
                        if expressions.selections().invoked_callable(expression.into()).is_some() =>
                    {
                        dependencies.push(super::operation::invocation_dependency(
                            expressions.selections(),
                            expression.into(),
                            ExecutionProperty::Total,
                        ));
                    }
                    _ => {}
                }
            }

            calls.insert(
                expression,
                UnwindCall {
                    locally_non_unwinding: valid,
                    dependencies: dependencies[first_dependency..]
                        .iter()
                        .map(|dependency| dependency.target)
                        .collect(),
                },
            );
        }
    }

    may_unwind |= !check_invocation_attempts(request, graph, &reachable, expressions, storage, &mut dependencies);

    match check_storage_disposal(request, storage, &mut dependencies, &mut diagnostics) {
        Ok(true) => {}
        Ok(false) => {
            may_unwind = true;
            cancellation = bray_symbols::CurrentRunCancellation::MayEnter;
        }
        Err(error) => return CheckerOutcome::from_query_error(error),
    }

    CheckerOutcome::complete(
        UnwindCandidate {
            behavior: UnwindBehavior::new(may_unwind, cancellation),
            entry_conditions,
            calls,
            dependencies: dependencies.into_iter().map(|dependency| dependency.target).collect(),
            admissions: admissions.into_iter().map(|dependency| dependency.target).collect(),
        },
        diagnostics,
    )
}

/// Local unwinding and run cancellation that the reachable exits and suspensions establish.
fn local_exit_behavior(
    graph: &ControlFlowGraph,
    reachable: &ReachabilityResult,
) -> (bool, bray_symbols::CurrentRunCancellation) {
    let mut may_unwind = false;
    let mut cancellation = bray_symbols::CurrentRunCancellation::NotEntered;

    for exit in graph.exits().iter().filter(|exit| reachable.is_block_reachable(exit.block())) {
        match exit.kind() {
            AnalysisExitKind::Cancellation | AnalysisExitKind::Recovery => {
                may_unwind = true;
                cancellation = bray_symbols::CurrentRunCancellation::MayEnter;
            }
            AnalysisExitKind::Panic => may_unwind = true,
            _ => {}
        }
    }

    // Suspension can cancel its current run even when no child body does.
    // Its failure edge is excluded from reachability to separate local and callee unwind.
    if graph.edges().iter().any(|edge| {
        edge.kind() == super::super::model::AnalysisEdgeKind::RunCancellation
            && reachable.is_block_reachable(edge.source())
    }) {
        may_unwind = true;
        cancellation = bray_symbols::CurrentRunCancellation::MayEnter;
    }

    (may_unwind, cancellation)
}

/// Checks the reachable attempts of call inputs and implicit invocations, which have no source
/// expression of their own. Returns whether every call input attempt is locally non-unwinding.
fn check_invocation_attempts<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    graph: &ControlFlowGraph,
    reachable: &ReachabilityResult,
    expressions: &CheckedExpressionSemantics,
    storage: &StoragePlan,
    dependencies: &mut Vec<crate::ExecutionDependency>,
) -> bool {
    let mut valid = true;

    for operation in graph
        .blocks()
        .iter()
        .filter(|block| reachable.is_block_reachable(block.id()))
        .flat_map(|block| block.operations())
        .map(|operation| graph.operation(*operation).expect("reachable block retains its operation"))
    {
        if let super::super::model::AnalysisOperationKind::Call {
            invocation: invocation @ bray_bound_tree::BoundExecutionSite::CallInput { .. },
            phase: super::super::model::AnalysisCallPhase::Attempt,
        } = operation.kind()
        {
            valid &= super::operation::check_input(
                request,
                invocation,
                expressions.selections(),
                storage,
                ExecutionProperty::Total,
                dependencies,
            );
        }

        if let super::super::model::AnalysisOperationKind::Call {
            invocation,
            phase: super::super::model::AnalysisCallPhase::Attempt,
        } = operation.kind()
            && matches!(
                invocation,
                bray_bound_tree::BoundExecutionSite::Iterate(_)
                    | bray_bound_tree::BoundExecutionSite::Next(_)
                    | bray_bound_tree::BoundExecutionSite::ScopedEnter(_)
                    | bray_bound_tree::BoundExecutionSite::ScopedExit(_)
            )
        {
            dependencies.push(super::operation::invocation_dependency(
                expressions.selections(),
                invocation,
                ExecutionProperty::Total,
            ));
        }
    }

    valid
}

/// Adds the disposal dependencies of every owned storage type. Before move analysis, every owned
/// storage type may require disposal. This upper bound includes implicit cleanup and replacement,
/// and never assumes a value was transferred. Returns whether every disposal has known
/// dependencies. A disposal without them may unwind and cancel the current run.
fn check_storage_disposal<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    dependencies: &mut Vec<crate::ExecutionDependency>,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
    let types = storage
        .identity_entries()
        .filter_map(|(identity, _)| storage.storage_type(identity))
        .collect::<BTreeSet<_>>();

    let mut bounded = true;

    for ty in types {
        let cleanup = crate::asynchronous::execution_cleanup_dependencies(
            request,
            ty,
            ExecutionProperty::Total,
            crate::asynchronous::ExecutionCleanupMode::Disposal,
            request.unit().root().into(),
        )?;

        let (cleanup, owned) = cleanup.into_parts();

        diagnostics.add_range(owned);

        match cleanup {
            Some(cleanup) => dependencies.extend(cleanup),
            None => bounded = false,
        }
    }

    Ok(bounded)
}
