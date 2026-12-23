use std::collections::{BTreeMap, BTreeSet};

use bray_base::strongly_connected_components;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{BodyLocation, CallSizes, CalledWith, InputSize, RecursiveCall, endless_call, input_sizes};
use bray_checker::{ExecutionObligation, ExecutionVerificationFailure};
use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticExecutionProofFailure, DiagnosticKind};
use bray_ir::{MirCleanupPlan, MirPlace, MirUnit};
use bray_lowering::{EndCalls, LoweredUnit};
use bray_symbols::{ExecutionProperty, SemanticValueStore, TypeId};

use super::super::super::Compilation;
use super::super::clauses::source_span;
use super::passed::Run;
use super::reached::{Inputs, Reached, ReachedCall};
use crate::compilation::execution_guarantees::guarantee_diagnostic;
use crate::fact::{CancellationToken, FactQueryError};

/// The bodies that promise to end normally, with the bodies that each one can run.
type TotalBodies = BTreeMap<BoundUnitKey, BTreeSet<BoundUnitKey>>;

impl Compilation {
    /// Returns the errors for the bodies among `roots`, and those that they can run, that promise to end normally and may
    /// call themselves forever.
    pub(in crate::compilation) fn recursion_errors(
        &self,
        roots: &[BoundUnitKey],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let bodies = self.total_bodies(roots, cancellation)?;
        let keys = bodies.keys().collect::<Vec<_>>();

        let callees = bodies
            .values()
            .map(|reached| {
                reached
                    .iter()
                    .filter_map(|callee| keys.binary_search(&callee).ok())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();

        let groups = strongly_connected_components(0..keys.len(), |body| callees[body].iter().copied())
            .into_iter()
            .filter(|group| group.len() > 1 || callees[group[0]].contains(&group[0]))
            .map(|group| {
                let mut group = group.into_iter().map(|body| keys[body].clone()).collect::<Vec<_>>();

                group.sort();

                group
            })
            .collect::<Vec<_>>();

        let errors = self
            .state
            .fact_runtime
            .map_indexed(groups.len(), |group| self.group_errors(&groups[group], &bodies, cancellation))?;

        let mut diagnostics = DiagnosticBag::new();

        for errors in errors {
            diagnostics.add_range(errors?);
        }

        Ok(diagnostics)
    }

    /// Finds the bodies that promise to end normally among `roots` and the bodies that they can run.
    fn total_bodies(
        &self,
        roots: &[BoundUnitKey],
        cancellation: &CancellationToken,
    ) -> Result<TotalBodies, FactQueryError> {
        let mut pending = roots
            .iter()
            .filter(|key| {
                matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::RuntimeDefault)
                    || key.computes_constant()
            })
            .cloned()
            .collect::<BTreeSet<_>>();

        let mut seen = pending.clone();
        let mut bodies = BTreeMap::new();

        while !pending.is_empty() {
            let keys = std::mem::take(&mut pending).into_iter().collect::<Vec<_>>();

            let reached = self.state.fact_runtime.map_indexed(keys.len(), |body| {
                cancellation.check()?;

                self.reached_bodies(&keys[body], cancellation)
            })?;

            for (key, reached) in keys.into_iter().zip(reached) {
                let Some(reached) = reached? else {
                    continue;
                };

                // A lambda isn't a declaration, so only the body that contains it leads to it.
                pending.extend(reached.iter().filter(|key| seen.insert((*key).clone())).cloned());
                bodies.insert(key, reached);
            }
        }

        Ok(bodies)
    }

    /// Returns what a body can run, unless it doesn't promise to end normally or has errors.
    fn reached_bodies(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<BTreeSet<BoundUnitKey>>, FactQueryError> {
        let is_total = if key.is_static_initializer() || key.computes_constant() {
            true
        } else if key.kind() == BoundUnitKind::RuntimeDefault {
            let body = self.visible_body_with_cancellation(key, cancellation)?;
            let body = body.result().value().as_ref();

            body.is_some_and(|body| body.facts().keeps_apart_from_capacity(ExecutionProperty::Total))
        } else {
            !self.total_scopes(key, cancellation)?.is_empty()
        };

        if !is_total {
            return Ok(None);
        }

        let lowered = self.lowered_unit_with_cancellation(key.clone(), cancellation)?;
        let constant;

        let mir = match lowered.value() {
            Some(LoweredUnit::Mir(mir)) => mir.as_ref(),
            // The code of a constant only runs in the compiler, so its lowering keeps no body.
            Some(LoweredUnit::CompileTime(_)) if key.computes_constant() => {
                // The check of the constant itself reports what is wrong with its code.
                let Some((body, _)) = self.body_before_check(key, cancellation)?.ok() else {
                    return Ok(None);
                };

                constant = body;

                &constant
            }
            _ => return Ok(None),
        };

        let mut reached = Reached::default();

        for operation in mir.operations() {
            self.add_operation(operation, &mut reached, cancellation)?;
        }

        self.add_outside_operations(key, mir, &mut reached, cancellation)?;

        Ok(Some(reached.into_bodies()))
    }

    /// Returns the error for bodies that call each other, when nothing shows that they end.
    fn group_errors(
        &self,
        group: &[BoundUnitKey],
        bodies: &TotalBodies,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut units = Vec::new();

        for key in group {
            // A default value and an initializer have no promise for which their calls could be compared.
            units.push(
                if matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
                    self.body_before_check(key, cancellation)?.ok().map(|(mir, _)| mir)
                } else {
                    None
                },
            );
        }

        let constants = self.semantic_value_store()?;

        let sizes = units
            .iter()
            .map(|unit| {
                unit.as_ref().map_or_else(Vec::new, |unit| {
                    input_sizes(unit, constants, &|ty| self.integer_representation(constants, ty))
                })
            })
            .collect::<Vec<_>>();

        let mut calls = Vec::new();

        for (caller, (key, unit)) in group.iter().zip(units).enumerate() {
            if let Some(unit) = unit {
                calls.extend(self.compared_calls(unit, caller, (group, &sizes), cancellation)?);
            } else {
                calls.extend(
                    (0..group.len())
                        .filter(|callee| bodies[key].contains(&group[*callee]))
                        .map(|callee| CallSizes::unknown(caller, callee, None)),
                );
            }
        }

        let counts = sizes.iter().map(Vec::len).collect::<Vec<_>>();
        let mut errors = DiagnosticBag::new();

        let Some(call) = endless_call(&calls, &counts) else {
            return Ok(errors);
        };

        let caller = &group[call.caller()];

        let source = source_span(call.source().map_or_else(|| caller.source().syntax(), |source| source.syntax()));

        if group.iter().all(BoundUnitKey::computes_constant) {
            errors.add(bray_checker::constant_cycle_diagnostic(source));

            return Ok(errors);
        }

        let cause = DiagnosticExecutionProofFailure::UnboundedRecursion;

        // Only the default of a `const` function's parameter promises to end, so another body that relies on any other
        // default gets the error.
        for key in std::iter::once(caller).chain(group) {
            if let Some((_, promises)) = self.total_scopes(key, cancellation)?.first() {
                errors.add(promises.broken_total(source, cause));

                return Ok(errors);
            }
        }

        // A constant that needs only itself has no such body.
        if let Some(constant) = group.iter().find(|key| key.computes_constant()) {
            let total = ExecutionObligation::Property(ExecutionProperty::Total, None);
            let failure = ExecutionVerificationFailure { condition: None, source, cause };

            errors.add(guarantee_diagnostic(total, source_span(constant.source().syntax()), failure));
        }

        Ok(errors)
    }

    /// Returns the errors of evaluating a unit. Code that calls itself forever gets the error for that, and not another
    /// one because its evaluation doesn't end either.
    pub(in crate::compilation) fn evaluation_errors(
        &self,
        unit: &BoundUnitKey,
        diagnostics: DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let is_endless = |diagnostic: &Diagnostic| {
            matches!(
                diagnostic.kind(),
                DiagnosticKind::CheckingCyclicConstantDefinition
                    | DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded
            )
        };

        if !diagnostics.iter().any(is_endless) {
            return Ok(diagnostics);
        }

        let mut errors = match self.recursion_errors(std::slice::from_ref(unit), cancellation) {
            Ok(errors) if errors.has_errors() => errors,
            Ok(_) | Err(FactQueryError::Cycle(_)) => return Ok(diagnostics),
            Err(error) => return Err(error),
        };

        errors.extend(diagnostics.iter().filter(|diagnostic| !is_endless(diagnostic)).cloned());

        Ok(errors)
    }

    pub(super) fn integer_representation(
        &self,
        values: &SemanticValueStore,
        ty: TypeId,
    ) -> Option<IntegerRepresentation> {
        self.available_compiler_known_symbols()
            .type_representation(values, ty)
            .and_then(RepresentationRole::integer_representation)
    }

    /// Compares the sizes of the inputs in the calls of a body that stay inside of a group, wherever the body promises to
    /// end normally.
    fn compared_calls(
        &self,
        unit: MirUnit,
        caller: usize,
        (group, sizes): (&[BoundUnitKey], &[Vec<InputSize>]),
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallSizes>, FactQueryError> {
        let key = &group[caller];
        let outside = self.calls_outside_operations(key, &unit, cancellation)?;

        let mut compared = Vec::new();

        for (scope, _) in self.total_scopes(key, cancellation)? {
            let (unit, checked_as) = self.body_in_scope(&unit, key, scope.as_ref(), cancellation)?;

            let (_, found) = self.analyze_body(unit, &EndCalls::new(), key, checked_as, cancellation, |analysis| {
                self.with_proofs(analysis, key, cancellation, |proofs| {
                    let plan = self.planned_cleanup(key, analysis, proofs, cancellation)?.map(|(plan, _)| plan);

                    let calls = self.calls_of(analysis.mir, plan.as_ref(), cancellation)?;
                    let all = calls.iter().map(|(_, call, _)| call).chain(&outside);
                    let passed = self.passed_inputs(all, cancellation)?;

                    // The bodies of the group that a call runs, with how their inputs compare to those of the call.
                    let run_in_group = |call: &ReachedCall| {
                        let run = self.run_by(call, &passed, cancellation)?.into_iter();

                        Ok::<_, FactQueryError>(run.filter_map(|(run, changes)| match run {
                            Run::Body(body) => Some((group.binary_search(&body).ok()?, changes)),
                            Run::Member(..) => None,
                        }))
                    };

                    let mut recursive = Vec::new();

                    for (location, call, with) in &calls {
                        recursive.extend(run_in_group(call)?.map(|(callee, changes)| RecursiveCall {
                            location: *location,
                            callee,
                            with: match changes {
                                Some(changes) => CalledWith::Through { with: Box::new(with.clone()), changes },
                                None => with.clone(),
                            },
                        }));
                    }

                    let mut compared = proofs
                        .obligations
                        .call_sizes(caller, sizes, &recursive)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    for call in &outside {
                        let run = run_in_group(call)?;

                        compared.extend(run.map(|(callee, _)| CallSizes::unknown(caller, callee, None)));
                    }

                    Ok(compared)
                })
            })?;

            compared.extend(found);
        }

        Ok(compared)
    }

    /// Returns the calls that the operations and the planned ends of a body make, with what each one gets.
    pub(super) fn calls_of(
        &self,
        mir: &MirUnit,
        plan: Option<&MirCleanupPlan>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(BodyLocation, ReachedCall, CalledWith)>, FactQueryError> {
        let mut calls = Vec::new();

        let mut add = |location, reached: Reached, ended: Option<&MirPlace>| {
            calls.extend(reached.calls.into_iter().map(|call| {
                let with = match (call.inputs, ended) {
                    (Inputs::Operands | Inputs::OperandParts, _) => {
                        CalledWith::Operands { inside: call.inputs == Inputs::OperandParts }
                    }
                    (Inputs::Ended | Inputs::EndedPart, Some(place)) => CalledWith::Ended {
                        place: place.clone(),
                        inside: call.inputs == Inputs::EndedPart,
                    },
                    _ => CalledWith::Anything,
                };

                (location, call, with)
            }));
        };

        for (id, operation) in mir.operations_with_ids() {
            // The plan has the ends that replace the candidates.
            if mir.cleanup_candidates().binary_search(&id).is_ok() {
                continue;
            }

            let mut reached = Reached::default();

            self.add_operation(operation, &mut reached, cancellation)?;

            add(BodyLocation::Operation(id), reached, None);
        }

        for exit in plan.into_iter().flat_map(MirCleanupPlan::exits) {
            for end in exit.ends() {
                let mut reached = Reached::default();

                self.add_end(end, &mut reached, cancellation)?;

                add(BodyLocation::Operation(exit.candidates()[0]), reached, Some(end.place()));
            }
        }

        Ok(calls)
    }

    /// Returns the calls that a body can lead to without an operation that makes them.
    pub(super) fn calls_outside_operations(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ReachedCall>, FactQueryError> {
        let mut reached = Reached::default();

        self.add_outside_operations(key, mir, &mut reached, cancellation)?;

        Ok(reached.calls)
    }

    fn add_outside_operations(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        for storage in mir.storages() {
            self.add_static(storage, reached)?;
        }

        self.add_constants(mir, reached, cancellation)?;

        self.add_relied_requirements(key, mir, reached, cancellation)
    }
}
