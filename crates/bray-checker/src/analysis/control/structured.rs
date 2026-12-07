use bray_bound_tree::{BoundExpressionId, BoundStructuredExpressionKind};

use crate::CheckerRequestContext;

use super::super::build::ControlFlowGraphBuilder;
use super::super::id::AnalysisBlockId;
use super::super::model::{AnalysisCallPhase, AnalysisEdgeKind, AnalysisExitKind, AnalysisRefinement};

impl<C> ControlFlowGraphBuilder<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::analysis) fn build_structured(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        match expression.kind() {
            BoundStructuredExpressionKind::With => self.build_scoped_use(id, expression, current),
            BoundStructuredExpressionKind::PatternTest => {
                let [scope] = expression.blocks() else {
                    return None;
                };

                self.push_bound(current, (*scope).into());
                self.scopes.push((*scope).into());

                let completion = self.build_operands(expression.operands(), current)?;

                self.push_bound(completion, id.into());
                self.scopes.pop();

                Some(Some(self.push_scope_exit(completion, (*scope).into(), id.into(), None)))
            }
            BoundStructuredExpressionKind::Conditional => {
                self.build_branches(id, expression.blocks(), expression.operands(), current)
            }
            BoundStructuredExpressionKind::While => {
                let Some(body) = expression.blocks().first().copied() else {
                    self.push_recovery(current, id.into());

                    return Some(Some(current));
                };

                self.build_while(
                    id,
                    expression.operands(),
                    body,
                    expression.blocks().get(1).copied(),
                    expression.origin().source_anchor().syntax(),
                    current,
                )
            }
            BoundStructuredExpressionKind::Loop => {
                let Some(body) = expression.blocks().first().copied() else {
                    self.push_recovery(current, id.into());

                    return Some(Some(current));
                };

                self.build_unconditional_loop(id, body, expression.origin().source_anchor().syntax(), current)
            }
            BoundStructuredExpressionKind::Assertion => self.build_assertion(id, expression.operands(), current),
            BoundStructuredExpressionKind::TrustBoundary => {
                self.build_trust_boundary(id, expression.operands(), expression.blocks(), current)
            }
            BoundStructuredExpressionKind::BooleanAllFold | BoundStructuredExpressionKind::BooleanAnyFold => {
                self.build_boolean_fold(id, expression.operands(), current)
            }
            BoundStructuredExpressionKind::ArrayGenerator | BoundStructuredExpressionKind::GeneralGenerator => {
                self.build_generator_region(id, expression, current)
            }
            BoundStructuredExpressionKind::Catch => {
                self.build_catch(id, expression.operands(), expression.blocks(), current)
            }
            BoundStructuredExpressionKind::ResultPropagation => {
                let current = self.build_operands(expression.operands(), current)?;

                self.build_result_or_run_result_propagation(id, expression, current)
            }
            BoundStructuredExpressionKind::NullablePropagation => {
                let current = self.build_operands(expression.operands(), current)?;

                self.build_nullable_propagation(id, current)
            }
            BoundStructuredExpressionKind::Panic => {
                let current = self.build_operands(expression.operands(), current)?;

                self.push_bound(current, id.into());
                self.push_exit(current, AnalysisExitKind::Panic, id.into());

                Some(None)
            }
            _ => {
                let mut current = self.build_operands(expression.runtime_operands(), current)?;

                current = self.push_source_operation(id, current);

                for block in expression.blocks() {
                    current = self.build_block(*block, current)?.unwrap_or_else(|| self.push_block());
                }

                Some(Some(current))
            }
        }
    }

    fn build_scoped_use(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let ([initializer], [pattern], [body]) = (expression.operands(), expression.patterns(), expression.blocks())
        else {
            panic!("with occurrence {id:?} retains its initializer, pattern and body");
        };

        let Some(mut current) = self.build_expression(*initializer, current)? else {
            return Some(None);
        };

        let completion = self.push_block();

        if self.scoped_uses.contains_key(&(*body).into()) {
            let completed = self.push_block();
            let invocation = bray_bound_tree::BoundExecutionSite::ScopedEnter(id);

            let Some(bray_bound_tree::SemanticSelection::ScopedUse(scoped)) =
                self.selections().and_then(|selections| selections.expression(id))
            else {
                panic!("checked scope entry retains its lifecycle selection");
            };

            let entry_type = scoped.enter_result().completion_type();
            let suspends = matches!(scoped.enter_result(), bray_bound_tree::BoundCallResult::LazyFuture(_));
            let exit = scoped.exit_result();

            let reserves_backing = suspends
                || matches!(exit, bray_bound_tree::BoundCallResult::LazyFuture(_))
                || self
                    .request()
                    .available_compiler_known_symbols()
                    .result_payloads(self.request().semantic_values(), exit.completion_type())
                    .is_some();

            let entry_callable = self.request().semantic_values().type_data(scoped.enter().1.callable_type());

            let bray_symbols::TypeData::Callable(entry_callable) = entry_callable else {
                unreachable!("the selected scope entry retains its callable signature");
            };

            let checks_requirements = entry_callable.phase_behaviors().invocation().has_runtime_requirements();

            current = self.begin_invocation(invocation, current, checks_requirements);

            // Admission follows the requirements and leaves the receiver with the caller on failure.
            // Backing also secures the exit's capacity. Otherwise the exit admits it alone.
            current = self.push_storage_admission(
                current,
                id.into(),
                Some(if reserves_backing {
                    super::super::model::AnalysisRefinement::InvocationBackingFailure(invocation)
                } else {
                    super::super::model::AnalysisRefinement::CleanupAdmissionFailure(invocation)
                }),
            );

            self.push_call(current, invocation, super::super::model::AnalysisCallPhase::Attempt);

            if suspends {
                self.push_suspension(current, invocation, super::super::model::AnalysisSuspensionKind::ScopedCall);

                let suspended = self.push_block();

                self.push_edge(current, suspended, AnalysisEdgeKind::Suspension, None);
                self.connect_suspended_invocation(suspended, completed, invocation);
            } else {
                self.push_edge(
                    current,
                    completed,
                    AnalysisEdgeKind::Sequential,
                    Some(super::super::model::AnalysisRefinement::InvocationCompletion(invocation)),
                );

                self.push_dependency_failures(current, invocation);
            }

            self.push_call(completed, invocation, AnalysisCallPhase::Completion);

            let entered = if entry_type != scoped.capability_type() {
                use super::super::model::{AnalysisOperationKind, ScopedResultDestination, ScopedResultTransfer};
                use bray_bound_tree::StorageProjection;

                let (_, representation) = self
                    .request()
                    .available_compiler_known_symbols()
                    .result_payloads(self.request().semantic_values(), entry_type)
                    .expect("fallible entry retains its checked Result representation");

                let storage = self.checked_storage().expect("fallible entry retains its storage plan");

                let source = storage
                    .invocation_result(invocation)
                    .and_then(|access| storage.root_identity(access))
                    .expect("fallible entry retains its raw result slot");

                let capability = storage
                    .implicit_input_plan(bray_bound_tree::BoundExecutionSite::ScopedExit(id))
                    .and_then(|input| storage.root_identity(input.access()))
                    .expect("selected exit consumes the exact entered capability");

                let result = storage.value_slot(id).expect("fallible scope has a private result slot");

                let success = StorageProjection::ActiveUnionPayloadField {
                    variant: representation.success_variant(),
                    field: representation.success_field(),
                };

                let error = StorageProjection::ActiveUnionPayloadField {
                    variant: representation.error_variant(),
                    field: representation.error_field(),
                };

                let entered = self.push_block();
                let failed = self.push_block();

                self.push_edge(
                    completed,
                    entered,
                    AnalysisEdgeKind::ResultSuccess,
                    Some(AnalysisRefinement::InvocationVariant(
                        invocation,
                        representation.success_variant(),
                    )),
                );

                self.push_edge(
                    completed,
                    failed,
                    AnalysisEdgeKind::ResultErrorPropagation,
                    Some(AnalysisRefinement::InvocationVariant(
                        invocation,
                        representation.error_variant(),
                    )),
                );

                self.storage.push_operation(
                    entered,
                    AnalysisOperationKind::ScopedResult(ScopedResultTransfer {
                        invocation,
                        source: Some(source),
                        projection: success,
                        destination: ScopedResultDestination::Capability(capability),
                    }),
                );

                self.storage.push_operation(
                    failed,
                    AnalysisOperationKind::ScopedResult(ScopedResultTransfer {
                        invocation,
                        source: Some(source),
                        projection: error,
                        destination: ScopedResultDestination::Region { slot: result, displaced: None },
                    }),
                );

                let failed = if suspends {
                    self.continue_committed_invocation(failed, id)
                } else {
                    failed
                };

                self.push_edge(failed, completion, AnalysisEdgeKind::Sequential, None);

                entered
            } else {
                completed
            };

            current = if suspends {
                // The acquired capability owns its checked body scope before the pattern runs.
                self.scopes.push((*body).into());

                let continued = self.continue_committed_invocation(entered, id);

                self.scopes.pop();

                continued
            } else {
                entered
            };
        }

        let current = self.build_pattern(*pattern, current)?;
        let current = current.unwrap_or_else(|| self.push_block());

        self.result_yields.push(super::super::build::ResultYieldContext {
            target: self.request().view().block(*body)?.origin().source_anchor().syntax(),
            completion,
            scope_depth: self.scope_depth(),
            destination: self.checked_storage().and_then(|storage| storage.value_slot(id)),
        });

        let body_completion = self.build_block(*body, current);

        self.result_yields.pop();

        if let Some(body_completion) = body_completion? {
            self.push_edge(body_completion, completion, AnalysisEdgeKind::Sequential, None);
        }

        Some(Some(completion))
    }

    pub(in crate::analysis) fn push_scoped_fallthrough(
        &mut self,
        current: AnalysisBlockId,
        scope: bray_bound_tree::StorageScope,
    ) {
        use super::super::model::{AnalysisOperationKind, ScopedResultDestination, ScopedResultTransfer};

        let Some(&expression) = self.scoped_uses.get(&scope) else {
            return;
        };

        let Some(bray_bound_tree::SemanticSelection::ScopedUse(scoped)) =
            self.selections().and_then(|selections| selections.expression(expression))
        else {
            unreachable!("scoped fallthrough retains its checked selection");
        };

        if scoped.failure_type().is_none() {
            return;
        }

        let storage = self.checked_storage().expect("scoped fallthrough retains its storage plan");

        let Some(slot) = storage.value_slot(expression) else {
            return;
        };

        let ty = storage
            .storage_type(slot)
            .expect("scoped fallthrough has its checked region type");

        let Some(([body, _], representation)) = self
            .request()
            .available_compiler_known_symbols()
            .result_payloads(self.request().semantic_values(), ty)
        else {
            return;
        };

        if crate::representation::type_representation(self.request(), body)
            != Some(bray_compiler_known::RepresentationRole::Unit)
        {
            return;
        }

        self.storage.push_operation(
            current,
            AnalysisOperationKind::ScopedResult(ScopedResultTransfer {
                invocation: expression.into(),
                source: None,
                projection: bray_bound_tree::StorageProjection::ActiveUnionPayloadField {
                    variant: representation.success_variant(),
                    field: representation.success_field(),
                },
                destination: ScopedResultDestination::Region { slot, displaced: None },
            }),
        );
    }

    fn build_generator_region(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let current = if expression.kind() == BoundStructuredExpressionKind::GeneralGenerator {
            self.push_storage_admission(
                current,
                id.into(),
                Some(super::super::model::AnalysisRefinement::GeneratorStorageFailure(id)),
            )
        } else {
            current
        };

        let owner = self.checked_storage().and_then(|storage| storage.value_slot(id));

        let abandoned =
            owner.map(|value| bray_bound_tree::StorageScope::AbandonedTransfer { transfer: id.into(), value });

        let depth = self.scopes.len();

        self.push_result(current, id, super::super::model::AnalysisResultPhase::Begin);
        self.scopes.extend(abandoned);

        self.yield_regions.push((expression.origin().source_anchor().syntax(), id));

        let completion = (|| {
            let mut current = self.build_operands(expression.operands(), current)?;

            for block in expression.blocks() {
                current = self.build_block(*block, current)?.unwrap_or_else(|| self.push_block());
            }

            Some(current)
        })();

        self.yield_regions.pop();
        self.scopes.truncate(depth);

        let current = completion?;

        self.push_result(current, id, super::super::model::AnalysisResultPhase::Completion);

        Some(Some(current))
    }
}
