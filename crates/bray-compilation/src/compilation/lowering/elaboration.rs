use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, LifecycleCallable, StoragePlan};
use bray_checker::body::{
    BodyClauses, BodyFacts, BodyLoans, BodyOwnership, BodyTerms, BodyTypes, BorrowRules, CleanupTypes,
    FinalizerPromise, KnownCallees, Obligations, PredicateCondition, accesses_union_payload, calls_with_requirements,
    calls_with_trusted_requirements, changed_inputs, cleanup_plan, escaping_borrows, has_raw_accesses, limits_writes,
    raw_accesses, rejected_accesses, trusted_predicates, unproven_requirement_diagnostics,
};
use bray_checker::{
    CheckerQueryResult, CheckerUnitView, escaping_borrow_diagnostics, rejected_access_diagnostics,
    semantic_unit_context,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticBag, DiagnosticOwnedInputChange};
use bray_ir::{
    MirBlockId, MirCleanupPlan, MirCleanupScalars, MirFieldReference, MirOperand, MirOperationId, MirOperationKind,
    MirPredicateReference, MirProjection, MirProjectionKind, MirUnit,
};
use bray_lowering::CompileTimeUnit;
use bray_source::{SourceSpan, TextRange};
use bray_symbols::{
    BorrowKind, CallFacts, CallableSymbolId, ConstantValueData, ConstantValueKind, DeclaredCopyContract,
    DeclaredStorageShape, ExecutionProperty, IntegerConstant, NamedTypeSymbolId, PredicateInstanceData,
    PredicateSignatureTemplateQuery, SemanticValueStore, SemanticValueStoreError, StructSymbolId, SymbolGraph,
    SymbolOrdinal, SymbolQueryRequest, TypeAssociatedLifecycleSlot, TypeData, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};

use super::super::Compilation;
use super::borrows::{TypeContents, declared_callee};
use super::clauses::OwnClauses;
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
        let (mir, checked) = self.analyze_body(mir, key, cancellation, |analysis| {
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

    /// Derives what the body check needs from a lowered body, and returns the body with its raw accesses recorded.
    pub(super) fn analyze_body<T>(
        &self,
        mir: MirUnit,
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

        let rules = BorrowRules {
            carries_borrows: &|ty| types.any.known(ty),
            names_borrows: &|ty| types.named.known(ty),
            leads_to_borrows: &|ty| types.stored.known(ty),
            stores_named: &|ty| types.stored_named.known(ty),
            is_raw_pointer: &|ty| symbols.type_representation(constants, ty) == Some(RepresentationRole::RawPointer),
            leads_to_pointers: &|ty| pointers.known(ty),
            declared: &|call| declared_callee(call).map(|callee| Arc::clone(&declared[&callee])),
            kept_parts: &|whole, given| kept.kept(whole, given),
            default_changes_inputs: &|id| defaults.get(&id).is_none_or(CallFacts::changes_inputs),
            default_is_pure: &|id| defaults.get(&id).is_some_and(|facts| facts.keeps(ExecutionProperty::Pure)),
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

    fn check_body(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Result<Elaboration, DiagnosticBag>, FactQueryError> {
        let BodyAnalysis { mir, own, facts, loans, terms, predicates, .. } = *analysis;
        let constants = self.semantic_value_store()?;

        // A value that ends by its parts is a destructor's receiver or one the body moves parts out of, so only those
        // types need their parts.
        let paths = facts.move_paths();
        let mut moved_out = BTreeSet::new();

        if let Some(continuation) = mir.cleanup_continuation() {
            moved_out.insert(
                mir.storage(continuation.receiver())
                    .expect("a destructor has storage for its receiver")
                    .ty(),
            );
        }

        for (storage, _) in mir.storages_with_ids() {
            paths.for_each_in(paths.root(storage), |path| {
                if !paths.children(path).is_empty() {
                    moved_out.insert(paths.ty(path));
                }
            });
        }

        let mut parts_of = HashMap::new();

        for ty in moved_out {
            parts_of.insert(ty, self.cleanup_parts(ty)?);
        }

        let parts = |ty: TypeId| -> Vec<MirProjection> {
            parts_of.get(&ty).cloned().unwrap_or_else(|| {
                panic!("the body check asks for the parts of {ty:?} only when the body moves parts out of it")
            })
        };

        let needs_cleanup = |ty: TypeId| may_need_cleanup(constants, self.available_compiler_known_symbols(), ty);

        self.assert_single_owners(mir, key, cancellation)?;

        let mut owners = parts_of
            .values()
            .flatten()
            .map(MirProjection::result_type)
            .collect::<BTreeSet<_>>();

        for candidate in mir.cleanup_candidates() {
            let operation = mir.operation(*candidate).expect("a candidate belongs to its body");

            let MirOperationKind::Cleanup { place, .. } = operation.kind() else {
                panic!("cleanup candidate {candidate:?} is a cleanup");
            };

            owners.insert(place.ty());

            paths.for_each_in(paths.root(place.storage()), |path| {
                owners.insert(paths.ty(path));
            });
        }

        let mut finalizers = HashMap::new();

        for ty in &owners {
            if let Some(finalizer) = self.completable_finalizer(*ty, cancellation)? {
                finalizers.insert(*ty, finalizer);
            }
        }

        let finalizer = |ty: TypeId| {
            assert!(
                owners.contains(&ty),
                "the body check asks only for finalizers of values that end"
            );

            finalizers.get(&ty).cloned()
        };

        let compile_time = self.proves_requirements(key, cancellation)?;

        let own_clauses = self.own_clauses(key, loans.declared_writes(), cancellation)?;
        let has_postconditions = own_clauses.has_postconditions;

        // Only postconditions, execution promises, the requirements of calls, the completion of finalizers, asserted checks and union payloads
        // need proofs, so other bodies skip their clauses.
        let needs_proofs = own_clauses.needs_proofs()
            || !finalizers.is_empty()
            || !mir.asserted_checks().is_empty()
            || accesses_union_payload(mir)
            || calls_with_requirements(mir, compile_time)
            || calls_with_trusted_requirements(mir);

        let own_clauses = if needs_proofs {
            let mut own_clauses = self.with_input_types(own_clauses, key, cancellation)?;

            own_clauses.constraints = self.constraint_conditions(key, cancellation)?;

            own_clauses
        } else {
            OwnClauses::default()
        };

        let clauses = own_clauses.as_body_clauses(compile_time);

        let (types, callees) = if needs_proofs {
            let callees = self.known_callees(analysis, &clauses, key, cancellation)?;

            let types = self.check_unit(key, cancellation, |request| {
                BodyTypes::new(request, mir, &clauses, predicates.values(), &callees)
            })?;

            // Only trusted evidence and write sets speak of raw memory.
            let types = if calls_with_trusted_requirements(mir) || limits_writes(clauses.promises) {
                self.with_trusted_types(types, mir, &clauses, &callees, key, cancellation)?
            } else {
                types
            };

            (types, callees)
        } else {
            Default::default()
        };

        let obligations = Obligations::new(mir, facts, terms, constants, clauses, types, &callees);

        let ownership = BodyOwnership::new(mir, facts, loans);
        let rejected = rejected_accesses(&ownership, &obligations).map_err(FactQueryError::SemanticValueStore)?;

        if !rejected.is_empty() {
            return self
                .check_unit(key, cancellation, |request| {
                    rejected_access_diagnostics(request, storage, &rejected)
                })
                .map(Err);
        }

        let escaping = escaping_borrows(&ownership);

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

        let errors = self.contract_errors(
            key,
            &own_clauses,
            has_postconditions.then(|| changed_inputs(mir, facts, constants)),
            &obligations,
            compile_time,
            cancellation,
        )?;

        if !errors.is_empty() {
            return Ok(Err(errors));
        }

        // A condition that exists only at compile time has nothing to elaborate.
        if CompileTimeUnit::try_new(key.clone()).is_some() {
            return Ok(Ok(Elaboration::default()));
        }

        let checks = obligations.decided_checks().map_err(FactQueryError::SemanticValueStore)?;

        if mir.cleanup_candidates().is_empty() {
            let errors = self.promise_errors(analysis, key, &own_clauses.promises, &obligations, None, cancellation)?;

            return Ok(if errors.is_empty() {
                Ok(Elaboration { checks, cleanup: None })
            } else {
                Err(errors)
            });
        }

        let flag = self.scalar_type(RepresentationRole::ScalarBool)?;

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
            flag,
            flags: &flags,
            borrow: &borrow,
        };

        let plan = cleanup_plan(&ownership, &obligations, &types).map_err(FactQueryError::SemanticValueStore)?;

        let errors =
            self.promise_errors(analysis, key, &own_clauses.promises, &obligations, Some(&plan), cancellation)?;

        if !errors.is_empty() {
            return Ok(Err(errors));
        }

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

        let scalars = MirCleanupScalars { flag, zero: integer(0)?, one: integer(1)? };

        Ok(Ok(Elaboration { checks, cleanup: Some((plan, scalars)) }))
    }

    /// Returns the errors for what the calls of a body require and its own declaration promises, when the body doesn't
    /// establish it. `changed` has the inputs that the body owns and changes, when its declaration has postconditions.
    fn contract_errors(
        &self,
        key: &BoundUnitKey,
        own: &OwnClauses,
        changed: Option<BTreeMap<u32, DiagnosticOwnedInputChange>>,
        obligations: &Obligations<'_>,
        compile_time: bool,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut errors = DiagnosticBag::new();

        let unproven = obligations
            .unproven_requirements()
            .map_err(FactQueryError::SemanticValueStore)?;

        if !unproven.is_empty() {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            errors = self.check_unit(key, cancellation, |request| {
                unproven_requirement_diagnostics(
                    request,
                    expressions.result().value().selections(),
                    &unproven,
                    compile_time,
                )
            })?;
        }

        let changed = changed.filter(|changed| !changed.is_empty());

        if let Some(changed) = &changed {
            let mentions = self.changed_input_errors(key, changed, cancellation)?;

            // A postcondition about a changed input can't be proven either, which says nothing new.
            if !mentions.is_empty() {
                return Ok(errors.merged(&mentions));
            }
        }

        let unproven = obligations
            .unproven_postconditions()
            .map_err(FactQueryError::SemanticValueStore)?;

        if !unproven.is_empty() {
            errors = errors.merged(&self.postcondition_errors(key, own, unproven, cancellation)?);
        }

        Ok(errors)
    }

    /// Returns the types of the parameters of each trusted predicate that a body and its calls speak of.
    fn trusted_predicate_parameters(
        &self,
        mir: &MirUnit,
        clauses: &BodyClauses<'_>,
        callees: &KnownCallees,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<PredicateInstanceData, Vec<TypeId>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        trusted_predicates(values, mir, clauses, callees)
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
        callees: &KnownCallees,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BodyTypes, FactQueryError> {
        let pointer_free = self.pointer_free_types(types.described())?;
        let parameters = self.trusted_predicate_parameters(mir, clauses, callees, cancellation)?;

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

    /// Returns what the declaration of a type's finalizer promises. A finalizer that never promises to be pure and total always runs, so it has none here.
    fn completable_finalizer(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<FinalizerPromise>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.available_compiler_known_symbols();
        let selected = self.selected_lifecycle_signature(ty, TypeAssociatedLifecycleSlot::Finalizer, cancellation)?;

        let Some((callable, signature)) = selected.value() else {
            return Ok(None);
        };

        let contract = self.declared_execution_contract(*callable, cancellation)?;

        let completable = contract.domains.iter().any(|domain| {
            [ExecutionProperty::Pure, ExecutionProperty::Total]
                .iter()
                .all(|property| domain.properties.contains(property))
        });

        if !completable {
            return Ok(None);
        }

        let finalizer = LifecycleCallable::from_signature(values, symbols, *callable, signature)
            .map_err(FactQueryError::SemanticValueStore)?;

        let success = symbols
            .result_payloads(values, finalizer.result.completion_type())
            .and_then(|_| symbols.result_representation())
            .map(|result| result.success_variant());

        Ok(Some(FinalizerPromise { contract: Arc::new(contract), success }))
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

    /// Returns the parts that a partly moved value of `ty` ends one by one: the fields of a struct, the elements of a tuple,
    /// the contents of a nullable and the payload members of each union variant. A member without a name is reached by
    /// its position.
    pub(super) fn cleanup_parts(&self, ty: TypeId) -> Result<Vec<MirProjection>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let part = |kind, result| MirProjection::new(kind, ty, result);
        let position = |index: usize| u32::try_from(index).expect("a value's parts are counted in `u32`");

        let parts = match values.type_data(ty) {
            TypeData::Tuple(elements) => elements
                .iter()
                .enumerate()
                .map(|(index, element)| part(MirProjectionKind::TupleField(position(index)), *element))
                .collect(),
            TypeData::Nullable(element) => vec![part(MirProjectionKind::NullableValue, *element)],
            TypeData::Named { definition, substitution } => {
                let cancellation = &self.state.cancellation;
                let representation = self.declared_type_representation_with_cancellation(*definition, cancellation)?;
                let mut parts = Vec::new();

                match representation.value().storage() {
                    DeclaredStorageShape::Structure(members) => {
                        for (index, member) in members.iter().enumerate() {
                            let kind = member.field().map_or_else(
                                || MirProjectionKind::TupleField(position(index)),
                                |field| MirProjectionKind::Field(MirFieldReference::Struct(field)),
                            );

                            parts
                                .push(part(kind, self.resolve_codegen_type(member.ty(), *substitution, cancellation)?));
                        }
                    }
                    DeclaredStorageShape::Union(variants) => {
                        for variant in variants.iter() {
                            for (index, member) in variant.members().iter().enumerate() {
                                let kind = match member.field() {
                                    Some(field) => {
                                        MirProjectionKind::ActiveUnionPayloadField { variant: variant.variant(), field }
                                    }
                                    None => MirProjectionKind::ActiveUnionPayloadElement {
                                        variant: variant.variant(),
                                        ordinal: SymbolOrdinal::new(position(index)),
                                    },
                                };

                                parts.push(part(
                                    kind,
                                    self.resolve_codegen_type(member.ty(), *substitution, cancellation)?,
                                ));
                            }
                        }
                    }
                }

                parts
            }
            _ => Vec::new(),
        };

        Ok(parts)
    }
}

/// Whether the end of a value of a type may do anything. Only types that clearly need no cleanup are ruled out.
fn may_need_cleanup(
    values: &SemanticValueStore,
    symbols: &bray_symbols::AvailableCompilerKnownSymbols,
    ty: TypeId,
) -> bool {
    match values.type_data(ty) {
        TypeData::Borrow { .. } | TypeData::ExactInteger { .. } | TypeData::Callable(_) => false,
        TypeData::Tuple(elements) => elements.iter().any(|element| may_need_cleanup(values, symbols, *element)),
        TypeData::Array { element, .. } | TypeData::Nullable(element) => may_need_cleanup(values, symbols, *element),
        TypeData::Named { .. } => !symbols.type_representation(values, ty).is_some_and(is_plain),
        _ => true,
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
