use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, StoragePlan};
use bray_checker::body::{
    BodyClauses, BodyFacts, BodyLoans, BodyOwnership, BodyTerms, BodyTypes, BorrowRules, CleanupTypes, KnownCallees,
    Obligations, PredicateCondition, UnfinishedEnd, UnprovenClauses, accesses_union_payload, calls_with_requirements,
    calls_with_trusted_guarantees, calls_with_trusted_requirements, changed_inputs, changed_types, cleanup_plan,
    escaping_borrows, evaluates_trusted, gets_trusted_evidence, has_raw_accesses, limits_writes, mutually_borrowing_owners, raw_accesses,
    rejected_accesses, trusted_predicates, unproven_requirement_diagnostics, unproven_value_diagnostics,
};
use bray_checker::{
    CheckerQueryResult, CheckerUnitView, escaping_borrow_diagnostics, kept_value_diagnostics,
    mutual_borrow_diagnostics, rejected_access_diagnostics, semantic_unit_context, unfinished_end_diagnostics,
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
    BorrowKind, CallFacts, CallableSymbolId, ConstantValueData, ConstantValueKind, DeclaredCopyContract,
    ExecutionProperty, IntegerConstant, NamedTypeSymbolId, PredicateInstanceData, PredicateSignatureTemplateQuery,
    SemanticValueStoreError, StructSymbolId, SymbolGraph, SymbolQueryRequest, TypeData, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};

use super::super::Compilation;
use super::borrows::{TypeContents, declared_callee};
use super::clauses::OwnClauses;
use super::ended::{EndedTypes, may_need_cleanup};
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::template::predicate_template_inputs;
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
}

/// What a body can prove, and what its own declaration states.
pub(super) struct BodyProofs<'a> {
    pub(super) own_clauses: &'a OwnClauses,
    has_postconditions: bool,
    /// Whether the body runs at compile time, so it proves even the asserted requirements of its calls.
    compile_time: bool,
    ended: &'a EndedTypes,
    ownership: &'a BodyOwnership<'a>,
    pub(super) obligations: &'a Obligations<'a>,
}

/// What the body check decides about a body without errors.
#[derive(Default)]
struct Elaboration {
    /// The asserted checks that the body proves or refutes.
    checks: BTreeMap<MirBlockId, bool>,
    cleanup: Option<(MirCleanupPlan, MirCleanupScalars)>,
}

impl Compilation {
    /// Runs the body check on a lowered body and returns the errors that it finds. Without errors, the asserted checks
    /// that it proves go, and the cleanup that it decides replaces the cleanup candidates.
    pub(super) fn elaborate_lowered_body(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Result<MirUnit, DiagnosticBag>, FactQueryError> {
        let (mir, checked) = self.analyze_body(mir, &EndCalls::new(), key, cancellation, |analysis| {
            self.check_body(analysis, key, storage, cancellation)
        })?;

        let Elaboration { checks, cleanup } = match checked {
            Ok(elaboration) => elaboration,
            Err(errors) => return Ok(Err(errors)),
        };

        let mir = bray_lowering::record_decided_checks(mir, &checks);

        let Some((plan, scalars)) = cleanup else {
            return Ok(Ok(mir));
        };

        bray_lowering::elaborate_cleanup(&mir, &plan, &scalars, self.semantic_value_store()?, storage)
            .map(Ok)
            .map_err(FactQueryError::MirCapacity)
    }

    /// Derives what the body check needs from a lowered body, and returns the body with its raw accesses recorded. The body
    /// makes `calls` itself where values end.
    pub(super) fn analyze_body<T>(
        &self,
        mir: MirUnit,
        calls: &EndCalls,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyAnalysis<'_>) -> Result<T, FactQueryError>,
    ) -> Result<(MirUnit, T), FactQueryError> {
        let constants = self.semantic_value_store()?;
        let types = self.body_borrow_types(&mir, key, cancellation)?;
        let kept = self.kept_fields(&mir, &types, cancellation)?;
        let symbols = self.available_compiler_known_symbols();
        let own = self.body_callable(key)?;
        let declared = self.declared_callees(&mir, own, cancellation)?;

        let pointers = self.written_pointers(&mir, &declared)?;

        // A default can depend on itself through the arguments that its calls omit, so it doesn't look into them.
        let defaults = if key.kind() == BoundUnitKind::RuntimeDefault {
            BTreeMap::new()
        } else {
            self.default_values(&mir, cancellation)?
        };

        let ends = self.end_changes(&mir, calls, key, cancellation)?;

        let rules = BorrowRules {
            carries_borrows: &|ty| types.any.known(ty),
            names_borrows: &|ty| types.named.known(ty),
            leads_to_borrows: &|ty| types.stored.known(ty),
            stores_named: &|ty| types.stored_named.known(ty),
            guards_borrows: &|ty| types.guarded.known(ty),
            is_raw_pointer: &|ty| symbols.type_representation(constants, ty) == Some(RepresentationRole::RawPointer),
            leads_to_pointers: &|ty| pointers.known(ty),
            declared: &|call| declared_callee(call).map(|callee| Arc::clone(&declared[&callee])),
            kept_parts: &|whole, given| kept.kept(whole, given),
            default_changes_inputs: &|id| defaults.get(&id).is_none_or(CallFacts::changes_inputs),
            default_is_pure: &|id| defaults.get(&id).is_some_and(|facts| facts.keeps(ExecutionProperty::Pure)),
            end_changes: &|ty| ends[&ty],
            body: own.map(|own| &*declared[&own]),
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
        })?;

        Ok((mir, checked))
    }

    /// Decides everything about a body, and returns the errors when it breaks a rule.
    fn check_body(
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

    /// Derives what a body can prove.
    pub(super) fn with_proofs<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyProofs<'_>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let BodyAnalysis { mir, facts, loans, terms, predicates, .. } = *analysis;
        let constants = self.semantic_value_store()?;
        let ended = self.ended_types(mir, facts, cancellation)?;
        let compile_time = self.proves_requirements(key, cancellation)?;

        let own_clauses = self.own_clauses(key, loans.declared_writes(), cancellation)?;
        let has_postconditions = own_clauses.has_postconditions;

        // Only postconditions, execution promises, the requirements of calls, the completion of finalizers, asserted
        // checks, union payloads and trusted evidence about the values that end need proofs, so other bodies skip their
        // clauses.
        let needs_proofs = own_clauses.needs_proofs()
            || !ended.finalizers.is_empty()
            || !mir.asserted_checks().is_empty()
            || accesses_union_payload(mir)
            || calls_with_requirements(mir, compile_time)
            || calls_with_trusted_requirements(mir)
            || calls_with_trusted_guarantees(mir)
            || key.is_type_requirement()
            || !self.type_requirements(changed_types(mir, constants), cancellation)?.is_empty();

        let mut own_clauses = if needs_proofs {
            let mut own_clauses = self.with_input_types(own_clauses, key, cancellation)?;

            own_clauses.constraints = self.constraint_conditions(key, cancellation)?;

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
                BodyTypes::new(request, mir, &clauses, predicates.values(), &callees)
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
                || limits_writes(clauses.promises)
                || gets_trusted_evidence(mir, &callees)
            {
                self.with_trusted_types(types, mir, &clauses, predicates, &callees, key, cancellation)?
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
            ownership: &BodyOwnership::new(mir, facts, loans),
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
        let BodyProofs { own_clauses, obligations, ownership, .. } = *proofs;
        let constants = self.semantic_value_store()?;

        let rejected = rejected_accesses(ownership, obligations).map_err(FactQueryError::SemanticValueStore)?;

        if !rejected.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    rejected_access_diagnostics(request, storage, &rejected)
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

        let kept = self.untransferable_kept_values(key, ownership, mir, cancellation)?;

        if !kept.is_empty() {
            return self
                .check_unit(key, cancellation, |request| kept_value_diagnostics(request, mir, &kept))
                .map(Err);
        }

        let (plan, unfinished) = self.planned_cleanup(key, mir, proofs, cancellation)?.unzip();

        if let Some(unfinished) = unfinished.filter(|unfinished| !unfinished.is_empty()) {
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

        let changed = proofs.has_postconditions.then(|| changed_inputs(mir, facts, constants));

        let errors = match exposed {
            Some((exposed, calls)) => {
                self.analyze_body(exposed, &calls, key, cancellation, |analysis| {
                    self.with_proofs(analysis, key, cancellation, |proofs| {
                        self.contract_errors(key, proofs, changed, cancellation)
                    })
                })?
                .1
            }
            None => self.contract_errors(key, proofs, changed, cancellation)?,
        };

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

        Ok(Ok(Elaboration { checks, cleanup }))
    }

    /// Returns the constants and the type that the cleanup of a body is elaborated with.
    fn cleanup_scalars(&self) -> Result<MirCleanupScalars, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let length = self.scalar_type(RepresentationRole::ScalarUsize)?;

        let integer = |value| {
            constants
                .intern_constant_value(ConstantValueData::new(
                    length,
                    ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
                ))
                .map(|value| MirOperand::Constant { value, ty: length })
                .map_err(FactQueryError::SemanticValueStore)
        };

        Ok(MirCleanupScalars {
            flag: self.scalar_type(RepresentationRole::ScalarBool)?,
            zero: integer(0)?,
            one: integer(1)?,
        })
    }

    /// Decides which values end where a body leaves their scopes, with the values that end unfinished on a successful
    /// exit. A body without such values has no plan.
    pub(super) fn planned_cleanup(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        proofs: &BodyProofs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Option<(MirCleanupPlan, Vec<UnfinishedEnd>)>, FactQueryError> {
        if mir.cleanup_candidates().is_empty() {
            return Ok(None);
        }

        let constants = self.semantic_value_store()?;
        let known = self.available_compiler_known_symbols();
        let premises = self.stated_type_conditions(key, cancellation)?;

        // The parts of each value that ends whose end can fail, as a whole and, after a complete finalizer step, by its
        // parts alone.
        let unfinished = proofs
            .ended
            .owners
            .iter()
            .map(|ty| {
                let whole = self.unfinished_parts(*ty, true, &premises, cancellation)?;

                let parts = match proofs.ended.finalizers.contains_key(ty) {
                    true => Some(self.unfinished_parts(*ty, false, &premises, cancellation)?),
                    false => None,
                };

                Ok((*ty, (whole, parts)))
            })
            .collect::<Result<BTreeMap<_, _>, FactQueryError>>()?;

        let unfinished_parts = |ty: TypeId, whole: bool| {
            let (whole_parts, parts) = unfinished.get(&ty).unwrap_or_else(|| {
                panic!("the body check asks what of a value can end unfinished only for values that end, not {ty:?}")
            });

            match whole {
                true => whole_parts.clone(),
                false => parts
                    .clone()
                    .expect("only a finalizer step that can be complete leaves the parts alone"),
            }
        };

        let error_variant = |ty: TypeId| {
            (known.type_representation(constants, ty) == Some(RepresentationRole::Result))
                .then(|| known.result_representation().expect("a Result type has its representation"))
                .map(|result| result.error_variant())
        };

        let parts = |ty: TypeId| -> Vec<MirProjection> {
            proofs.ended.parts.get(&ty).cloned().unwrap_or_else(|| {
                panic!("the body check asks for the parts of {ty:?} only when the body moves parts out of it")
            })
        };

        let needs_cleanup = |ty: TypeId| may_need_cleanup(constants, self.available_compiler_known_symbols(), ty);

        let finalizer = |ty: TypeId| {
            assert!(
                proofs.ended.owners.contains(&ty),
                "the body check asks only for finalizers of values that end"
            );

            proofs.ended.finalizers.get(&ty).cloned()
        };

        let flags = |array: TypeId, entry: TypeId| -> Result<TypeId, SemanticValueStoreError> {
            let TypeData::Array { length, .. } = constants.type_data(array) else {
                panic!("a body names the elements of a fixed array only, not of {array:?}");
            };

            constants.intern_type(TypeData::Array { element: entry, length: *length })
        };

        let borrow = |target: TypeId| constants.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target });

        let types = CleanupTypes {
            finalizer: &finalizer,
            parts: &parts,
            needs_cleanup: &needs_cleanup,
            unfinished_parts: &unfinished_parts,
            error_variant: &error_variant,
            flag: self.scalar_type(RepresentationRole::ScalarBool)?,
            flags: &flags,
            borrow: &borrow,
            finished: self.compiler_known_predicate("Finished"),
        };

        cleanup_plan(proofs.ownership, proofs.obligations, &types, self.cleanup_receiver(key, mir)?)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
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

        let UnprovenClauses { requirements, postconditions, values } =
            obligations.unproven_clauses().map_err(FactQueryError::SemanticValueStore)?;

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

    /// Returns the types of the parameters of each trusted predicate that a body and its calls speak of.
    fn trusted_predicate_parameters(
        &self,
        mir: &MirUnit,
        clauses: &BodyClauses<'_>,
        predicates: &HashMap<MirPredicateReference, PredicateCondition>,
        callees: &KnownCallees,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<PredicateInstanceData, Vec<TypeId>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        trusted_predicates(values, mir, clauses, predicates.values(), callees)
            .map_err(FactQueryError::SemanticValueStore)?
            .into_iter()
            .map(|predicate| {
                let signature = context
                    .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(
                        predicate.definition(),
                    ))
                    .map_err(binding_query_error)?;

                let parameters = predicate_template_inputs(self, signature.value(), Vec::new())?
                    .into_iter()
                    .map(|input| Ok(values.substitute_type(input.ty, predicate.substitution())?))
                    .collect::<Result<_, FactQueryError>>()?;

                Ok((predicate, parameters))
            })
            .collect()
    }

    /// Adds what the proofs of trusted conditions need to know about the types of a body.
    pub(super) fn with_trusted_types(
        &self,
        types: BodyTypes,
        mir: &MirUnit,
        clauses: &BodyClauses<'_>,
        predicates: &HashMap<MirPredicateReference, PredicateCondition>,
        callees: &KnownCallees,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BodyTypes, FactQueryError> {
        let pointer_free = self.pointer_free_types(types.described())?;
        let parameters = self.trusted_predicate_parameters(mir, clauses, predicates, callees, cancellation)?;

        self.check_unit(key, cancellation, |request| {
            types.with_trusted(request, pointer_free, parameters)
        })
    }

    /// Returns those of some types whose values lead to no raw memory.
    fn pointer_free_types(&self, types: &BTreeSet<TypeId>) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let mut pointers = TypeContents::raw_pointers();
        let mut free = BTreeSet::new();

        for ty in types {
            if !self.may_contain(*ty, &mut pointers)? {
                free.insert(*ty);
            }
        }

        Ok(free)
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
