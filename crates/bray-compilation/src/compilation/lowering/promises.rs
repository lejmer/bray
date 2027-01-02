//! The execution promises that a declaration makes for its body.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundAssignmentOperator, BoundExpression, BoundUnit, BoundUnitKey, BoundUnitKind};
use bray_checker::flow::{
    CalledCode, EndingRule, ExecutionPromise, Obligations, PromiseScan, PromisedEffect, PromisedEntries, ValueEnding,
    WriteSet,
};
use bray_checker::{ExecutionObligation, ExecutionVerificationFailure, constant_eligibility_diagnostic};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticExecutionProofFailure, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_ir::{MirCleanupPlan, MirCleanupReport, MirOperationId, MirOperationKind, MirUnit};
use bray_source::SourceSpan;
use bray_symbols::{CallFacts, CallableConstness, ConstantTermId, ExecutionProperty};

use super::super::Compilation;
use super::clauses::source_span;
use super::elaboration::BodyAnalysis;
use super::guarded::StaticGuardScope;
use super::limited::BodyScope;
use super::visible::definition;
use crate::compilation::execution_guarantees::{guarantee_diagnostic, hinted_guarantee_diagnostic};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

/// The execution promises of a body's own declaration, each with where the source states it.
#[derive(Default)]
pub(super) struct OwnPromises {
    pub(super) promises: Vec<ExecutionPromise>,
    sources: Vec<PromiseSource>,
}

/// Where the source states a promise.
#[derive(Clone, Copy, Eq, PartialEq)]
enum PromiseSource {
    /// An execution property. `const` is one promise in the source, although it stands for several properties.
    Property(ExecutionObligation, SourceSpan),
    /// What limits the write set: a `writes(...)` clause, or the declaration as a whole when its trait has the clause.
    WriteSet(SourceSpan),
    /// What only the compiler evaluates, or what it must be able to evaluate.
    Constant(SourceSpan),
}

impl PromiseSource {
    const fn span(self) -> SourceSpan {
        match self {
            Self::Property(_, source) | Self::WriteSet(source) | Self::Constant(source) => source,
        }
    }

    /// Returns the error for a broken promise. `operator_note` says how the source can meet the requirement of a
    /// built-in operator, when that is what breaks it.
    fn diagnostic(
        self,
        failure: ExecutionVerificationFailure<SourceSpan>,
        unit: &BoundUnit,
        operator_note: Option<DiagnosticNote>,
    ) -> Diagnostic {
        match self {
            Self::Property(obligation, source) => match operator_note {
                Some(_) => hinted_guarantee_diagnostic(obligation, source, failure, operator_note),
                None => guarantee_diagnostic(obligation, source, failure),
            },
            Self::WriteSet(source) => exceeded_write_set(source, &failure),
            // A constant has to end like a `const` function, so it gets the same error.
            Self::Constant(source) if failure.cause == DiagnosticExecutionProofFailure::UnboundedLoop => {
                let total = ExecutionObligation::Property(ExecutionProperty::Total, None);

                guarantee_diagnostic(total, source, failure)
            }
            Self::Constant(_) => {
                let diagnostic = constant_eligibility_diagnostic(unit, failure.source);

                match operator_note {
                    Some(note) => diagnostic.with_note(note),
                    None => diagnostic,
                }
            }
        }
    }
}

impl OwnPromises {
    /// Returns how many times the declaration promises that the body ends normally, each time for some inputs.
    fn total_promises(&self) -> usize {
        self.promises
            .iter()
            .filter(|promise| promise.effect == PromisedEffect::Total)
            .count()
    }

    /// Returns the error for a body that promises to end normally, when something at `source` may keep it from that.
    ///
    /// # Panics
    ///
    /// Panics when the body doesn't promise that.
    pub(super) fn broken_total(&self, source: SourceSpan, cause: DiagnosticExecutionProofFailure) -> Diagnostic {
        let position = self
            .promises
            .iter()
            .position(|promise| promise.effect == PromisedEffect::Total)
            .expect("the body promises to end normally");

        let failure = ExecutionVerificationFailure { condition: None, source, cause };

        let PromiseSource::Property(obligation, stated) = self.sources[position] else {
            panic!("only a property promises that a body ends normally");
        };

        guarantee_diagnostic(obligation, stated, failure)
    }

    /// Adds what every condition promises: the compiler evaluates it, it ends normally, and it only observes.
    fn add_observation(&mut self, source: SourceSpan) {
        self.add(&[], [PromisedEffect::Constant], PromiseSource::Constant(source));

        for property in [ExecutionProperty::Pure, ExecutionProperty::Total] {
            let obligation = ExecutionObligation::Property(property, None);

            self.add(&[], PromisedEffect::of(property), PromiseSource::Property(obligation, source));
        }
    }

    /// Adds what `const` promises: the compiler can evaluate the code, and it has the properties of a `const` function.
    /// `effects` returns the limits that such a property stands for.
    fn add_constant(&mut self, source: SourceSpan, effects: fn(ExecutionProperty) -> Vec<PromisedEffect>) {
        self.add(&[], [PromisedEffect::Constant], PromiseSource::Constant(source));

        for property in CallableConstness::Constant.execution_properties() {
            let obligation = ExecutionObligation::Property(*property, None);

            self.add(&[], effects(*property), PromiseSource::Property(obligation, source));
        }
    }

    /// Adds promises that hold under the same entry conditions and come from one place in the source.
    fn add(
        &mut self,
        entry: &[ConstantTermId],
        effects: impl IntoIterator<Item = PromisedEffect>,
        source: PromiseSource,
    ) {
        for effect in effects {
            let promise = ExecutionPromise { entry: entry.to_vec(), effect };

            // `const` adds nothing to what the declaration states anyway.
            let is_stated = self
                .promises
                .iter()
                .any(|stated| stated.entry.is_empty() && stated.effect == promise.effect);

            if !is_stated {
                self.promises.push(promise);
                self.sources.push(source);
            }
        }
    }
}

impl Compilation {
    /// Returns what the declaration or the lambda of a body promises about its execution.
    pub(super) fn own_promises(
        &self,
        key: &BoundUnitKey,
        declared_writes: Option<&WriteSet>,
        scope: BodyScope<'_>,
        cancellation: &CancellationToken,
    ) -> Result<OwnPromises, FactQueryError> {
        let mut own = OwnPromises::default();

        if key.kind().states_conditions() {
            own.add_observation(source_span(key.source()));
        } else if matches!(key.kind(), BoundUnitKind::ConstantTemplate | BoundUnitKind::EmbeddedConstant) {
            let source = PromiseSource::Constant(source_span(key.source()));

            // A static supplies the cleanup capacity for its value. Every other constant rejects a value that needs some.
            let effects = PromisedEffect::apart_from_capacity(ExecutionProperty::Pure);

            own.add(&[], [PromisedEffect::Constant], source);
            own.add(&[], effects, source);
        } else if key.kind() == BoundUnitKind::RuntimeDefault
            && self.unit_requires_constant_evaluation(key, cancellation)?
        {
            // The callable takes over what the default value creates.
            own.add_constant(source_span(key.source()), PromisedEffect::apart_from_capacity);
        }

        if !matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
            return Ok(own);
        }

        // The check of the whole declaration covers its other promises.
        if let Some(limit) = scope.limit {
            if let Some(writes) = declared_writes {
                own.add(
                    &limit.entry,
                    [PromisedEffect::Writes(writes.clone())],
                    PromiseSource::WriteSet(limit.source),
                );
            }

            return Ok(own);
        }

        let declaration = self.execution_unit_declaration(key, cancellation)?;

        // The check of the declaration reports these errors.
        if declaration.diagnostics().has_errors() {
            return Ok(own);
        }

        let is_constant = self.unit_requires_constant_evaluation(key, cancellation)?;

        // A group with a static guard holds where the body is checked for that guard.
        let guarded = declaration
            .value()
            .static_domains()
            .iter()
            .filter(|domain| scope.guard.is_some_and(|guard| guard.chain.starts_with(&domain.static_guards)));

        for domain in declaration.value().domains().iter().chain(guarded) {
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

                let source =
                    PromiseSource::Property(ExecutionObligation::Property(declared.property, guard), declared.source);

                own.add(&entry, PromisedEffect::of(declared.property), source);
            }
        }

        if let Some(writes) = declared_writes {
            let declared = source_span(key.source());
            let source = declaration.value().write_set().unwrap_or(declared);

            own.add(&[], [PromisedEffect::Writes(writes.clone())], PromiseSource::WriteSet(source));
        }

        if is_constant {
            let source = source_span(key.source());

            // The caller takes over an owner in the result, and it knows from the declared result that there can be one.
            let returns_owner = match self.body_callable(key)? {
                Some(callable) => self
                    .implied_execution_properties(definition(callable), cancellation)?
                    .is_empty(),
                None => self.holds_owner_with_capacity(self.lambda_type(key, cancellation)?.result(), cancellation)?,
            };

            let effects = if returns_owner {
                PromisedEffect::apart_from_capacity
            } else {
                PromisedEffect::of
            };

            own.add_constant(source, effects);

            // Without a clause, a `const` function may change what its parameters and its receiver lead to.
            if declared_writes.is_none() {
                let confined = ExecutionObligation::Property(ExecutionProperty::Confined, None);

                own.add(
                    &[],
                    [PromisedEffect::Writes(WriteSet::mutable_inputs())],
                    PromiseSource::Property(confined, source),
                );
            }
        }

        Ok(own)
    }

    /// Returns where a body promises to end normally, with what it promises there: in the declaration as a whole, and in
    /// each `when(...)` group with a static guard that promises it for more calls.
    pub(super) fn total_scopes(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(Option<StaticGuardScope>, OwnPromises)>, FactQueryError> {
        let whole = self.own_promises(key, None, BodyScope::default(), cancellation)?;
        let stated = whole.total_promises();
        let mut scopes = Vec::new();

        if stated > 0 {
            scopes.push((None, whole));
        }

        for scope in self.static_guard_scopes(key, cancellation)? {
            let promises = self.own_promises(key, None, BodyScope::of_group(&scope), cancellation)?;

            if promises.total_promises() > stated {
                scopes.push((Some(scope), promises));
            }
        }

        Ok(scopes)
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

        let promised = self.called_promises(analysis.mir, &analysis.scope.known(key), cancellation)?;

        let broken = self.with_promise_scan(analysis, key, &promised, cancellation, |scan, rule| {
            let mut breaches = scan.breaches(&own.promises);

            if let Some(plan) = plan {
                breaches.extend(scan.ending_breaches(plan, &own.promises, rule)?);
            }

            obligations
                .broken_promises(&breaches)
                .map_err(FactQueryError::SemanticValueStore)
        })?;

        if broken.is_empty() {
            return Ok(errors);
        }

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let mut reported = None;

        for (position, source) in own.sources.iter().enumerate() {
            // One reason is enough for everything that one place in the source promises.
            if reported == Some(source.span()) {
                continue;
            }

            let Some(broken) = broken.iter().find(|broken| broken.promise == position) else {
                continue;
            };

            reported = Some(source.span());

            // Only the check of a built-in operator's requirement panics at the operator itself.
            let at_operator = broken.cause == DiagnosticExecutionProofFailure::Panic
                && broken
                    .source
                    .is_some_and(|source| operators(bound.value()).any(|operator| operator == source));

            // The report points at the access and not at the operation that reads the element.
            let access = broken
                .element
                .map(|element| {
                    let plan = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

                    let access = plan
                        .value()
                        .access(element.access)
                        .expect("a place keeps the planned access of its body");

                    Ok::<_, FactQueryError>((access.source(), element.selected_inside))
                })
                .transpose()?;

            // A failed check of a call's asserted requirement names that requirement. No declaration that the source shows
            // states the one of an operator.
            let condition = match (broken.requirement, broken.source, access) {
                (_, _, Some((source, selected_inside))) => self
                    .check_unit(key, cancellation, |request| {
                        Ok(bray_checker::flow::element_obligation(request, source, selected_inside))
                    })?
                    .map(Arc::new),
                (Some(requirement), Some(call), None) if !at_operator => {
                    let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

                    let obligation = self.check_unit(key, cancellation, |request| {
                        bray_checker::flow::call_obligation(
                            request,
                            expressions.value().selections(),
                            call,
                            None,
                            bray_diagnostics::DiagnosticContractObligationKind::CallRequirement,
                            Some(requirement),
                            None,
                        )
                    })?;

                    Some(Arc::new(obligation))
                }
                _ => None,
            };

            let operator_note = match broken.source {
                Some(operator) if at_operator => Some(self.operator_note(key, operator, cancellation)?),
                _ => None,
            };

            let failure = ExecutionVerificationFailure {
                condition,
                source: access
                    .map(|(source, _)| source)
                    .or(broken.source)
                    .map_or(source.span(), source_span),
                cause: broken.cause,
            };

            errors.add(source.diagnostic(failure, bound.value(), operator_note));
        }

        Ok(errors)
    }

    /// Returns how the source can show that the result of the integer operator at `operator` exists.
    fn operator_note(
        &self,
        key: &BoundUnitKey,
        operator: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticNote, FactQueryError> {
        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        let requirement = self.check_unit(key, cancellation, |request| {
            bray_checker::flow::operator_requirement(request, expressions.value(), operator)
        })?;

        Ok(match requirement {
            Some(requirement) => DiagnosticNote::new(DiagnosticNoteKind::RequireIntegerOperation)
                .with_arg(DiagnosticArg::asserted_condition(requirement)),
            None => DiagnosticNote::new(DiagnosticNoteKind::GuardIntegerOperation),
        })
    }

    /// Adds which of the possible promises a default value keeps for every input to what is known about it. The
    /// `obligations` are those of a body that makes all of `promises`.
    pub(super) fn with_default_properties(
        &self,
        facts: CallFacts,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        promises: &[ExecutionPromise],
        obligations: &Obligations<'_>,
        cancellation: &CancellationToken,
    ) -> Result<CallFacts, FactQueryError> {
        // A default doesn't look into what its calls promise for some inputs only.
        let promised = BTreeMap::new();
        let plan = self.default_cleanup(analysis, obligations)?;

        self.with_promise_scan(analysis, key, &promised, cancellation, |scan, rule| {
            let mut broken = BTreeSet::new();

            // Together with another promise, a breach of both is only found once, so each one is checked alone.
            for promise in promises {
                let promise_alone = std::slice::from_ref(promise);
                let mut breaches = scan.breaches(promise_alone);

                // Callers find out by themselves which values need capacity to end.
                if promise.effect != PromisedEffect::Capacity
                    && let Some(plan) = &plan
                {
                    breaches.extend(scan.ending_breaches(plan, promise_alone, rule)?);
                }

                let is_broken = !obligations
                    .broken_promises(&breaches)
                    .map_err(FactQueryError::SemanticValueStore)?
                    .is_empty();

                if is_broken {
                    broken.insert(promise.effect.clone());
                }
            }

            Ok(facts
                .with_properties(kept_properties(&broken))
                .with_capacity_need(broken.contains(&PromisedEffect::Capacity))
                .with_constness(!broken.contains(&PromisedEffect::Constant)))
        })
    }

    /// Returns what the declarations that a body calls promise in some domains only, for each call.
    fn called_promises(
        &self,
        mir: &MirUnit,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<CalledPromises, FactQueryError> {
        let mut promised = CalledPromises::new();

        for (id, operation) in mir.operations_with_ids() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let Some(behaviors) = call.phase_behaviors() else {
                continue;
            };

            let unconditional = behaviors.body().execution_properties();

            if [ExecutionProperty::Pure, ExecutionProperty::Total]
                .iter()
                .all(|property| unconditional.contains(property))
            {
                continue;
            }

            let Some(callee) = self.called_declaration(mir, call, cancellation)? else {
                continue;
            };

            let contract = self.declared_execution_contract(callee, known, cancellation)?;

            for domain in contract.domains.iter() {
                let kept = ExecutionProperty::ALL
                    .into_iter()
                    .filter(|property| domain.properties.iter().any(|declared| declared.implies(*property)))
                    .collect::<Vec<_>>();

                if kept.is_empty() {
                    continue;
                }

                for property in kept {
                    // The promises of one call share its conditions.
                    promised.entry((id, property)).or_default().push(Arc::clone(&domain.entry));
                }
            }
        }

        Ok(promised)
    }

    /// Returns the calls whose result can hold an owner that needs cleanup capacity, apart from those that promise to end
    /// normally, which need none. A declaration has one answer for all its type arguments, and a call has its own.
    fn owner_results(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let mut calls = BTreeSet::new();

        for (id, operation) in mir.operations_with_ids() {
            if let MirOperationKind::Call(call) = operation.kind()
                && let Some(behaviors) = call.phase_behaviors()
                && !behaviors.body().promises(ExecutionProperty::Total)
                && self.holds_owner_with_capacity(call.result().completion_type(), cancellation)?
            {
                calls.insert(id);
            }
        }

        Ok(calls)
    }

    /// Returns the operations of a body that end a value whose end can fail.
    pub(super) fn reporting_ends(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
        let checked = cleanup.value();
        let known = analysis.scope.known(key);
        let mut reporting = BTreeSet::new();

        for (id, operation) in analysis.mir.operations_with_ids() {
            if let Some(ty) = operation.kind().ended_type()
                && self.end_effects(ty, ValueEnding::Whole, checked, &known, cancellation)?.report
                    != MirCleanupReport::Nothing
            {
                reporting.insert(id);
            }
        }

        Ok(reporting)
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
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
        let checked = cleanup.value();
        let known = analysis.scope.known(key);
        let reporting_ends = self.reporting_ends(analysis, key, cancellation)?;
        let owner_results = self.owner_results(mir, cancellation)?;

        let code = CalledCode {
            reporting_ends: &reporting_ends,
            defaults,
            promised,
            owner_results: &owner_results,
        };

        let mut rule = |ty, ending, effect: &PromisedEffect| {
            self.ending_promise(ty, ending, effect, checked, &known, cancellation)
        };

        let is_constant = self.unit_requires_constant_evaluation(key, cancellation)?;
        let mut scan = PromiseScan::new(mir, facts, loans, terms, &code).with_constness(is_constant);

        // The body of a `const` function checks nothing at run time. A condition calculates with exact integers.
        if is_constant && key.kind().uses_machine_arithmetic() {
            let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

            scan = scan.with_unchecked_operators(operators(bound.value()).collect());
        }

        check(&scan, &mut rule)
    }
}

/// Returns everything that a body could promise for every input.
pub(super) fn possible_promises() -> Vec<ExecutionPromise> {
    ExecutionProperty::ALL
        .into_iter()
        .flat_map(PromisedEffect::of)
        .chain([PromisedEffect::Constant])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|effect| ExecutionPromise { entry: Vec::new(), effect })
        .collect()
}

/// Returns the properties that a body keeps when it breaks only the limits in `broken`, apart from cleanup capacity.
fn kept_properties(broken: &BTreeSet<PromisedEffect>) -> Vec<ExecutionProperty> {
    let mut kept = Vec::<ExecutionProperty>::new();

    for property in ExecutionProperty::ALL {
        let is_implied = kept.iter().any(|kept| kept.implies(property));

        if !is_implied
            && PromisedEffect::apart_from_capacity(property)
                .iter()
                .all(|effect| !broken.contains(effect))
        {
            kept.push(property);
        }
    }

    kept
}

/// The entry conditions of the domains in which a callee promises a property.
type CalledPromises = BTreeMap<(MirOperationId, ExecutionProperty), PromisedEntries>;

/// Returns the error for a body that can change storage that its declaration doesn't name.
fn exceeded_write_set(limit: SourceSpan, failure: &ExecutionVerificationFailure<SourceSpan>) -> Diagnostic {
    let note = match failure.cause {
        // Nothing limits what the code that runs here can change.
        DiagnosticExecutionProofFailure::MissingEvidence => DiagnosticNoteKind::AllowUnlimitedCode,
        _ => DiagnosticNoteKind::NameChangedStorage,
    };

    Diagnostic::new(DiagnosticKind::CheckingWriteSetExceeded, SeverityKind::Error)
        .with_primary_span(failure.source)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::WriteOutsideWriteSet,
            failure.source,
        ))
        .with_label(DiagnosticLabel::secondary(DiagnosticLabelKind::WriteSetLimit, limit))
        .with_note(DiagnosticNote::new(note))
}

/// Returns the sources of the operators in `unit`, compound assignments included.
fn operators(unit: &BoundUnit) -> impl Iterator<Item = SyntaxAnchor> {
    unit.tree().expressions().filter_map(|(_, expression)| {
        let is_operator = match expression {
            BoundExpression::Unary(_) | BoundExpression::Binary(_) => true,
            BoundExpression::Assignment(assignment) => assignment.operator() != BoundAssignmentOperator::Assign,
            _ => false,
        };

        match expression.origin() {
            bray_bound_tree::BoundNodeOrigin::Source(anchor) if is_operator => Some(anchor),
            _ => None,
        }
    })
}
