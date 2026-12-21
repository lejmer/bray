use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, StoragePlan};
use bray_checker::body::{
    BodyFacts, BodyLoans, BodyOwnership, BodyTerms, BodyTypes, BorrowRules, Obligations, PredicateCondition,
    UnprovenClauses, calls_with_requirements, calls_with_trusted_guarantees, calls_with_trusted_requirements,
    changed_inputs, changed_types, escaping_borrows, evaluates_trusted, gets_trusted_evidence, has_raw_accesses,
    incomplete_ends, limits_writes, missing_proof_diagnostics, mutually_borrowing_owners, raw_accesses,
    rejected_accesses, transfers_values, unproven_requirement_diagnostics, unproven_value_diagnostics,
    witness_transfer_diagnostics,
};
use bray_checker::{
    CheckerQueryResult, CheckerUnitView, escaping_borrow_diagnostics, incomplete_end_diagnostics,
    kept_value_diagnostics, mutual_borrow_diagnostics, rejected_access_diagnostics, semantic_unit_context,
    unfinished_end_diagnostics,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticBag, DiagnosticOwnedInputChange};
use bray_ir::{
    MirBlockId, MirCleanupPlan, MirCleanupScalars, MirOperand, MirOperationId, MirOperationKind, MirPredicateReference,
    MirProjection, MirUnit,
};
use bray_lowering::{CompileTimeUnit, EndCalls};
use bray_source::{SourceSpan, TextRange};
use bray_symbols::{
    CallFacts, CallableSymbolId, DeclaredCopyContract, ExecutionProperty, NamedTypeSymbolId, StructSymbolId,
    SymbolGraph, TargetInputs, TypeData, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};

use super::super::Compilation;
use super::clauses::OwnClauses;
use super::declared_inputs::{Callee, called_value, raw_pointer_target};
use super::ended::{EndedTypes, may_need_cleanup};
use super::guarded::StaticGuardScope;
use super::receiver::is_cleanup_body;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::{CancellationToken, FactQueryError};

/// What the body check derives from a body before it decides anything.
pub(super) struct BodyAnalysis<'a> {
    pub(super) mir: &'a MirUnit,
    /// The declaration that the body belongs to, when it is the body of a declared callable.
    pub(super) own: Option<CallableSymbolId>,
    pub(super) facts: &'a BodyFacts,
    pub(super) loans: &'a BodyLoans<'a>,
    pub(super) terms: &'a BodyTerms<'a>,
    /// What each predicate that the body evaluates says to a proof.
    pub(super) predicates: &'a HashMap<MirPredicateReference, PredicateCondition>,
    /// What is known about the value of each argument and field that the body leaves to a default.
    pub(super) defaults: &'a BTreeMap<MirOperationId, CallFacts>,
    /// The group with a static guard that the body is checked for, besides its declaration.
    pub(super) guard: Option<&'a StaticGuardScope>,
}

/// What a body can prove, and what its own declaration states.
pub(super) struct BodyProofs<'a> {
    pub(super) own_clauses: &'a OwnClauses,
    has_postconditions: bool,
    /// Whether the body runs at compile time, so it proves even the asserted requirements of its calls.
    compile_time: bool,
    pub(super) ended: &'a EndedTypes,
    /// Whether a proof can use the size limit, which depends on the width of a pointer.
    reads_pointer_width: bool,
    pub(super) ownership: &'a BodyOwnership<'a>,
    pub(super) obligations: &'a Obligations<'a>,
}

/// What the body check decides about a body without errors.
#[derive(Default)]
pub(super) struct Elaboration {
    /// The asserted checks that the body proves or refutes.
    checks: BTreeMap<MirBlockId, bool>,
    cleanup: Option<(MirCleanupPlan, MirCleanupScalars)>,
    /// Whether the decisions use the size limit, which depends on the width of a pointer.
    reads_pointer_width: bool,
}

impl Compilation {
    /// Runs the body check on a lowered body and returns the errors that it finds. Without errors, the asserted checks
    /// that it proves go, the cleanup that it decides replaces the cleanup candidates, and it returns the properties of
    /// the target that its decisions rely on.
    pub(super) fn elaborate_lowered_body(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Result<(MirUnit, TargetInputs), DiagnosticBag>, FactQueryError> {
        let unchecked = mir.clone();

        let (mir, checked) = self.analyze_body(mir, &EndCalls::new(), key, None, cancellation, |analysis| {
            self.check_body(analysis, key, storage, cancellation)
        })?;

        let guarded = self.guarded_body_errors(&unchecked, key, storage, checked.as_ref().err(), cancellation)?;

        let (misaligned, layouts) = self.misaligned_borrow_errors(&unchecked, key, cancellation)?;

        let other_errors = guarded.merged(&misaligned);

        let Elaboration { checks, cleanup, reads_pointer_width } = match checked {
            Ok(_) if other_errors.has_errors() => return Ok(Err(other_errors)),
            Ok(elaboration) => elaboration,
            Err(errors) => return Ok(Err(errors.merged(&other_errors))),
        };

        let targets = self
            .assumed_targets(&mir, key, reads_pointer_width, cancellation)?
            .union(&layouts);

        let mir = bray_lowering::record_decided_checks(mir, &checks);

        let mir = match cleanup {
            Some((plan, scalars)) => {
                bray_lowering::elaborate_cleanup(&mir, &plan, &scalars, self.semantic_value_store()?, storage)
                    .map_err(FactQueryError::MirCapacity)?
            }
            None => mir,
        };

        Ok(Ok((mir, targets)))
    }

    /// Derives what the body check needs from a lowered body, and returns the body with its raw accesses recorded. The body
    /// makes `calls` itself where values end.
    pub(super) fn analyze_body<T>(
        &self,
        mir: MirUnit,
        calls: &EndCalls,
        key: &BoundUnitKey,
        guard: Option<&StaticGuardScope>,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyAnalysis<'_>) -> Result<T, FactQueryError>,
    ) -> Result<(MirUnit, T), FactQueryError> {
        let constants = self.semantic_value_store()?;
        let own = self.body_callable(key)?;

        let called_values = self.called_values(&mir)?;

        let callee = |operation: &MirOperationKind| {
            StaticGuardScope::callee(guard, operation)
                .map(Callee::Declared)
                .or_else(|| called_value(&called_values, operation))
        };

        let declared = self.declared_callees(&mir, own, &callee, cancellation)?;

        let own_inputs = match (own, guard) {
            (Some(own), Some(guard)) => Some(Arc::new(self.guarded_inputs(own, guard.group(), cancellation)?)),
            (Some(own), None) => Some(Arc::clone(&declared[&Callee::Declared(own)])),
            (None, _) => self.lambda_inputs(key, cancellation)?.map(Arc::new),
        };

        let (call_parts, body_parts) =
            self.placed_parts(&mir, own_inputs.as_deref(), &callee, &declared, cancellation)?;

        let part_types = call_parts
            .iter()
            .flat_map(|(_, parts)| parts.iter())
            .chain(body_parts.iter())
            .flat_map(|part| part.path.iter().map(MirProjection::result_type));

        let types = self.body_borrow_types(&mir, part_types, key, cancellation)?;
        let kept = self.kept_fields(&mir, &types, cancellation)?;

        let pointers = self.written_pointers(&mir, &callee, &declared)?;

        let defaults = self.default_values(&mir, key, cancellation)?;
        let default_borrows = self.default_borrows(&mir)?;

        let ends = self.end_changes(&mir, calls, key, cancellation)?;
        let thread_bound = self.thread_bound_statics(&mir, key)?;

        let rules = BorrowRules {
            carries_borrows: &|ty| types.any.known(ty),
            carries_references: &|ty| types.references.known(ty),
            names_borrows: &|ty| types.named.known(ty),
            leads_to_borrows: &|ty| types.stored.known(ty),
            stores_named: &|ty| types.stored_named.known(ty),
            guards_borrows: &|ty| types.guarded.known(ty),
            changes_shared: &|ty| types.shared.known(ty),
            raw_pointer_target: &|ty| raw_pointer_target(self, constants, ty),
            leads_to_pointers: &|ty| pointers.known(ty),
            declared: &|operation| callee(operation).map(|callee| Arc::clone(&declared[&callee])),
            kept_parts: &|whole, given| kept.kept(whole, given),
            shared_changes: &|whole| kept.shared_changes(whole),
            default_changes_inputs: &|id| defaults.get(&id).is_none_or(CallFacts::changes_inputs),
            default_is_pure: &|id| defaults.get(&id).is_some_and(|facts| facts.keeps(ExecutionProperty::Pure)),
            default_borrows: &|argument, result| default_borrows[&(argument, result)],
            end_changes: &|ty| ends[&ty],
            stays_on_thread: &|declaration| thread_bound.contains(&declaration),
            body: own_inputs.as_deref(),
            call_parts: &call_parts,
            body_parts: &body_parts,
        };

        let predicates = self.predicate_conditions(&mir, cancellation)?;
        let conditions = |predicate: &MirPredicateReference| predicates.get(predicate).cloned();

        let mir = if has_raw_accesses(&mir) {
            let facts = BodyFacts::new(&mir);
            let loans = BodyLoans::new(&mir, &facts, constants, rules);
            let terms = BodyTerms::new(&mir, &facts, constants, &loans, &conditions);
            let accesses = raw_accesses(&mir, &facts, &terms);

            bray_lowering::record_raw_accesses(mir, accesses)
        } else {
            mir
        };

        let facts = BodyFacts::new(&mir);
        let loans = BodyLoans::new(&mir, &facts, constants, rules);
        let terms = BodyTerms::new(&mir, &facts, constants, &loans, &conditions);

        let checked = check(&BodyAnalysis {
            mir: &mir,
            own,
            facts: &facts,
            loans: &loans,
            terms: &terms,
            predicates: &predicates,
            defaults: &defaults,
            guard,
        })?;

        Ok((mir, checked))
    }

    /// Decides everything about a body, and returns the errors when it breaks a rule.
    pub(super) fn check_body(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Result<Elaboration, DiagnosticBag>, FactQueryError> {
        // A condition only looks at values. What reads them owns none of them.
        if !key.kind().states_conditions() {
            self.assert_single_owners(analysis.mir, key, cancellation)?;
        }

        let checked = self.with_proofs(analysis, key, cancellation, |proofs| {
            self.check_proofs(analysis, proofs, key, storage, cancellation)
        })?;

        let Some(own) = analysis.own else {
            return Ok(checked);
        };

        let capabilities = self.capability_errors(analysis.mir, own, key, cancellation)?;

        Ok(match checked {
            Ok(_) if capabilities.has_errors() => Err(capabilities),
            Err(errors) => Err(errors.merged(&capabilities)),
            checked => checked,
        })
    }

    /// Derives what a body can prove.
    pub(super) fn with_proofs<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyProofs<'_>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        self.with_proofs_when(analysis, key, false, cancellation, check)
    }

    /// Like `with_proofs`, but prepares what proofs need even when nothing in the body itself needs a proof, when
    /// `required` says so.
    pub(super) fn with_proofs_when<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        required: bool,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyProofs<'_>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let BodyAnalysis { mir, facts, loans, terms, predicates, .. } = *analysis;
        let constants = self.semantic_value_store()?;
        let ended = self.ended_types(mir, facts, self.can_wait(key, cancellation)?, cancellation)?;
        let compile_time = self.proves_requirements(key, cancellation)?;

        let own_clauses = self.own_clauses(key, loans.declared_writes(), analysis.guard, cancellation)?;
        let has_postconditions = own_clauses.has_postconditions;
        let ownership = BodyOwnership::new(mir, facts, loans);

        // Only postconditions, execution promises, the requirements of calls, the completion of finalizers, asserted
        // checks, what must hold at the end of some blocks, union payloads, borrows of elements, trusted evidence about
        // the values that end, copies and partial moves of values that the body's trusted requirements speak of and what a
        // finalizer or a destructor requires need proofs, so other bodies skip their clauses.
        let needs_proofs = required
            || own_clauses.needs_proofs()
            || (is_cleanup_body(key) && !own_clauses.requires.is_empty())
            || (transfers_values(mir)
                && own_clauses
                    .as_body_clauses(compile_time)
                    .state_trusted_entry(constants)
                    .map_err(FactQueryError::SemanticValueStore)?)
            || !ended.finalizers.is_empty()
            || !mir.asserted_checks().is_empty()
            || !mir.required_proofs().is_empty()
            || ownership.needs_proofs()
            || calls_with_requirements(mir, compile_time)
            || calls_with_trusted_requirements(mir)
            || calls_with_trusted_guarantees(mir)
            || key.is_type_requirement()
            || !self.type_requirements(changed_types(mir, constants), cancellation)?.is_empty();

        let mut own_clauses = if needs_proofs {
            let mut own_clauses = self.with_input_types(own_clauses, key, cancellation)?;

            own_clauses.constraints = self.constraint_conditions(key, cancellation)?;

            // What the body receives tells it about the thread it runs on.
            let held = self.held_thread_conditions(&own_clauses.inputs, cancellation)?;
            let entry = [&own_clauses.requires[..], &held].concat();

            own_clauses.constraints.extend(held);
            own_clauses.constraints.extend(self.known_thread(key, &entry, cancellation)?);

            own_clauses
        } else {
            OwnClauses::default()
        };

        // What a type requires can speak of values of other types, which require something too.
        let found = loop {
            if !needs_proofs {
                break None;
            }

            let clauses = own_clauses.as_body_clauses(compile_time);
            let callees = self.known_callees(analysis, &clauses, key, cancellation)?;

            let types = self.check_unit(key, cancellation, |request| {
                BodyTypes::new(
                    request,
                    mir,
                    &clauses,
                    predicates.values(),
                    &callees,
                    loans.shared_change_parts(),
                )
            })?;

            let required = self.type_requirements(types.described().iter().copied(), cancellation)?;

            if required == own_clauses.types {
                break Some((types, callees));
            }

            own_clauses.types = required;
        };

        let clauses = own_clauses.as_body_clauses(compile_time);

        let (types, callees) = if let Some((types, callees)) = found {
            // Only trusted evidence and write sets speak of raw memory. Evidence can say that a value is finished, or in a
            // finalizer or a destructor which values are parts of its receiver. A call of a trusted predicate stands for
            // the trusted condition.
            let types = if calls_with_trusted_requirements(mir)
                || evaluates_trusted(constants, predicates.values())
                || clauses.promise_trusted_conditions()
                || clauses.require_trusted_of_values()
                || clauses
                    .state_trusted_entry(constants)
                    .map_err(FactQueryError::SemanticValueStore)?
                || limits_writes(clauses.promises)
                || gets_trusted_evidence(mir, &callees)
            {
                self.with_trusted_types(types, analysis, &clauses, &callees, key, cancellation)?
            } else {
                types
            };

            (types, callees)
        } else {
            Default::default()
        };

        check(&BodyProofs {
            own_clauses: &own_clauses,
            has_postconditions,
            compile_time,
            ended: &ended,
            reads_pointer_width: types.reads_pointer_width(),
            ownership: &ownership,
            obligations: &Obligations::new(mir, facts, terms, constants, clauses, types, &callees),
        })
    }

    fn check_proofs(
        &self,
        analysis: &BodyAnalysis<'_>,
        proofs: &BodyProofs<'_>,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Result<Elaboration, DiagnosticBag>, FactQueryError> {
        let BodyAnalysis { mir, own, facts, .. } = *analysis;
        let BodyProofs { own_clauses, obligations, ownership, ended, .. } = *proofs;
        let constants = self.semantic_value_store()?;

        let rejected = rejected_accesses(ownership, obligations).map_err(FactQueryError::SemanticValueStore)?;

        if !rejected.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    rejected_access_diagnostics(request, storage, &rejected)
                })
                .map(Err);
        }

        let incomplete = incomplete_ends(ownership, &|ty| ended.whole_lifecycle.contains(&ty));

        if !incomplete.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    incomplete_end_diagnostics(request, storage, &incomplete)
                })
                .map(Err);
        }

        let escaping = escaping_borrows(ownership);

        if !escaping.is_empty() {
            let symbols = self.symbol_graph()?;

            return self
                .check_unit(key, cancellation, |request| {
                    Ok(escaping_borrow_diagnostics(request, &escaping, |position| {
                        own.and_then(|own| self.input_span(symbols, own, position))
                    }))
                })
                .map(Err);
        }

        let known = self.available_compiler_known_symbols();
        let mutual = mutually_borrowing_owners(ownership, &|ty| may_need_cleanup(constants, known, ty));

        if !mutual.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    Ok(mutual_borrow_diagnostics(request, mir, &mutual))
                })
                .map(Err);
        }

        let terminal = self.terminal_errors(key, analysis, ownership, cancellation)?;

        if terminal.has_errors() {
            return Ok(Err(terminal));
        }

        let kept = self.untransferable_kept_values(key, ownership, mir, cancellation)?;

        if !kept.is_empty() {
            return self
                .check_unit(key, cancellation, |request| kept_value_diagnostics(request, mir, &kept))
                .map(Err);
        }

        let (plan, unfinished) = self.planned_cleanup(key, mir, proofs, cancellation)?.unzip();

        if let Some(unfinished) = unfinished.filter(|unfinished| !unfinished.is_empty()) {
            let unfinished = self.unfinished_end_causes(key, unfinished, cancellation)?;

            return self
                .check_unit(key, cancellation, |request| {
                    unfinished_end_diagnostics(request, mir, &unfinished)
                })
                .map(Err);
        }

        let cleanup = plan
            .map(|plan| Ok::<_, FactQueryError>((plan, self.cleanup_scalars()?)))
            .transpose()?;

        let exposed = match &cleanup {
            Some((plan, scalars)) => self.exposed_end_calls(mir, plan, scalars, storage, cancellation)?,
            None => None,
        };

        let missing = self.missing_proof_errors(key, mir, obligations, cleanup.as_ref(), storage, cancellation)?;

        let changed = proofs.has_postconditions.then(|| changed_inputs(mir, facts, constants));

        let errors = match exposed {
            Some((exposed, calls)) => {
                self.analyze_body(exposed, &calls, key, None, cancellation, |analysis| {
                    self.with_proofs(analysis, key, cancellation, |proofs| {
                        self.contract_errors(key, proofs, changed, cancellation)
                    })
                })?
                .1
            }
            None => self.contract_errors(key, proofs, changed, cancellation)?,
        };

        let errors = errors.merged(&missing);

        if !errors.is_empty() {
            return Ok(Err(errors));
        }

        let plan = cleanup.as_ref().map(|(plan, _)| plan);
        let errors = self.promise_errors(analysis, key, &own_clauses.promises, obligations, plan, cancellation)?;

        if !errors.is_empty() {
            return Ok(Err(errors));
        }

        // A condition that exists only at compile time has nothing to elaborate.
        if CompileTimeUnit::try_new(key.clone()).is_some() {
            return Ok(Ok(Elaboration::default()));
        }

        let checks = obligations.decided_checks().map_err(FactQueryError::SemanticValueStore)?;

        Ok(Ok(Elaboration {
            checks,
            cleanup,
            reads_pointer_width: proofs.reads_pointer_width,
        }))
    }

    /// Returns the errors for what the calls of a body require and its own declaration promises, when the body doesn't
    /// establish it. `changed` has the inputs that the body owns and changes, when its declaration has postconditions.
    fn contract_errors(
        &self,
        key: &BoundUnitKey,
        proofs: &BodyProofs<'_>,
        changed: Option<BTreeMap<u32, DiagnosticOwnedInputChange>>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let BodyProofs { own_clauses, obligations, compile_time, .. } = *proofs;
        let mut errors = DiagnosticBag::new();

        let UnprovenClauses {
            requirements,
            postconditions,
            values,
            transferred_witnesses,
        } = obligations.unproven_clauses().map_err(FactQueryError::SemanticValueStore)?;

        if !requirements.is_empty() {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            errors = self.check_unit(key, cancellation, |request| {
                unproven_requirement_diagnostics(
                    request,
                    expressions.result().value().selections(),
                    &requirements,
                    compile_time,
                )
            })?;
        }

        if !values.is_empty() {
            let unproven =
                self.check_unit(key, cancellation, |request| unproven_value_diagnostics(request, &values))?;

            errors = errors.merged(&unproven);
        }

        if !transferred_witnesses.is_empty() {
            let transferred = self.check_unit(key, cancellation, |request| {
                witness_transfer_diagnostics(request, &transferred_witnesses)
            })?;

            errors = errors.merged(&transferred);
        }

        let unfollowed = obligations
            .unfollowed_requirements()
            .map_err(FactQueryError::SemanticValueStore)?;

        if !unfollowed.is_empty() {
            errors = errors.merged(&self.unfollowed_requirement_errors(key, own_clauses, &unfollowed, cancellation)?);
        }

        let changed = changed.filter(|changed| !changed.is_empty());

        if let Some(changed) = &changed {
            let mentions = self.changed_input_errors(key, changed, cancellation)?;

            // A postcondition about a changed input can't be proven either, which says nothing new.
            if !mentions.is_empty() {
                return Ok(errors.merged(&mentions));
            }
        }

        if !postconditions.is_empty() {
            errors = errors.merged(&self.postcondition_errors(key, own_clauses, &postconditions, cancellation)?);
        }

        Ok(errors)
    }

    /// Returns the errors for what the body has to prove at the end of some blocks and doesn't. Before the cleanup plan, a
    /// cleanup that ends nothing can still fail, so only what is still missing once the plan replaces the cleanup counts.
    fn missing_proof_errors(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        obligations: &Obligations<'_>,
        cleanup: Option<&(MirCleanupPlan, MirCleanupScalars)>,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut missing = obligations.missing_proofs().map_err(FactQueryError::SemanticValueStore)?;

        if let Some((plan, scalars)) = cleanup.filter(|_| !missing.is_empty()) {
            let calls = EndCalls::new();

            let planned =
                bray_lowering::expose_end_calls(mir, plan, scalars, self.semantic_value_store()?, storage, &calls)
                    .map_err(FactQueryError::MirCapacity)?;

            let checked = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
            let planned = self.prune_lowered_cleanup(planned, checked.result().value(), cancellation)?;

            missing = self
                .analyze_body(planned, &calls, key, None, cancellation, |analysis| {
                    self.with_proofs(analysis, key, cancellation, |proofs| {
                        proofs.obligations.missing_proofs().map_err(FactQueryError::SemanticValueStore)
                    })
                })?
                .1;
        }

        if missing.is_empty() {
            return Ok(DiagnosticBag::new());
        }

        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let result = expressions.result().value().types().callable_result_type();

        self.check_unit(key, cancellation, |request| {
            missing_proof_diagnostics(request, &missing, result)
        })
    }

    /// Asks a question about the source of a body.
    pub(super) fn check_unit<T>(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        check: impl FnOnce(CheckerUnitView<'_, CompilationCheckerContext<'_>>) -> CheckerQueryResult<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;
        let semantic = semantic_unit_context(context.symbols(), bound.result().value());
        let request = CheckerUnitView::new(bound.result().value(), &semantic, &context);

        Ok(check(request)?)
    }

    /// Asserts that lowering copies only values that have no single owner to end them.
    fn assert_single_owners(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        for operation in mir.operations() {
            if !matches!(
                operation.kind(),
                MirOperationKind::Store { .. }
                    | MirOperationKind::Aggregate(_)
                    | MirOperationKind::Construct(_)
                    | MirOperationKind::Convert { .. }
                    | MirOperationKind::Call(_)
            ) {
                continue;
            }

            let mut copied = Vec::new();

            operation.kind().for_each_operand(|operand| {
                if let MirOperand::Copy(place) = operand {
                    copied.push(place.ty());
                }
            });

            for ty in copied {
                assert!(
                    self.may_copy(ty, cancellation)?,
                    "{key:?} copies a value that only one owner may end, operation: {:?}",
                    operation.kind()
                );
            }
        }

        Ok(())
    }

    /// Returns whether a body may take a copy of a value, which leaves it two owners that both end it. Only a generator
    /// or a declared type without a copy contract rules that out here.
    fn may_copy(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.type_data(ty) {
            TypeData::Generator(_) => false,
            TypeData::Nullable(element) | TypeData::Array { element, .. } => self.may_copy(*element, cancellation)?,
            TypeData::Tuple(elements) => {
                for element in elements.iter() {
                    if !self.may_copy(*element, cancellation)? {
                        return Ok(false);
                    }
                }

                true
            }
            TypeData::Named { definition, .. }
                if self
                    .available_compiler_known_symbols()
                    .type_representation(values, ty)
                    .is_none() =>
            {
                self.declared_type_representation_with_cancellation(*definition, cancellation)?
                    .value()
                    .copy_contract()
                    != DeclaredCopyContract::Absent
            }
            _ => true,
        })
    }

    /// Lays out what a destructor's body shares with the cleanup of its receiver, which the receiver's owner runs.
    pub(super) fn lay_out_receiver_record(&self, mir: MirUnit) -> Result<MirUnit, FactQueryError> {
        if mir.cleanup_continuation().is_none() {
            return Ok(mir);
        }

        bray_lowering::lay_out_receiver_record(mir, self.semantic_value_store()?).map_err(super::query::lowering_error)
    }

    pub(super) fn scalar_type(&self, role: RepresentationRole) -> Result<TypeId, FactQueryError> {
        let symbol = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(role)
            .unwrap_or_else(|| panic!("lowered bodies with cleanup have the compiler-known {role:?}"));

        self.semantic_value_store()?
            .intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns where a declaration states the input at a position. `self` has no source of its own, so the part of the
    /// declaration up to its parameters stands for it.
    fn input_span(&self, symbols: &SymbolGraph, callable: CallableSymbolId, position: u32) -> Option<SourceSpan> {
        let (parameters, receiver) = symbols.callable_parameters_and_receiver(callable)?;

        let position = usize::try_from(position).expect("positions fit in usize");

        let Some(position) = position.checked_sub(usize::from(receiver.is_some())) else {
            let declaration = symbols.declaration_syntax_anchor(callable.into_any())?;
            let mut header = None;

            let root = self.syntax_tree().find_node(
                declaration.source_id(),
                declaration.syntax_kind(),
                declaration.full_range(),
                declaration.is_recovered(),
            )?;

            walk_direct_child_nodes(&root, |child| {
                if child.kind() == SyntaxKind::ParameterList {
                    header = Some(TextRange::new(declaration.range().start(), child.range().end()));
                }

                SyntaxWalkControl::SkipChildren
            });

            return header.map(|header| SourceSpan::new(declaration.source_id(), header));
        };

        let parameter = symbols.declaration_syntax_anchor((*parameters.get(position)?).into())?;

        Some(SourceSpan::new(parameter.source_id(), parameter.range()))
    }
}

/// Whether values of a compiler-known type hold neither a borrow nor anything to clean up.
pub(super) const fn is_plain(role: RepresentationRole) -> bool {
    role.numeric_kind().is_some()
        || matches!(
            role,
            RepresentationRole::Unit
                | RepresentationRole::Never
                | RepresentationRole::ScalarBool
                | RepresentationRole::ScalarChar
                | RepresentationRole::RawPointer
                | RepresentationRole::FunctionPointer
                | RepresentationRole::DevicePointer
        )
}
