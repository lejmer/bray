use std::sync::Arc;

use bray_bound_tree::{BoundReferenceTarget, BoundUnit, BoundUnitKey, BoundUnitKind, CheckedExpressionTypes};
use bray_checker::ConstantReferenceResolution;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_ir::{MirOperand, MirUnit};
use bray_lowering::{CompileTimeUnit, LoweredUnit, LoweringError, LoweringInput, executable_unit_kind, lower_unit};
use bray_symbols::{AnyLocalSymbolId, AnySymbolId, StaticInstanceTemplateId};

use super::super::Compilation;
use super::elaboration::{CheckedBody, PlannedCleanup};
use super::proofs::BodyProofs;
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, QueryPriority};

type LoweredUnitComputation = (DiagnosticResult<Option<LoweredUnit>>, Box<[bray_binder::BinderDependency]>);
type UnitCheckComputation = (DiagnosticResult<bool>, Box<[bray_binder::BinderDependency]>);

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
        self.lowered_unit_with_cancellation(key, &self.state.cancellation)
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

        let published = self.unit_query_with_priority(
            &self.state.lowered_units,
            CompilationFactKey::LoweredUnit(key.clone()),
            key.clone(),
            cancellation,
            priority,
            |cancellation| self.compute_lowered_unit(&key, cancellation),
        )?;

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
        self.state.fact_runtime.record_answered_request(&fact)?;

        Ok(Some(Arc::clone(lowered)))
    }

    pub(in crate::compilation) fn lowered_unit_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<Option<LoweredUnit>>>, FactQueryError> {
        let priority = self.state.fact_runtime.current_priority()?.unwrap_or(QueryPriority::Normal);

        self.lowered_unit_with_priority(key, cancellation, priority)
    }

    /// Returns whether a unit can be lowered, with everything that its lowering reports.
    ///
    /// A compilation that generates code lowers each unit that it checks, so there the check shares that work. The others
    /// leave out what only the code needs, such as which of its checks never fail.
    pub(in crate::compilation) fn unit_check_with_cancellation(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<bool>, FactQueryError> {
        if self.state.codegen.is_some() && CompileTimeUnit::try_new(key.clone()).is_none() {
            let lowered = self.lowered_unit_with_cancellation(key.clone(), cancellation)?;

            return Ok(DiagnosticResult::new(lowered.value().is_some(), lowered.diagnostics().clone()));
        }

        let checked = self.unit_query(
            &self.state.unit_checks,
            CompilationFactKey::UnitCheck(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| self.compute_unit_check(key, cancellation),
        )?;

        Ok(DiagnosticResult::clone(checked.result()))
    }

    fn compute_unit_check(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<UnitCheckComputation, FactQueryError> {
        let result = match CompileTimeUnit::try_new(key.clone()) {
            Some(unit) => DiagnosticResult::new(true, self.condition_errors(&unit, cancellation)?),
            None => {
                let (body, diagnostics) = self.checked_body(key, cancellation, |_, _| Ok(()))?;

                DiagnosticResult::new(body.is_some(), diagnostics)
            }
        };

        Ok((result, Box::new([])))
    }

    /// Lowers and checks the body of a unit, and returns it unless it has errors.
    fn checked_body<T>(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        derive: impl FnOnce(&BodyProofs<'_>, PlannedCleanup) -> Result<T, FactQueryError>,
    ) -> Result<(Option<CheckedBody<T>>, DiagnosticBag), FactQueryError> {
        let (mir, diagnostics) = match self.body_before_check(key, cancellation)? {
            Ok(lowered) => lowered,
            Err(diagnostics) => return Ok((None, diagnostics)),
        };

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let unread = self.unread_store_warnings(key, &mir, cancellation)?;

        Ok(
            match self.check_lowered_body(mir, key, storage.result().value(), cancellation, derive)? {
                Ok(body) => (Some(body), diagnostics.merged(&unread)),
                Err(errors) => (None, diagnostics.merged(&errors)),
            },
        )
    }

    fn compute_lowered_unit(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<LoweredUnitComputation, FactQueryError> {
        // The lowering result owns the same immutable unit identity independently of binding.
        if let Some(unit) = CompileTimeUnit::try_new(key.clone()) {
            let check = self.unit_check_with_cancellation(key, cancellation)?;

            return Ok((
                DiagnosticResult::new(Some(LoweredUnit::CompileTime(unit)), check.diagnostics().clone()),
                Box::new([]),
            ));
        }

        let (body, diagnostics) = self.checked_body(key, cancellation, Self::decide_elaboration)?;

        let Some(body) = body else {
            return Ok((DiagnosticResult::new(None, diagnostics), Box::new([])));
        };

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;

        let (mir, targets) = self.elaborate_checked_body(body, key, storage.result().value(), cancellation)?;

        let mir = bray_lowering::expand_sequence_calls(
            mir,
            self.semantic_value_store()?,
            self.available_compiler_known_symbols(),
        )
        .map_err(lowering_error)?;

        let mir = self.prune_lowered_cleanup(mir, cleanup.result().value(), cancellation)?;
        let mir = self.lay_out_receiver_record(mir)?;
        let mir = bray_lowering::record_assumed_targets(mir, targets);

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

    /// Returns the body that the flow checker gets, unless it has errors already, and the diagnostics it has so far.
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
            // Callers of the function keep reading its body, so the flow checker gets one of its own.
            Some(body) => Ok((body.mir.clone(), diagnostics)),
            None => Err(diagnostics),
        })
    }

    /// Lowers a unit before the flow checker runs, unless it has errors already. Also returns the diagnostics it has so
    /// far.
    pub(super) fn unchecked_mir(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Result<(MirUnit, DiagnosticBag), DiagnosticBag>, FactQueryError> {
        let unit = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
        let execution_requirements = self.declared_unit_execution_requirements(key, cancellation)?;

        let (constant_reference_operands, constant_reference_diagnostics) = self.constant_reference_operands(
            unit.result().value(),
            expressions.result().value().types(),
            expressions.result().value().selections(),
            cancellation,
        )?;

        let generators = self.generator_observations(key, cancellation)?;

        let observations = (!generators.is_empty()).then_some(&generators);

        let invoked_declarations =
            self.lowering_invoked_declarations(key, expressions.result().value().selections(), cancellation)?;

        let memory = self.memory_operations_with_cancellation(key.clone(), cancellation)?;

        let body_checks = self.lowering_body_checks(key, cancellation)?;

        let diagnostics = DiagnosticBag::merged_all([
            unit.result().diagnostics(),
            expressions.result().diagnostics(),
            patterns.result().diagnostics(),
            storage.result().diagnostics(),
            cleanup.result().diagnostics(),
            execution_requirements.diagnostics(),
            &constant_reference_diagnostics,
            invoked_declarations.diagnostics(),
            body_checks.diagnostics(),
        ]);

        // A body with a syntax error has no errors of its own here, but also no complete tree to lower. The same goes for
        // a body that uses a type with an error, even if only its declaration names the type.
        if diagnostics.has_errors()
            || unit.result().value().tree().is_recovered()
            || patterns.result().value().is_recovered()
            || storage.result().value().is_recovered()
            || cleanup.result().value().is_recovered()
            || Self::calls_recovered_requirement(expressions.result().value().selections())
        {
            return Ok(Err(diagnostics));
        }

        cancellation.check()?;

        let target = self.mir_target();

        let unit_kind = executable_unit_kind(unit.result().value(), &target);

        let native_static_templates =
            self.native_static_templates(expressions.result().value().selections(), cancellation)?;

        let semantic_values = self.semantic_value_store()?;

        let execution_requirements = execution_requirements.value().iter().copied().collect::<Vec<_>>();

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
            &execution_requirements,
            semantic_values,
            &constant_reference_operands,
            unit_kind,
            target,
            &invoked_declarations.value().0,
        );

        let runtime_calls = self.runtime_lowering_calls(expressions.result().value().selections(), cancellation)?;

        let (present_result_calls, presents_result) =
            self.lowering_present_results(key, expressions.result().value().selections(), cancellation)?;

        let erased_requirement_reports =
            self.lowering_erased_requirement_reports(expressions.result().value().selections(), cancellation)?;

        let operator_checks = self.lowering_operator_checks(
            unit.result().value(),
            expressions.result().value().selections(),
            cancellation,
        )?;

        let bounds_reports = self.lowering_bounds_reports(unit.result().value(), cancellation)?;

        let input = input
            .with_native_static_templates(&native_static_templates)
            .with_runtime_calls(&runtime_calls)
            .with_present_results(&present_result_calls, presents_result)
            .with_foreign_abi(self.has_foreign_abi(key, cancellation)?)
            .with_restated_members(&invoked_declarations.value().1)
            .with_body_checks(body_checks.value().as_ref())
            .with_erased_requirement_reports(&erased_requirement_reports)
            .with_operator_checks(&operator_checks)
            .with_bounds_reports(bounds_reports)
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

        let mir =
            self.remove_empty_admissions(result.map_err(lowering_error)?, cleanup.result().value(), cancellation)?;

        let mir = self.with_known_promises(mir, &KnownConditions::of_unit(key), cancellation)?;

        Ok(Ok((mir, diagnostics)))
    }

    /// Whether a unit is the body of a callable with another ABI than Bray's.
    fn has_foreign_abi(&self, key: &BoundUnitKey, cancellation: &CancellationToken) -> Result<bool, FactQueryError> {
        let abi = match key.kind() {
            BoundUnitKind::CallableBody => {
                let callable = self.body_callable(key)?.expect("a callable body belongs to a callable");

                crate::compilation::behavior::callable_abi(&self.binding_context(cancellation)?, callable)?
            }
            BoundUnitKind::AnonymousCallable => {
                let ty = self.anonymous_callable_type(key, cancellation)?;

                let bray_symbols::TypeData::Callable(callable) = self.semantic_value_store()?.type_data(ty) else {
                    panic!("a lambda has a callable type: {ty:?}");
                };

                callable.abi()
            }
            _ => bray_symbols::CallableAbi::Bray,
        };

        Ok(abi != bray_symbols::CallableAbi::Bray)
    }

    /// Whether a body has to prove even the asserted requirements of its calls, because it runs at compile time. The
    /// evaluation of an initializer checks them.
    pub(super) fn proves_requirements(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let is_initializer = matches!(key.kind(), BoundUnitKind::ConstantTemplate | BoundUnitKind::EmbeddedConstant);

        Ok(!is_initializer && self.unit_requires_constant_evaluation(key, cancellation)?)
    }

    /// Returns the declarations that calls and iterations call, and whether the body's own declaration, that declare `T` where the trait member
    /// they stand for returns `T?`.
    fn lowering_present_results(
        &self,
        key: &BoundUnitKey,
        selections: &bray_bound_tree::CheckedSemanticSelections,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<bray_symbols::CallableDefinitionId>, bool), FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;
        let mut calls = Vec::new();

        for entry in selections.entries() {
            let definition = match entry.selection() {
                bray_bound_tree::SemanticSelection::Call(call) => call.target().declaration(),
                bray_bound_tree::SemanticSelection::Iteration(iteration) => Some(iteration.next().definition()),
                _ => None,
            };

            let Some(definition) = definition else {
                continue;
            };

            if crate::compilation::implementation::presents_optional_trait_result(
                &binding_context,
                definition.callable_symbol(),
            )? {
                calls.push(definition);
            }
        }

        calls.sort_unstable();
        calls.dedup();

        let body = match self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .and_then(bray_symbols::CallableSymbolId::try_from_any)
        {
            Some(callable) => {
                crate::compilation::implementation::presents_optional_trait_result(&binding_context, callable)?
            }
            None => false,
        };

        Ok((calls, body))
    }

    pub(super) fn runtime_lowering_calls(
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

            if self.is_native_static(declaration, cancellation)? {
                templates.push(reference.template());
            }
        }

        templates.sort_unstable();
        templates.dedup();

        Ok(templates)
    }

    /// Returns whether a reference to a static gives a raw pointer to native storage.
    pub(super) fn is_native_static(
        &self,
        declaration: bray_symbols::StaticSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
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

        Ok(source_address || imported_address)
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
                    return self
                        .resolve_constant_term_reference(
                            instance,
                            None,
                            bray_checker::ConstantEvaluationLimits::default().call_depth(),
                            cancellation,
                            &mut diagnostics,
                        )
                        .map(Some);
                }

                let symbol = match target {
                    BoundReferenceTarget::Surface(symbol) => symbol,
                    BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => {
                        return self
                            .block_constant_reference(unit, constant, cancellation, &mut diagnostics)
                            .map(Some);
                    }
                    BoundReferenceTarget::Local(_) => return Ok(None),
                    BoundReferenceTarget::Entry(_) => panic!("a constant reference names a declaration, not `old`"),
                };

                if let AnySymbolId::GenericConstParameter(parameter) = symbol {
                    let term = self.const_parameter_term(unit.key(), parameter, cancellation)?;

                    return Ok(Some(ConstantReferenceResolution::Term(term)));
                }

                if bray_symbols::AnyConstantDefinitionId::try_from_any(symbol).is_none() {
                    return Ok(None);
                }

                let term = self.constant_reference_term(unit.key(), symbol, cancellation)?;

                self.resolve_constant_term_reference(
                    term,
                    None,
                    bray_checker::ConstantEvaluationLimits::default().call_depth(),
                    cancellation,
                    &mut diagnostics,
                )
                .map(Some)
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
