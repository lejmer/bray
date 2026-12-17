use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, StoragePlan};
use bray_checker::semantic_unit_context;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use super::support::plan_storage;
use crate::compilation::checker::checker_result;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

impl Compilation {
    pub(in crate::compilation) fn storage_plan_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<StoragePlan>>, FactQueryError> {
        self.unit_query(
            &self.state.storage_plans,
            CompilationFactKey::StoragePlan(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

                let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

                let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

                let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

                let context = self.checker_context_for(&key, cancellation)?;

                let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

                let result = plan_storage(
                    bound.result().value(),
                    &semantic_context,
                    &context,
                    declared.result().value(),
                    expressions.result().value(),
                    patterns.result().value(),
                )?;

                let (plan, plan_diagnostics) = result.into_parts();

                let diagnostics = DiagnosticBag::merged_all([
                    bound.result().diagnostics(),
                    declared.result().diagnostics(),
                    expressions.result().diagnostics(),
                    patterns.result().diagnostics(),
                    &plan_diagnostics,
                ]);

                Ok((DiagnosticResult::new(plan, diagnostics), Box::new([])))
            },
        )
    }

    pub(in crate::compilation) fn storage_cleanup_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<bray_bound_tree::CheckedStorageCleanup>>, FactQueryError> {
        self.unit_query(
            &self.state.storage_cleanup,
            CompilationFactKey::StorageCleanup(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
                let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
                let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
                let context = self.checker_context_for(&key, cancellation)?;
                let semantic = semantic_unit_context(context.symbols(), bound.result().value());
                let request = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic, &context);

                let result = checker_result(bray_checker::plan_storage_cleanup(
                    request,
                    expressions.result().value(),
                    storage.result().value(),
                ))?;

                let (cleanup, diagnostics) = result.into_parts();

                let diagnostics = DiagnosticBag::merged_all([storage.result().diagnostics(), &diagnostics]);

                Ok((DiagnosticResult::new(cleanup, diagnostics), Box::new([])))
            },
        )
    }

    /// Returns the boolean generators that a body only observes.
    pub(in crate::compilation) fn generator_observations(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_bound_tree::GeneratorObservations, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;
        let semantic = semantic_unit_context(context.symbols(), bound.result().value());
        let request = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic, &context);

        Ok(bray_checker::generator_observations(request, expressions.result().value()))
    }
}
