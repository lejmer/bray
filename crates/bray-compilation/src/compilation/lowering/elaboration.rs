use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, LifecycleCallable, StoragePlan};
use bray_checker::body::{
    BodyClauses, BodyFacts, BodyLoans, BodyOwnership, BodyTerms, BodyTypes, BorrowRules, CleanupTypes,
    FinalizerPromise, Obligations, PredicateCondition, accesses_union_payload, calls_with_requirements, cleanup_plan,
    escaping_borrows, has_raw_accesses, raw_accesses, rejected_accesses, unproven_requirement_diagnostics,
};
use bray_checker::{
    CheckerQueryResult, CheckerUnitView, escaping_borrow_diagnostics, rejected_access_diagnostics,
    semantic_unit_context,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{
    MirCallTarget, MirCleanupScalars, MirFieldReference, MirOperand, MirOperationKind, MirPredicateReference,
    MirProjection, MirProjectionKind, MirUnit,
};
use bray_source::{SourceSpan, TextRange};
use bray_symbols::{
    BorrowKind, CallableContractClause, CallableContractClauseKind, CallablePredicateContractsQuery, CallableSymbolId,
    ConstantTermId, ConstantValueData, ConstantValueKind, DeclaredCopyContract, DeclaredStorageShape,
    ExecutionProperty, IntegerConstant, NamedTypeSymbolId, PredicateDomain, PredicateSemanticSummary,
    SemanticValueStore, SemanticValueStoreError, StructSymbolId, SymbolGraph, SymbolOrdinal, SymbolQueryRequest,
    TypeAssociatedLifecycleSlot, TypeData, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};

use super::super::Compilation;
use super::borrows::declared_callee;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::{CancellationToken, FactQueryError};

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
        let constants = self.semantic_value_store()?;
        let types = self.body_borrow_types(&mir, key, cancellation)?;
        let symbols = self.available_compiler_known_symbols();
        let own = self.body_callable(key)?;
        let declared = self.declared_borrows(&mir, own, cancellation)?;

        let rules = BorrowRules {
            carries_borrows: &|ty| types.any.known(ty),
            names_borrows: &|ty| types.named.known(ty),
            leads_to_borrows: &|ty| types.stored.known(ty),
            is_raw_pointer: &|ty| symbols.type_representation(constants, ty) == Some(RepresentationRole::RawPointer),
            declared: &|call| declared_callee(call).map(|callee| Arc::clone(&declared[&callee])),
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

        self.assert_single_owners(&mir, key, cancellation)?;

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

        // A static initializer still checks what a callee asserts, while the initializer of each instance runs.
        let compile_time = !key.is_static_initializer() && self.unit_requires_constant_evaluation(key, cancellation)?;

        // Only the requirements of calls, the completion of finalizers, asserted checks and union payloads need proofs, so
        // other bodies skip their clauses.
        let needs_proofs = !finalizers.is_empty()
            || !mir.asserted_checks().is_empty()
            || accesses_union_payload(&mir)
            || calls_with_requirements(&mir, compile_time);

        let (requires, inputs) = if needs_proofs {
            self.body_requirements(key, cancellation)?
        } else {
            (Vec::new(), 0)
        };

        let types = if needs_proofs {
            let own = requires.iter().copied();

            self.check_unit(key, cancellation, |request| {
                BodyTypes::new(request, &mir, (own, inputs), predicates.values())
            })?
        } else {
            BodyTypes::default()
        };

        let clauses = BodyClauses { requires: &requires, inputs, compile_time };
        let obligations = Obligations::new(&mir, &facts, &terms, constants, clauses, types);

        let ownership = BodyOwnership::new(&mir, &facts, &loans);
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

        let unproven = obligations
            .unproven_requirements()
            .map_err(FactQueryError::SemanticValueStore)?;

        if !unproven.is_empty() {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            return self
                .check_unit(key, cancellation, |request| {
                    unproven_requirement_diagnostics(
                        request,
                        expressions.result().value().selections(),
                        unproven,
                        compile_time,
                    )
                })
                .map(Err);
        }

        let checks = obligations.decided_checks().map_err(FactQueryError::SemanticValueStore)?;

        if mir.cleanup_candidates().is_empty() {
            return Ok(Ok(bray_lowering::record_decided_checks(mir, &checks)));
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

        let mir = bray_lowering::record_decided_checks(mir, &checks);

        bray_lowering::elaborate_cleanup(&mir, &plan, &scalars, constants, storage)
            .map(Ok)
            .map_err(FactQueryError::MirCapacity)
    }

    /// Asks a question about the source of a body.
    fn check_unit<T>(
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

    /// Returns the declaration that a body belongs to, when it is the body of a declared callable.
    fn body_callable(&self, key: &BoundUnitKey) -> Result<Option<CallableSymbolId>, FactQueryError> {
        if key.kind() != BoundUnitKind::CallableBody {
            return Ok(None);
        }

        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("callable body retains its declaration");

        Ok(Some(
            CallableSymbolId::try_from_any(owner).expect("callable body belongs to a callable"),
        ))
    }

    /// Returns the conditions that a body's own declaration or lambda requires, and the number of inputs it takes.
    fn body_requirements(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<ConstantTermId>, usize), FactQueryError> {
        if key.kind() == BoundUnitKind::AnonymousCallable {
            let ty = self.anonymous_callable_type(key, cancellation)?;

            let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(ty) else {
                panic!("a lambda has a callable type: {ty:?}");
            };

            let requirements = callable.phase_behaviors().invocation().predicate_requirements();

            return Ok((
                requirements.iter().filter_map(observed_condition).collect(),
                callable.parameters().len(),
            ));
        }

        let Some(callable) = self.body_callable(key)? else {
            return Ok((Vec::new(), 0));
        };

        let clauses = self.predicate_clauses(callable, cancellation)?;

        Ok((
            clauses
                .iter()
                .filter(|clause| clause.kind() == CallableContractClauseKind::Requires)
                .filter_map(|clause| observed_condition(&clause.predicate()?))
                .collect(),
            self.execution_callable_inputs(callable.into_any(), cancellation)?.len(),
        ))
    }

    /// Returns what each predicate that a body evaluates says to a proof.
    fn predicate_conditions(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<MirPredicateReference, PredicateCondition>, FactQueryError> {
        let mut conditions = HashMap::new();

        for operation in mir.operations() {
            if let MirOperationKind::Call(call) = operation.kind()
                && let MirCallTarget::Predicate(predicate) = call.target()
                && !conditions.contains_key(predicate)
                && let Some(condition) = self.predicate_condition(predicate, cancellation)?
            {
                conditions.insert(predicate.clone(), condition);
            }
        }

        Ok(conditions)
    }

    /// Returns the condition that a predicate helper evaluates. A condition without a portable form, such as one that
    /// iterates a generator, says nothing to a proof.
    fn predicate_condition(
        &self,
        predicate: &MirPredicateReference,
        cancellation: &CancellationToken,
    ) -> Result<Option<PredicateCondition>, FactQueryError> {
        let (callable, ordinal) = match predicate {
            MirPredicateReference::Clause { callable, ordinal } => (callable.instance(), *ordinal),
            MirPredicateReference::Condition { condition, input_types } => {
                return Ok(Some(PredicateCondition {
                    condition: *condition,
                    inputs: (0..input_types.len()).map(Some).collect(),
                }));
            }
            MirPredicateReference::Predicate(_) => return Ok(None),
        };

        let condition = self
            .predicate_clauses(callable.definition().callable_symbol(), cancellation)?
            .iter()
            .find(|clause| clause.ordinal() == ordinal)
            .and_then(|clause| clause.predicate())
            .filter(|predicate| predicate.domain() == PredicateDomain::Value)
            .and_then(|predicate| predicate.condition());

        let template = self.declared_predicate_template(callable.definition(), ordinal, cancellation)?;

        let (Some(condition), Some(template)) = (condition, template.value()) else {
            return Ok(None);
        };

        let (mut inputs, result) = crate::compilation::template::clause_helper_positions(&template.template);

        inputs.push(result);

        let condition = self
            .semantic_value_store()?
            .substitute_constant_term(condition, callable.substitution())
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(PredicateCondition { condition, inputs: inputs.into() }))
    }

    fn predicate_clauses(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[CallableContractClause]>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let clauses = context
            .resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(callable))
            .map_err(crate::compilation::binder::binding_query_error)?;

        Ok(Arc::clone(clauses.value()))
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

/// Returns the condition of a predicate over values.
fn observed_condition(predicate: &PredicateSemanticSummary) -> Option<ConstantTermId> {
    (predicate.domain() != PredicateDomain::Execution)
        .then(|| predicate.condition())
        .flatten()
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
