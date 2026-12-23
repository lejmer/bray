use std::sync::Arc;

use bray_binder::BoundUnitComputation;
use bray_bound_tree::{
    BoundUnit, BoundUnitKey, CheckedExpressionSemantics, CheckedMemoryOperations, CheckedPatterns,
    DeclaredValueTypeTemplates, StoragePlan,
};
use bray_checker::semantic_unit_context;
use bray_checker::{DefaultExpressionSemanticChecker, ExpressionSemanticChecker, PatternCheckInput};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use super::super::support::{bind_unit, check_patterns, expression_candidates, map_binding_error};
use super::super::view::{ExpressionTypesView, LiteralValuesView, SemanticSelectionsView};
use super::expression::{ExpressionCheck, selected_pattern_subjects};
use crate::compilation::binder::{bind_declared_value_type_templates, binding_query_error};
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult, QueryPriority};

impl Compilation {
    pub(in crate::compilation) fn bound_source(
        &self,
        anchor: bray_declarations::SyntaxAnchor,
    ) -> Result<bray_bound_tree::BoundSourceAnchor, FactQueryError> {
        let source = self.syntax_source(anchor.source_id()).ok_or_else(|| {
            crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Source(anchor.source_id()),
                crate::compilation::SemanticQueryViolation::Missing(
                    crate::compilation::SemanticDataKind::SourceSnapshot,
                ),
            )
        })?;

        Ok(bray_bound_tree::BoundSourceAnchor::new(anchor, source.version()))
    }

    /// Returns one bound semantic unit and its diagnostics.
    pub fn bound_unit(&self, key: BoundUnitKey) -> Result<Arc<DiagnosticResult<BoundUnit>>, FactQueryError> {
        let published = self.bound_unit_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns one root and its transitively nested bound units in deterministic preorder.
    pub(in crate::compilation) fn bound_unit_family_with_cancellation(
        &self,
        root: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Arc<DiagnosticResult<BoundUnit>>>, FactQueryError> {
        let mut family = Vec::new();
        let mut pending = vec![root];

        while let Some(key) = pending.pop() {
            cancellation.check()?;

            let bound = self.bound_unit_with_cancellation(key, cancellation)?;

            pending.extend(bound.result().value().nested_units().iter().rev().cloned());

            // The family shares each immutable published result independently of its cache cell.
            family.push(Arc::clone(bound.result()));
        }

        Ok(family)
    }

    /// Returns one bound semantic unit for a cancellable prioritized request.
    pub fn bound_unit_with_priority(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Arc<DiagnosticResult<BoundUnit>>, FactQueryError> {
        let published = self.bound_unit_with_cancellation_and_priority(key, cancellation, priority)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns final expression types and their diagnostics for one bound semantic unit.
    pub fn expression_types(&self, key: BoundUnitKey) -> Result<ExpressionTypesView, FactQueryError> {
        let published = self.expression_semantics_with_cancellation(key, &self.state.cancellation)?;

        Ok(ExpressionTypesView::new(Arc::clone(published.result())))
    }

    /// Returns final source-literal values and their diagnostics for one bound semantic unit.
    pub fn literal_values(&self, key: BoundUnitKey) -> Result<LiteralValuesView, FactQueryError> {
        let published = self.expression_semantics_with_cancellation(key, &self.state.cancellation)?;

        Ok(LiteralValuesView::new(Arc::clone(published.result())))
    }

    /// Returns checked pattern and match-coverage analysis for one bound semantic unit.
    pub fn patterns(&self, key: BoundUnitKey) -> Result<Arc<DiagnosticResult<CheckedPatterns>>, FactQueryError> {
        let published = self.patterns_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns exact semantic selections and their diagnostics for one bound semantic unit.
    pub fn semantic_selections(&self, key: BoundUnitKey) -> Result<SemanticSelectionsView, FactQueryError> {
        let published = self.expression_semantics_with_cancellation(key, &self.state.cancellation)?;

        Ok(SemanticSelectionsView::new(Arc::clone(published.result())))
    }

    /// Returns storage identities, evaluated access plans, and their diagnostics for one unit.
    pub fn storage_plan(&self, key: BoundUnitKey) -> Result<Arc<DiagnosticResult<StoragePlan>>, FactQueryError> {
        let published = self.storage_plan_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns what each storage identity and each ended type of one unit needs for cleanup.
    pub fn storage_cleanup(
        &self,
        key: BoundUnitKey,
    ) -> Result<Arc<DiagnosticResult<bray_bound_tree::CheckedStorageCleanup>>, FactQueryError> {
        let published = self.storage_cleanup_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns compiler-provided memory operations selected for one bound semantic unit.
    pub fn memory_operations(
        &self,
        key: BoundUnitKey,
    ) -> Result<Arc<DiagnosticResult<CheckedMemoryOperations>>, FactQueryError> {
        let published = self.memory_operations_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns source-declared value type templates and equality constraints for one bound unit.
    pub fn declared_value_type_templates(
        &self,
        key: BoundUnitKey,
    ) -> Result<Arc<DiagnosticResult<DeclaredValueTypeTemplates>>, FactQueryError> {
        let published = self.declared_value_type_templates_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    pub(in crate::compilation) fn bound_unit_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<BoundUnit>>, FactQueryError> {
        let priority = self.state.fact_runtime.current_priority()?.unwrap_or(QueryPriority::Normal);

        self.bound_unit_with_cancellation_and_priority(key, cancellation, priority)
    }

    fn bound_unit_with_cancellation_and_priority(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Arc<PublishedUnitResult<BoundUnit>>, FactQueryError> {
        self.unit_query_with_priority(
            &self.state.bound_units,
            CompilationFactKey::BoundUnit(key.clone()),
            key.clone(),
            cancellation,
            priority,
            |cancellation| {
                let binding_context = self.binding_context_for(&key, cancellation)?;
                let unit = self.bound_unit_id(&key)?;

                bind_unit(&binding_context, unit, key)
                    .map(BoundUnitComputation::into_parts)
                    .map_err(map_binding_error)
            },
        )
    }

    pub(in crate::compilation) fn expression_semantics_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<CheckedExpressionSemantics>>, FactQueryError> {
        self.unit_query(
            &self.state.expression_semantics,
            CompilationFactKey::ExpressionSemantics(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let result = self.compute_expression_semantics(&key, cancellation)?;

                Ok((result, Box::new([])))
            },
        )
    }

    fn compute_expression_semantics(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<CheckedExpressionSemantics>, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let bound = bound.result().value();

        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;
        let declared = declared.result().value();

        let nested_callables = self.nested_callable_evidence(bound, cancellation)?;

        let binding_context = self.binding_context_for(key, cancellation)?;
        let candidates = expression_candidates(&binding_context, bound)?;

        let context = self.checker_context_for(key, cancellation)?;
        let semantic_context = semantic_unit_context(context.symbols(), bound);
        let request = bray_checker::CheckerUnitView::new(bound, &semantic_context, &context);

        let function_types = self.function_value_types(request, &binding_context, cancellation)?;

        let input = DefaultExpressionSemanticChecker.prepare_expression_check(
            request,
            declared,
            &nested_callables,
            &function_types,
            candidates.value(),
        )?;

        let (semantics, diagnostics) = ExpressionCheck {
            compilation: self,
            binding_context: &binding_context,
            request,
            input: &input,
            is_declared_contract: false,
            cancellation,
            #[cfg(test)]
            checked_expressions: Default::default(),
        }
        .run()?
        .into_parts();

        let written = self.written_body_type_diagnostics(request, declared, &semantics, cancellation)?;

        let diagnostics = DiagnosticBag::merged_all([candidates.diagnostics(), &diagnostics, &written]);

        self.finish_expression_diagnostics(key, bound, DiagnosticResult::new(semantics, diagnostics), cancellation)
    }

    pub(in crate::compilation) fn patterns_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<CheckedPatterns>>, FactQueryError> {
        // Cache identity, unit publication, and dependent queries retain the shared key separately.
        self.unit_query(
            &self.state.checked_patterns,
            CompilationFactKey::CheckedPatterns(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

                let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

                // Each cached query owns its key while this branch retains it for later queries.
                let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

                let selections = expressions.result().value().selections().entries().iter();

                let input = PatternCheckInput::new()
                    .with_subject_types(selected_pattern_subjects(
                        bound.result().value(),
                        selections.map(|entry| entry.selection()),
                    ))
                    .with_declared_pattern_types(declared.result().value());

                let context = self.checker_context_for(&key, cancellation)?;

                let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

                let unit = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

                let (input, constant_diagnostics) = self.add_constant_pattern_evidence(
                    unit,
                    expressions.result().value().types(),
                    expressions.result().value().selections(),
                    input,
                    cancellation,
                )?;

                let result = check_patterns(
                    bound.result().value(),
                    &semantic_context,
                    &context,
                    expressions.result().value().types(),
                    &input,
                )?;

                let (patterns, pattern_diagnostics) = result.into_parts();

                let diagnostics = constant_diagnostics.merged(&pattern_diagnostics);

                Ok((DiagnosticResult::new(patterns, diagnostics), Box::new([])))
            },
        )
    }

    pub(in crate::compilation) fn declared_value_type_templates_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<DeclaredValueTypeTemplates>>, FactQueryError> {
        self.unit_query(
            &self.state.declared_value_type_templates,
            CompilationFactKey::DeclaredValueTypeTemplates(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
                let binding_context = self.binding_context_for(&key, cancellation)?;

                let result = bind_declared_value_type_templates(&binding_context, bound.result().value())
                    .map_err(binding_query_error)?;

                Ok((result, Box::new([])))
            },
        )
    }
}
