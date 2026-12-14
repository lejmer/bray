//! The execution promises that a declaration makes for its body.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{
    CalledCode, EndingRule, ExecutionPromise, Obligations, PermittedChanges, PromiseScan, PromisedEntries, ValueEnding,
};
use bray_checker::{ExecutionObligation, ExecutionVerificationFailure};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirCallTarget, MirCleanupPlan, MirCleanupReport, MirOperationKind, MirUnit};
use bray_source::SourceSpan;
use bray_symbols::{CallableConstness, CallableInstanceData, ExecutionProperty};

use super::super::Compilation;
use super::clauses::source_span;
use super::elaboration::BodyAnalysis;
use crate::compilation::execution_guarantees::guarantee_diagnostic;
use crate::fact::{CancellationToken, FactQueryError};

/// The execution promises of a body's own declaration, each with where the source states it.
#[derive(Default)]
pub(super) struct OwnPromises {
    pub(super) promises: Vec<ExecutionPromise>,
    sources: Vec<(ExecutionObligation, SourceSpan)>,
}

impl Compilation {
    /// Returns what the declaration or the lambda of a body promises about its execution.
    pub(super) fn own_promises(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<OwnPromises, FactQueryError> {
        let mut own = OwnPromises::default();

        if !matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
            return Ok(own);
        }

        let declaration = self.execution_unit_declaration(key)?;

        // The check of the declaration reports these errors.
        if declaration.diagnostics().has_errors() {
            return Ok(own);
        }

        let is_constant = self.unit_requires_constant_evaluation(key, cancellation)?;

        for domain in declaration.value().domains() {
            if domain.properties.is_empty() {
                continue;
            }

            let entry = if domain.guards.is_empty() {
                Vec::new()
            } else {
                let inputs = self.execution_unit_inputs(key, cancellation)?;

                let conditions = self.domain_conditions(key, &inputs, &domain.guards, &[], &|_| false, cancellation)?;

                // The check of the declaration reports a guard that no condition expresses.
                if conditions.diagnostics().has_errors() {
                    continue;
                }

                conditions.into_parts().0.entry
            };

            for declared in &domain.properties {
                let guard = (!entry.is_empty()).then_some(declared.source.into());

                own.sources
                    .push((ExecutionObligation::Property(declared.property, guard), declared.source));

                let permitted = match declared.property {
                    ExecutionProperty::Pure | ExecutionProperty::Total => PermittedChanges::Nothing,
                    ExecutionProperty::Confined if is_constant => PermittedChanges::Inputs,
                    ExecutionProperty::Confined => PermittedChanges::Anything,
                };

                own.promises.push(ExecutionPromise {
                    entry: entry.clone(),
                    property: declared.property,
                    permitted,
                });
            }
        }

        if is_constant {
            for property in CallableConstness::Constant.execution_properties() {
                let is_declared =
                    |promise: &ExecutionPromise| promise.property.implies(*property) && promise.entry.is_empty();

                if own.promises.iter().any(is_declared) {
                    continue;
                }

                own.sources.push((
                    ExecutionObligation::Property(*property, None),
                    source_span(key.source().syntax()),
                ));

                // A `const` function may change what its parameters and its receiver lead to.
                own.promises.push(ExecutionPromise {
                    entry: Vec::new(),
                    property: *property,
                    permitted: PermittedChanges::Inputs,
                });
            }
        }

        Ok(own)
    }

    /// Returns the errors for the execution promises that a body doesn't keep.
    pub(super) fn promise_errors(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        own: &OwnPromises,
        obligations: &Obligations<'_>,
        plan: Option<&MirCleanupPlan>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut errors = DiagnosticBag::new();

        if own.promises.is_empty() {
            return Ok(errors);
        }

        let promised = self.called_promises(analysis.mir, cancellation)?;

        let broken = self.with_promise_scan(analysis, key, &promised, cancellation, |scan, rule| {
            let mut breaches = scan.breaches(&own.promises);

            if let Some(plan) = plan {
                breaches.extend(scan.ending_breaches(plan, &own.promises, rule)?);
            }

            obligations
                .broken_promises(&breaches)
                .map_err(FactQueryError::SemanticValueStore)
        })?;

        let mut reported = None;

        for (position, (obligation, source)) in own.sources.iter().enumerate() {
            // `const` is one promise in the source, although it stands for several properties.
            if reported == Some(*source) {
                continue;
            }

            // One reason is enough for each promise.
            let Some(broken) = broken.iter().find(|broken| broken.promise == position) else {
                continue;
            };

            reported = Some(*source);

            errors.add(guarantee_diagnostic(
                *obligation,
                *source,
                ExecutionVerificationFailure {
                    condition: None,
                    source: broken.source.map_or(*source, |source| source_span(source.syntax())),
                    cause: broken.cause,
                },
            ));
        }

        Ok(errors)
    }

    /// Returns the execution properties that a default value keeps for every input.
    pub(super) fn default_properties(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ExecutionProperty>, FactQueryError> {
        // A default doesn't look into what its calls promise for some inputs only.
        let promised = BTreeMap::new();

        self.with_promise_scan(analysis, key, &promised, cancellation, |scan, rule| scan.kept_properties(rule))
    }

    /// Returns what the declarations that a body calls promise in some domains only.
    fn called_promises(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<CalledPromises, FactQueryError> {
        let mut seen = BTreeSet::new();
        let mut promised = CalledPromises::new();

        for operation in mir.operations() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let (MirCallTarget::Direct(callee), Some(behaviors)) = (call.target(), call.phase_behaviors()) else {
                continue;
            };

            let unconditional = behaviors.body().execution_properties();

            if [ExecutionProperty::Pure, ExecutionProperty::Total]
                .iter()
                .all(|property| unconditional.contains(property))
                || !seen.insert(callee.instance())
            {
                continue;
            }

            let contract = self.declared_execution_contract(callee.instance(), cancellation)?;

            for domain in contract.domains.iter() {
                let kept = ExecutionProperty::ALL
                    .into_iter()
                    .filter(|property| domain.properties.iter().any(|declared| declared.implies(*property)));

                for property in kept {
                    promised
                        .entry((callee.instance(), property))
                        .or_default()
                        .push(Arc::clone(&domain.entry));
                }
            }
        }

        Ok(promised)
    }

    fn with_promise_scan<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        promised: &CalledPromises,
        cancellation: &CancellationToken,
        check: impl FnOnce(&PromiseScan<'_>, &mut EndingRule<'_, FactQueryError>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let BodyAnalysis { mir, facts, loans, terms, defaults, .. } = *analysis;
        let body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;
        let checked = body.result().value().asynchronous();
        let mut reporting_ends = BTreeSet::new();

        for (id, operation) in mir.operations_with_ids() {
            if let Some(ty) = operation.kind().ended_type()
                && self.end_effects(ty, ValueEnding::Whole, checked, cancellation)?.report != MirCleanupReport::Nothing
            {
                reporting_ends.insert(id);
            }
        }

        let code = CalledCode {
            needless_admissions: &self.empty_admissions(mir, cancellation)?,
            reporting_ends: &reporting_ends,
            defaults,
            promised,
        };

        let mut rule = |ty, ending, property| self.ending_promise(ty, ending, property, checked, cancellation);

        check(&PromiseScan::new(mir, facts, loans, terms, &code), &mut rule)
    }
}

/// The entry conditions of the domains in which a callee promises a property.
type CalledPromises = BTreeMap<(CallableInstanceData, ExecutionProperty), PromisedEntries>;
