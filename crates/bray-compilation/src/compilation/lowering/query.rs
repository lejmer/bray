use std::sync::Arc;

use bray_bound_tree::{BoundReferenceTarget, BoundUnit, BoundUnitKey, CheckedExpressionTypes};
use bray_checker::ConstantReferenceResolution;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_ir::{MirOperand, MirTargetContract, MirUnit};
use bray_lowering::{CompileTimeUnit, LoweredUnit, LoweringError, LoweringInput, executable_unit_kind, lower_unit};
use bray_symbols::{AnySymbolId, ConstantTermData, StaticInstanceTemplateId};

use super::super::Compilation;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult, QueryPriority};

type LoweredUnitComputation = (DiagnosticResult<Option<LoweredUnit>>, Box<[bray_binder::BinderDependency]>);

pub(super) fn lowering_error(error: LoweringError) -> FactQueryError {
    match error {
        LoweringError::SemanticValue(error) => FactQueryError::SemanticValueStore(error),
        LoweringError::MirCapacity(error) => FactQueryError::MirCapacity(error),
    }
}

impl Compilation {
    /// Returns the lowering result and dependency diagnostics for one checked semantic unit.
    pub fn lowered_unit(
        &self,
        key: BoundUnitKey,
    ) -> Result<Arc<DiagnosticResult<Option<LoweredUnit>>>, FactQueryError> {
        if let Some(result) = self.published_output_lowering(&key, &self.state.cancellation)? {
            return Ok(result);
        }

        let published = self.lowered_unit_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    /// Returns one lowering result for a cancellable prioritized request.
    pub fn lowered_unit_with_priority(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Arc<DiagnosticResult<Option<LoweredUnit>>>, FactQueryError> {
        if let Some(result) = self.published_output_lowering(&key, cancellation)? {
            return Ok(result);
        }

        let published = self.lowered_unit_with_cancellation_and_priority(key, cancellation, priority)?;

        Ok(Arc::clone(published.result()))
    }

    fn published_output_lowering(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<DiagnosticResult<Option<LoweredUnit>>>>, FactQueryError> {
        let Some(output) = self.state.source_outputs.published(key)? else {
            return Ok(None);
        };

        let Some(lowered) = &output.lowered else {
            return Ok(None);
        };

        let fact = CompilationFactKey::LoweredUnit(key.clone());

        self.state.fact_runtime.check_request_cycle(&fact)?;
        cancellation.check()?;
        self.state.fact_runtime.record_completed_request(&fact)?;

        Ok(Some(Arc::clone(lowered)))
    }

    pub(in crate::compilation) fn lowered_unit_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<Option<LoweredUnit>>>, FactQueryError> {
        let priority = self.state.fact_runtime.current_priority()?.unwrap_or(QueryPriority::Normal);

        self.lowered_unit_with_cancellation_and_priority(key, cancellation, priority)
    }

    fn lowered_unit_with_cancellation_and_priority(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Arc<PublishedUnitResult<Option<LoweredUnit>>>, FactQueryError> {
        self.unit_query_with_priority(
            &self.state.lowered_units,
            CompilationFactKey::LoweredUnit(key.clone()),
            key.clone(),
            cancellation,
            priority,
            |cancellation| self.compute_lowered_unit(&key, cancellation),
        )
    }

    fn compute_lowered_unit(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<LoweredUnitComputation, FactQueryError> {
        // The lowering result owns the same immutable unit identity independently of binding.
        if let Some(unit) = CompileTimeUnit::try_new(key.clone()) {
            let diagnostics = self.condition_errors(&unit, cancellation)?;

            return Ok((
                DiagnosticResult::new(Some(LoweredUnit::CompileTime(unit)), diagnostics),
                Box::new([]),
            ));
        }

        let (mir, diagnostics) = match self.body_before_check(key, cancellation)? {
            Ok(lowered) => lowered,
            Err(diagnostics) => return Ok((DiagnosticResult::new(None, diagnostics), Box::new([]))),
        };

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;

        let mir = match self.elaborate_lowered_body(mir, key, storage.result().value(), cancellation)? {
            Ok(mir) => mir,
            Err(errors) => {
                return Ok((
                    DiagnosticResult::new(None, DiagnosticBag::merged_all([&diagnostics, &errors])),
                    Box::new([]),
                ));
            }
        };

        let mir = self.prune_lowered_cleanup(mir, cleanup.result().value(), cancellation)?;
        let mir = self.lay_out_receiver_record(mir)?;

        if let Some(profile) = self.state.fact_runtime.profile() {
            profile.record_metric(bray_profile::ProfileMetricKind::MirUnits, 1);

            profile.record_metric(
                bray_profile::ProfileMetricKind::MirBlocks,
                u64::try_from(mir.blocks().len()).unwrap_or(u64::MAX),
            );

            profile.record_metric(
                bray_profile::ProfileMetricKind::MirOperations,
                u64::try_from(mir.operations().len()).unwrap_or(u64::MAX),
            );
        }

        cancellation.check()?;

        Ok((
            DiagnosticResult::new(Some(LoweredUnit::Mir(Box::new(mir))), diagnostics),
            Box::new([]),
        ))
    }

    /// Returns the body that the body check gets, unless it has errors already, and the diagnostics it has so far.
    pub(super) fn body_before_check(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Result<(MirUnit, DiagnosticBag), DiagnosticBag>, FactQueryError> {
        if !self.is_visible_body(key, cancellation)? {
            return self.unchecked_mir(key, cancellation);
        }

        let body = self.visible_body_with_cancellation(key, cancellation)?;
        let diagnostics = body.result().diagnostics().clone();

        Ok(match body.result().value() {
            // Callers of the function keep reading its body, so the body check gets one of its own.
            Some(body) => Ok((body.mir.clone(), diagnostics)),
            None => Err(diagnostics),
        })
    }

    /// Lowers a unit before the body check, unless it has errors already. Also returns the diagnostics it has so far.
    pub(super) fn unchecked_mir(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Result<(MirUnit, DiagnosticBag), DiagnosticBag>, FactQueryError> {
        let unit = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let control_flow = self.control_flow_with_cancellation(key.clone(), cancellation)?;

        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
        let body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;
        let behavior = self.body_behavior_with_cancellation(key.clone(), cancellation)?;

        let (constant_reference_operands, constant_reference_diagnostics) = self.constant_reference_operands(
            unit.result().value(),
            expressions.result().value().types(),
            expressions.result().value().selections(),
            cancellation,
        )?;

        let prepared = self.prepared_body_analysis_with_cancellation(key.clone(), cancellation)?;

        let observations = prepared.result().value().generator_observations();

        let observations = if observations.is_empty() {
            None
        } else {
            let eligible = if key.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
                self.constant_body_template(key.clone(), cancellation)?
                    .result()
                    .value()
                    .as_ref()
                    .is_some_and(|body| body.behavior().execution().constant_eligible())
            } else {
                self.unit_requires_constant_evaluation(key, cancellation)?
            };

            eligible.then_some(observations)
        };

        let completed = self.completed_unit_cleanup(key, cancellation)?;

        let invoked_declarations =
            self.lowering_invoked_declarations(expressions.result().value().selections(), cancellation)?;

        let memory = self.memory_operations_with_cancellation(key.clone(), cancellation)?;

        let asserted_postconditions = self.lowering_asserted_postconditions(key, cancellation)?;

        let diagnostics = DiagnosticBag::merged_all([
            completed.result().diagnostics(),
            unit.result().diagnostics(),
            control_flow.result().diagnostics(),
            expressions.result().diagnostics(),
            patterns.result().diagnostics(),
            storage.result().diagnostics(),
            cleanup.result().diagnostics(),
            body.result().diagnostics(),
            behavior.result().diagnostics(),
            &constant_reference_diagnostics,
            invoked_declarations.diagnostics(),
            asserted_postconditions.diagnostics(),
        ]);

        // A body with a syntax error has no errors of its own here, but also no complete tree to lower. The same goes for
        // a body that uses a type with an error.
        if diagnostics.has_errors()
            || behavior.result().value().is_recovered()
            || storage.result().value().is_recovered()
        {
            return Ok(Err(diagnostics));
        }

        cancellation.check()?;

        let selected_target = self.selected_target().target();

        let target = MirTargetContract::new(
            // MIR owns the immutable target profile independently of compilation state.
            selected_target.profile().clone(),
            selected_target.runtime_abi(),
        );

        let unit_kind = executable_unit_kind(unit.result().value(), &target);

        let native_static_templates =
            self.native_static_templates(expressions.result().value().selections(), cancellation)?;

        let semantic_values = self.semantic_value_store()?;

        let input = LoweringInput::new(
            unit.result().value(),
            observations,
            expressions.result().value().types(),
            patterns.result().value(),
            expressions.result().value().literals(),
            memory.result().value(),
            storage.result().value(),
            cleanup.result().value(),
            expressions.result().value().selections(),
            self.available_compiler_known_symbols(),
            // Lowering owns this small selected-site set independently of the cached proof.
            completed.result().value().clone(),
            behavior.result().value(),
            semantic_values,
            &constant_reference_operands,
            unit_kind,
            target,
            invoked_declarations.value(),
        );

        let runtime_calls = self.runtime_lowering_calls(expressions.result().value().selections(), cancellation)?;

        let erased_requirement_reports =
            self.lowering_erased_requirement_reports(expressions.result().value().selections(), cancellation)?;

        let operator_checks = self.lowering_operator_checks(
            unit.result().value(),
            expressions.result().value().selections(),
            cancellation,
        )?;

        let input = input
            .with_native_static_templates(&native_static_templates)
            .with_runtime_calls(&runtime_calls)
            .with_asserted_postconditions(asserted_postconditions.value().as_ref())
            .with_erased_requirement_reports(&erased_requirement_reports)
            .with_operator_checks(&operator_checks)
            .with_proven_requirements(self.proves_requirements(key, cancellation)?);

        let span = self
            .state
            .fact_runtime
            .profile()
            .map(|profile| profile.start(bray_profile::ProfileOperation::Lowering, None));

        let result = lower_unit(input);

        if let Some(span) = span {
            span.finish(crate::profile::result_outcome(&result));
        }

        let mir = self.remove_empty_admissions(result.map_err(lowering_error)?, cancellation)?;

        Ok(Ok((mir, diagnostics)))
    }

    /// Whether a body has to prove even the asserted requirements of its calls, because it runs at compile time. A static
    /// initializer still checks them, while the initializer of each instance runs.
    pub(super) fn proves_requirements(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        Ok(!key.is_static_initializer() && self.unit_requires_constant_evaluation(key, cancellation)?)
    }

    fn runtime_lowering_calls(
        &self,
        selections: &bray_bound_tree::CheckedSemanticSelections,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(bray_symbols::CallableDefinitionId, bray_runtime_interface::RuntimeAbiRole)>, FactQueryError> {
        let mut calls = Vec::new();

        if self.runtime_roles().is_empty() {
            return Ok(calls);
        }

        for entry in selections.entries() {
            let bray_bound_tree::SemanticSelection::Call(call) = entry.selection() else {
                continue;
            };

            let Some(definition) = call.target().declaration() else {
                continue;
            };

            let bray_symbols::CallableSymbolId::Function(function) = definition.callable_symbol() else {
                continue;
            };

            let Some(role) = super::super::foreign::runtime::runtime_role(self, function)? else {
                continue;
            };

            let contract = self.foreign_callable_contract_with_cancellation(function, cancellation)?;

            if contract
                .value()
                .as_ref()
                .is_some_and(|contract| contract.direction() == bray_symbols::ForeignCallableDirection::Import)
            {
                calls.push((definition, role));
            }
        }

        calls.sort_unstable();
        calls.dedup();

        Ok(calls)
    }

    fn native_static_templates(
        &self,
        selections: &bray_bound_tree::CheckedSemanticSelections,
        cancellation: &CancellationToken,
    ) -> Result<Vec<StaticInstanceTemplateId>, FactQueryError> {
        let mut templates = Vec::new();

        for entry in selections.entries() {
            let bray_bound_tree::SemanticSelection::StaticReference(reference) = entry.selection() else {
                continue;
            };

            let declaration = reference.template().declaration();

            let native = self.foreign_static_contract_with_cancellation(declaration, cancellation)?;

            let source_address = native.value().as_ref().is_some_and(|contract| {
                contract.direction() == bray_symbols::ForeignCallableDirection::Import || contract.is_mutable()
            });

            let imported_address = self
                .imported_native_boundary_with_cancellation(declaration.into(), cancellation)?
                .is_some_and(|boundary| {
                    matches!(
                        boundary.kind(),
                        bray_package_interface::InterfaceNativeBoundaryKind::Static { mutable: true, .. }
                    ) || boundary.direction() == bray_symbols::ForeignCallableDirection::Import
                });

            if source_address || imported_address {
                templates.push(reference.template());
            }
        }

        templates.sort_unstable();
        templates.dedup();

        Ok(templates)
    }

    fn constant_reference_operands(
        &self,
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        selections: &bray_bound_tree::CheckedSemanticSelections,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(bray_bound_tree::BoundExpressionId, MirOperand)>, DiagnosticBag), FactQueryError> {
        let mut operands = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        let references =
            crate::compilation::constant::collect_constant_references(unit, selections, |_, target, instance| {
                if let Some(instance) = instance {
                    return self.resolve_constant_term_reference(
                        instance,
                        None,
                        Default::default(),
                        cancellation,
                        &mut diagnostics,
                    );
                }

                let BoundReferenceTarget::Surface(symbol) = target else {
                    return Ok(ConstantReferenceResolution::Invalid);
                };

                if let AnySymbolId::GenericConstParameter(parameter) = symbol {
                    let term = self
                        .semantic_value_store()?
                        .intern_constant_term(ConstantTermData::Parameter(parameter))
                        .map_err(FactQueryError::SemanticValueStore)?;

                    return Ok(ConstantReferenceResolution::Term(term));
                }

                if bray_symbols::AnyConstantDefinitionId::try_from_any(symbol).is_none() {
                    return Ok(ConstantReferenceResolution::Invalid);
                }

                let term = self.constant_reference_term(symbol)?;

                self.resolve_constant_term_reference(term, None, Default::default(), cancellation, &mut diagnostics)
            })?;

        for (expression, resolution) in references {
            let ty = types
                .expression(expression)
                .expect("checked constant reference retains its result type")
                .ty();

            let operand = match resolution {
                ConstantReferenceResolution::Value(value) => MirOperand::Constant { value, ty },
                ConstantReferenceResolution::Evaluated(result) => MirOperand::Constant { value: result.value(), ty },
                ConstantReferenceResolution::Term(term) => MirOperand::ConstantTerm { term, ty },
                ConstantReferenceResolution::Cycle { .. } | ConstantReferenceResolution::Invalid => continue,
            };

            operands.push((expression, operand));
        }

        operands.sort_unstable_by_key(|(expression, _)| *expression);

        Ok((operands, diagnostics))
    }
}
