use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, LifecycleCallable, StoragePlan};
use bray_checker::body::{
    BodyClauses, BodyFacts, BodyLoans, BodyOwnership, BodyTerms, CleanupTypes, FinalizerPromise, Obligations,
    PredicateCondition, RejectedAccess, accesses_union_payload, cleanup_plan, has_raw_accesses, raw_accesses,
    rejected_accesses,
};
use bray_checker::{CheckerUnitView, rejected_access_diagnostics, semantic_unit_context};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{
    MirCall, MirCallTarget, MirCleanupScalars, MirFieldReference, MirOperand, MirOperationKind, MirPredicateReference,
    MirProjection, MirProjectionKind, MirUnit,
};
use bray_symbols::{
    BorrowKind, CallableContractClause, CallableInstanceData, CallablePredicateContractsQuery, CallableSymbolId,
    ConstantValueData, ConstantValueKind, DeclaredCopyContract, DeclaredStorageShape, ExecutionProperty,
    IntegerConstant, NamedTypeSymbolId, PredicateDomain, SemanticValueStore, SemanticValueStoreError, StructSymbolId,
    SymbolOrdinal, SymbolQueryRequest, TypeAssociatedLifecycleSlot, TypeData, TypeId,
};

use super::super::Compilation;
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
        let mut carriers = HashMap::new();

        for ty in mir
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(mir.values().iter().map(|value| value.ty()))
            .chain(accessed_types(&mir))
        {
            self.carries_borrows(ty, &mut BTreeSet::new(), &mut carriers)?;
        }

        let carries_borrows = |ty: TypeId| carriers[&ty];

        let predicates = self.predicate_conditions(&mir, cancellation)?;
        let conditions = |predicate: &MirPredicateReference| predicates.get(predicate).cloned();

        let mir = if has_raw_accesses(&mir) {
            let facts = BodyFacts::new(&mir);
            let loans = BodyLoans::new(&mir, &facts, constants, &carries_borrows);
            let terms = BodyTerms::new(&mir, &facts, constants, &loans, &conditions);
            let accesses = raw_accesses(&mir, &facts, &terms);

            bray_lowering::record_raw_accesses(mir, accesses)
        } else {
            mir
        };

        let facts = BodyFacts::new(&mir);
        let loans = BodyLoans::new(&mir, &facts, constants, &carries_borrows);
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

        // Only the completion of finalizers, asserted checks and union payloads need conditions, so other bodies skip
        // their clauses.
        let needs_conditions =
            !finalizers.is_empty() || !mir.asserted_checks().is_empty() || accesses_union_payload(&mir);

        let (body, inputs, callees) = if !needs_conditions {
            (Arc::from([]), 0, HashMap::new())
        } else {
            let (body, inputs) = self.body_clauses(key, cancellation)?;

            (body, inputs, self.callee_clauses(&mir, cancellation)?)
        };

        let callee = |call: &MirCall| match call.target() {
            MirCallTarget::Direct(reference) => Arc::clone(&callees[&reference.instance()]),
            _ => Arc::from([]),
        };

        let clauses = BodyClauses { body: &body, inputs, callee: &callee };

        let obligations = Obligations::new(&mir, &facts, &terms, constants, clauses)
            .with_symbols(self.available_compiler_known_symbols());

        let ownership = BodyOwnership::new(&mir, &facts, &loans);
        let rejected = rejected_accesses(&ownership, &obligations).map_err(FactQueryError::SemanticValueStore)?;

        if !rejected.is_empty() {
            return self.rejected_access_errors(key, storage, &rejected, cancellation).map(Err);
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
            carries_borrows: &carries_borrows,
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

    fn rejected_access_errors(
        &self,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        rejected: &[RejectedAccess],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;
        let semantic = semantic_unit_context(context.symbols(), bound.result().value());
        let request = CheckerUnitView::new(bound.result().value(), &semantic, &context);

        Ok(rejected_access_diagnostics(request, storage, rejected)?)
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

    /// Returns the clauses of a body's own declaration, and the number of inputs it takes. Only a declared callable
    /// states any.
    fn body_clauses(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(Arc<[CallableContractClause]>, usize), FactQueryError> {
        if key.kind() != BoundUnitKind::CallableBody {
            return Ok((Arc::from([]), 0));
        }

        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("callable body retains its declaration");

        let callable = CallableSymbolId::try_from_any(owner).expect("callable body belongs to a callable");
        let clauses = self.predicate_clauses(callable, cancellation)?;

        Ok((clauses, self.execution_callable_inputs(owner, cancellation)?.len()))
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

    /// Returns the clauses of each declared callable a body calls, for the call's generic arguments.
    fn callee_clauses(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<CallableInstanceData, Arc<[CallableContractClause]>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut callees = HashMap::new();

        for operation in mir.operations() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let MirCallTarget::Direct(reference) = call.target() else {
                continue;
            };

            let std::collections::hash_map::Entry::Vacant(entry) = callees.entry(reference.instance()) else {
                continue;
            };

            let callable = *entry.key();

            let clauses = self
                .predicate_clauses(callable.definition().callable_symbol(), cancellation)?
                .iter()
                .map(|clause| values.substitute_value(clause, callable.substitution()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(FactQueryError::SemanticValueStore)?;

            entry.insert(clauses.into());
        }

        Ok(callees)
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

    /// Whether a value of a type can contain a borrow, as the result dependencies of calls need it. Types whose structure
    /// isn't known here, such as type parameters, trait views and opaque foreign types, may.
    fn carries_borrows(
        &self,
        ty: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut HashMap<TypeId, bool>,
    ) -> Result<bool, FactQueryError> {
        if let Some(carries) = known.get(&ty) {
            return Ok(*carries);
        }

        let values = self.semantic_value_store()?;
        let available = self.available_compiler_known_symbols();

        let carries = match values.type_data(ty) {
            TypeData::Borrow { .. } => true,
            TypeData::ExactInteger { .. } | TypeData::Callable(_) => false,
            TypeData::Tuple(elements) => {
                let mut carries = false;

                for element in elements.iter() {
                    carries |= self.carries_borrows(*element, visiting, known)?;
                }

                carries
            }
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element) => self.carries_borrows(*element, visiting, known)?,
            TypeData::OwnedIndirection { target, .. } => self.carries_borrows(*target, visiting, known)?,
            TypeData::Named { definition, substitution } => match available.type_representation(values, ty) {
                Some(role) if is_plain(role) => false,
                Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => {
                    let element = available
                        .unary_representation_argument(values, role, ty)
                        .expect("protected storage keeps its payload type");

                    self.carries_borrows(element, visiting, known)?
                }
                Some(RepresentationRole::Future | RepresentationRole::Task) => true,
                _ => self.fields_carry_borrows(*definition, *substitution, visiting, known)?,
            },
            TypeData::Error
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. }
            | TypeData::Generator(_)
            | TypeData::TraitView(_) => true,
        };

        // A type that is still being visited counted as carrying nothing, so only the outermost answer is final.
        if carries || visiting.is_empty() {
            known.insert(ty, carries);
        }

        Ok(carries)
    }

    /// Whether some field of a named type can contain a borrow. A type reached again through its own fields adds nothing
    /// its other fields don't.
    fn fields_carry_borrows(
        &self,
        definition: NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut HashMap<TypeId, bool>,
    ) -> Result<bool, FactQueryError> {
        if !visiting.insert(definition) {
            return Ok(false);
        }

        let cancellation = &self.state.cancellation;

        if let Some(element) = self.raw_buffer_element(definition, substitution, cancellation)?
            && self.carries_borrows(element, visiting, known)?
        {
            visiting.remove(&definition);

            return Ok(true);
        }

        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;
        let declared = representation.value();

        if declared.is_recovered() || declared.is_incomplete() || declared.opaque_size().is_some() {
            visiting.remove(&definition);

            return Ok(true);
        }

        let templates: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members.iter().map(|member| member.ty()).collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter().map(|member| member.ty()))
                .collect(),
        };

        let mut carries = false;

        for template in templates {
            let field = self.resolve_codegen_type(template, substitution, cancellation)?;

            if self.carries_borrows(field, visiting, known)? {
                carries = true;

                break;
            }
        }

        visiting.remove(&definition);

        Ok(carries)
    }
}

/// Returns the types of the parts that a body reaches inside its storage.
fn accessed_types(mir: &MirUnit) -> BTreeSet<TypeId> {
    let mut types = BTreeSet::new();

    let mut visit = |_, projections: &[MirProjection], _| {
        types.extend(projections.last().map(MirProjection::result_type));
    };

    for operation in mir.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in mir.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    types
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
const fn is_plain(role: RepresentationRole) -> bool {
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
