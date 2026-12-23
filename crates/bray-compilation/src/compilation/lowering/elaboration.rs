use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::AsyncStorageCleanupRequirement;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, StoragePlan};
use bray_checker::body::{
    BodyFacts, BodyLoans, BodyTerms, BorrowRules, Obligations, PartEnds, PredicateCondition, UnprovenClauses,
    borrowed_ended_parts, changed_inputs, escaping_borrows, has_raw_accesses, incomplete_ends,
    missing_proof_diagnostics, mutually_borrowing_owners, raw_accesses, rejected_accesses,
    unproven_isolation_diagnostics, unproven_requirement_diagnostics, unproven_value_diagnostics,
    witness_transfer_diagnostics,
};
use bray_checker::{
    CheckerQueryResult, CheckerUnitView, SemanticUnitContext, escaping_borrow_diagnostics, incomplete_end_diagnostics,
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
    AnySymbolId, CallFacts, CallableSymbolId, DeclaredCopyContract, NamedTypeSymbolId, StructSymbolId, SymbolGraph,
    TargetInputs, TypeData, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};

use super::super::Compilation;
use super::borrows::TypeContents;
use super::callees::declared_operation;
use super::clauses::OwnClauses;
use super::declared_inputs::{Callee, CalleeSource, called_value, raw_pointer_target};
use super::ended::may_need_cleanup;
use super::limited::{BodyScope, call_limit};
use super::proofs::BodyProofs;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::{CancellationToken, FactQueryError};

/// What the body check derives from a body before it decides anything.
pub(super) struct BodyAnalysis<'a> {
    /// The declaration around the body, as proofs see it.
    pub(super) context: &'a SemanticUnitContext,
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
    pub(super) scope: BodyScope<'a>,
}

/// What the body check decides about a body without errors.
#[derive(Default)]
pub(super) struct Elaboration {
    /// The asserted checks that the body proves or refutes.
    checks: BTreeMap<MirBlockId, bool>,
    cleanup: Option<(MirCleanupPlan, MirCleanupScalars)>,
    /// Whether the decisions use the size limit, which depends on the width of a pointer.
    reads_pointer_width: bool,
    /// The types and the traits whose requirements the decisions rely on.
    requiring: BTreeSet<AnySymbolId>,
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
        let mir = self.with_limited_calls(mir, key, BodyScope::default(), cancellation)?;

        let (mir, checked) =
            self.analyze_body(mir, &EndCalls::new(), key, BodyScope::default(), cancellation, |analysis| {
                self.check_body(analysis, key, storage, cancellation)
            })?;

        let checked = match checked {
            Ok(elaboration) => {
                let errors = self.limited_body_errors(&mir, key, None, cancellation)?;

                if errors.has_errors() {
                    Err(errors)
                } else {
                    Ok(elaboration)
                }
            }
            errors => errors,
        };

        let guarded = self.guarded_body_errors(&unchecked, key, storage, checked.as_ref().err(), cancellation)?;

        let (misaligned, layouts) = self.misaligned_borrow_errors(&unchecked, key, cancellation)?;

        let lent = self.default_argument_change_errors(&unchecked, key, cancellation)?;

        let handed_over = self.hidden_callable_store_errors(&unchecked, key, cancellation)?;

        let other_errors = guarded.merged(&misaligned).merged(&lent).merged(&handed_over);

        let Elaboration { checks, cleanup, reads_pointer_width, requiring } = match checked {
            Ok(_) if other_errors.has_errors() => return Ok(Err(other_errors)),
            Ok(elaboration) => elaboration,
            Err(errors) => return Ok(Err(errors.merged(&other_errors))),
        };

        let mut targets = self
            .assumed_targets(&mir, key, reads_pointer_width, cancellation)?
            .union(&layouts);

        for declaration in requiring {
            targets = targets.union(&self.declared_targets(declaration, cancellation)?);
        }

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
        scope: BodyScope<'_>,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyAnalysis<'_>) -> Result<T, FactQueryError>,
    ) -> Result<(MirUnit, T), FactQueryError> {
        let constants = self.semantic_value_store()?;
        let own = self.body_callable(key)?;

        let called_values = self.called_values(&mir);

        let callee = |operation: &MirOperationKind| {
            let source = declared_operation(operation)
                .map(CalleeSource::Declared)
                .or_else(|| called_value(&called_values, operation))?;

            Some(Callee { source, clauses: call_limit(operation).cloned() })
        };

        let declared = self.declared_callees(&mir, own, &callee, cancellation)?;

        let own_inputs = match (own, scope.clauses()) {
            (Some(own), Some(clauses)) => Some(Arc::new(self.guarded_inputs(own, clauses, cancellation)?)),
            (Some(own), None) => Some(Arc::clone(&declared[&Callee::declared(own)])),
            (None, _) if key.kind() == BoundUnitKind::AnonymousCallable => Some(Arc::new(self.lambda_inputs(
                key,
                scope.clauses(),
                &mut TypeContents::places(),
                &mut TypeContents::completions(),
                cancellation,
            )?)),
            (None, _) => None,
        };

        let (call_parts, body_parts) =
            self.placed_parts(&mir, own_inputs.as_deref(), &callee, &declared, cancellation)?;

        let defaults = self.default_values(&mir, key, cancellation)?;

        let (body, call_statics) = self.with_reached_statics(&mir, &callee, &declared, &defaults, cancellation)?;

        // The check of an `isolated(...)` postcondition also asks about inputs that the body doesn't use.
        let isolated = match own_inputs.as_deref() {
            Some(own) if !own.isolated.is_empty() => {
                self.with_input_types(OwnClauses::default(), key, cancellation)?.inputs
            }
            _ => Vec::new(),
        };

        let viewed = self.viewed_receivers(&mir)?;

        let part_types = call_parts
            .iter()
            .flat_map(|(_, parts)| parts.iter())
            .chain(body_parts.iter())
            .flat_map(|part| part.path.iter())
            .chain(
                call_statics
                    .iter()
                    .flat_map(|(_, parts)| parts.iter())
                    .flat_map(|part| part.place.projections()),
            )
            .map(MirProjection::result_type)
            .chain(isolated.iter().copied())
            .chain(viewed.values().copied());

        let types = self.body_borrow_types(&body, part_types, key, scope, cancellation)?;
        let kept = self.kept_fields(&body, &types, cancellation)?;

        let mut pointers =
            self.written_pointers(&mir, &callee, &declared, isolated.iter().chain(viewed.values()).copied())?;

        let returned_targets = self.returned_targets(&mir)?;

        let default_borrows = match own {
            Some(own) => self.default_borrows(own, cancellation)?,
            None => Vec::new(),
        };

        let storage = self.isolated_types(&body, &callee, &declared, &isolated)?;
        let mut raw_borrows = TypeContents::raw_borrows();

        let mut shared_open =
            TypeContents::shared_open_storage().with_premises(&self.stated_type_conditions(key, cancellation)?.into());

        let mut borrowing_parts = BTreeMap::new();

        if !storage.is_empty() || !isolated.is_empty() {
            for ty in types.any.asked() {
                self.may_contain(ty, &mut raw_borrows)?;
                self.may_contain(ty, &mut shared_open)?;
                self.may_contain(ty, &mut pointers)?;
            }

            borrowing_parts = self.borrowing_parts(types.any.asked(), cancellation)?;
        }

        let ends = self.end_changes(&mir, calls, storage, key, &scope.known(key), cancellation)?;
        let thread_bound = self.thread_bound_statics(&body, key)?;

        let hidden_inputs = match own {
            Some(own) => self.hidden_inputs(own, cancellation)?,
            None => Vec::new(),
        };

        let rules = BorrowRules {
            carries_borrows: &|ty| types.any.known(ty),
            carries_references: &|ty| types.references.known(ty),
            names_borrows: &|ty| types.named.known(ty),
            leads_to_borrows: &|ty| types.stored.known(ty),
            stores_behind_target: &|ty| match constants.type_data(ty) {
                TypeData::Borrow { target, .. } => types.stored.known(*target),
                _ => true,
            },
            stores_named: &|ty| types.stored_named.known(ty),
            stores_known: &|ty| types.stored_known.known(ty),
            holds_several: &|ty| types.several.contains(&ty),
            stores_deeper: &|ty| types.deeper.known(ty),
            hidden_inputs: &hidden_inputs,
            guards_borrows: &|ty| types.guarded.known(ty),
            changes_shared: &|ty| types.shared.known(ty),
            changes_target: &|ty| returned_targets[&ty],
            shares_open_storage: &|ty| shared_open.known(ty),
            raw_pointer_target: &|ty| raw_pointer_target(self, constants, ty),
            leads_to_pointers: &|ty| pointers.known(ty),
            leads_to_raw_borrows: &|ty| raw_borrows.known(ty),
            borrowing_parts: &borrowing_parts,
            declared: &|operation| callee(operation).map(|callee| Arc::clone(&declared[&callee])),
            viewed_receiver: &|operand| viewed.get(operand).copied(),
            kept_parts: &|whole, given| kept.kept(whole, given),
            shared_changes: &|whole| kept.shared_changes(whole),
            defaults: &defaults,
            default_borrows: &default_borrows,
            end_changes: &|ty| ends[&ty],
            stays_on_thread: &|declaration| thread_bound.contains(&declaration),
            body: own_inputs.as_deref(),
            call_parts: &call_parts,
            body_parts: &body_parts,
            call_statics: &call_statics,
        };

        let predicates = self.predicate_conditions(&mir, cancellation)?;
        let conditions = |predicate: &MirPredicateReference| predicates.get(predicate).cloned();

        let (mir, body) = if has_raw_accesses(&mir) {
            let facts = BodyFacts::new(&body);
            let loans = BodyLoans::new(&body, &facts, constants, rules);
            let terms = BodyTerms::new(&body, &facts, constants, &loans, &conditions);
            let accesses = raw_accesses(&body, &facts, &terms);

            (
                bray_lowering::record_raw_accesses(mir, accesses.clone()),
                bray_lowering::record_raw_accesses(body, accesses),
            )
        } else {
            (mir, body)
        };

        let facts = BodyFacts::new(&body);
        let loans = BodyLoans::new(&body, &facts, constants, rules);
        let terms = BodyTerms::new(&body, &facts, constants, &loans, &conditions);

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let context = semantic_unit_context(self.symbol_graph()?, bound.result().value());

        let checked = check(&BodyAnalysis {
            context: &context,
            mir: &body,
            own,
            facts: &facts,
            loans: &loans,
            terms: &terms,
            predicates: &predicates,
            defaults: &defaults,
            scope,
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

        self.with_proofs(analysis, key, cancellation, |proofs| {
            self.check_proofs(analysis, proofs, key, storage, cancellation)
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

        let unrestored = self.unrestored_move_errors(key, analysis, proofs, cancellation)?;

        if unrestored.has_errors() {
            return Ok(Err(unrestored));
        }

        let escaping = escaping_borrows(ownership, obligations).map_err(FactQueryError::SemanticValueStore)?;

        if !escaping.is_empty() {
            let symbols = self.symbol_graph()?;
            let unknown = self.unknown_stored_values(own, &escaping, cancellation)?;

            return self
                .check_unit(key, cancellation, |request| {
                    escaping_borrow_diagnostics(
                        request,
                        &escaping,
                        |position| own.and_then(|own| self.input_span(symbols, own, position)),
                        |ty| unknown.contains(&ty),
                    )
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

        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;

        let ends = PartEnds {
            parts: &|ty| self.cleanup_parts(ty),
            needs_cleanup: &|ty| match cleanup.result().value().cleanup_type(ty) {
                Some(shape) => shape.cleanup() != AsyncStorageCleanupRequirement::None,
                None => may_need_cleanup(constants, known, ty),
            },
        };

        let ended_parts = borrowed_ended_parts(ownership, &ends)?;

        if !ended_parts.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    escaping_borrow_diagnostics(request, &ended_parts, |_| None, |_| false)
                })
                .map(Err);
        }

        let terminal = self.terminal_errors(key, analysis, ownership, cancellation)?;

        if terminal.has_errors() {
            return Ok(Err(terminal));
        }

        let kept = self.untransferable_kept_values(key, analysis.scope.guards(), ownership, mir, cancellation)?;

        if !kept.is_empty() {
            return self
                .check_unit(key, cancellation, |request| kept_value_diagnostics(request, mir, &kept))
                .map(Err);
        }

        let (plan, unfinished) = self.planned_cleanup(key, analysis, proofs, cancellation)?.unzip();

        if let Some(unfinished) = unfinished.filter(|unfinished| !unfinished.is_empty()) {
            let unfinished = self.unfinished_end_causes(key, analysis.scope, unfinished, cancellation)?;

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
                self.analyze_body(exposed, &calls, key, BodyScope::default(), cancellation, |analysis| {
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

        let checks = obligations
            .decided_checks()
            .map_err(FactQueryError::SemanticValueStore)?
            .clone();

        Ok(Ok(Elaboration {
            checks,
            cleanup,
            reads_pointer_width: proofs.reads_pointer_width,
            requiring: proofs.own_clauses.requiring_declarations(),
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
        let mut errors = self.foreign_requirement_errors(own_clauses.requiring_declarations(), cancellation)?;

        let UnprovenClauses {
            requirements,
            postconditions,
            values,
            isolations,
            isolation_promises,
            transferred_witnesses,
        } = obligations.unproven_clauses().map_err(FactQueryError::SemanticValueStore)?;

        if !requirements.is_empty() {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            let unproven = self.check_unit(key, cancellation, |request| {
                unproven_requirement_diagnostics(
                    request,
                    expressions.result().value().selections(),
                    &requirements,
                    compile_time,
                )
            })?;

            errors = errors.merged(&unproven);
        }

        if !isolations.is_empty() {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            let unproven = self.check_unit(key, cancellation, |request| {
                Ok(unproven_isolation_diagnostics(
                    request,
                    expressions.result().value().selections(),
                    &isolations,
                ))
            })?;

            errors = errors.merged(&unproven);
        }

        if !isolation_promises.is_empty() {
            errors = errors.merged(&self.isolation_promise_errors(key, &isolation_promises, cancellation)?);
        }

        if !values.is_empty() {
            let unproven = unproven_value_diagnostics(&self.checker_context_for(key, cancellation)?, &values)?;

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
                .analyze_body(planned, &calls, key, BodyScope::default(), cancellation, |analysis| {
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
    pub(super) fn input_span(
        &self,
        symbols: &SymbolGraph,
        callable: CallableSymbolId,
        position: u32,
    ) -> Option<SourceSpan> {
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
