use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, BoundUnitRoot, LifecycleCallable};
use bray_checker::flow::{BodyFacts, FinalizerPromise, UnfinishedEnd};
use bray_ir::{
    MirAsyncOperation, MirCallTarget, MirFieldReference, MirFrameInitializer, MirOperationKind, MirProjection,
    MirProjectionKind, MirUnit, MirValueId,
};
use bray_symbols::{
    CallableExecution, DeclaredStorageShape, ExecutionProperty, SemanticValueStore, SymbolOrdinal,
    TypeAssociatedLifecycleSlot, TypeCondition, TypeData, TypeId, TypeWalk,
};

use super::super::Compilation;
use super::elaboration::is_plain;
use super::limited::BodyScope;
use crate::compilation::basic_types::ContentLocation;
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::type_cycles::TELLING_VERSIONS;
use crate::fact::{CancellationToken, FactQueryError};

/// The types of the values that end in a body.
pub(super) struct EndedTypes {
    /// The parts of those that end part by part.
    pub(super) parts: HashMap<TypeId, Vec<MirProjection>>,
    /// Those of them with whole-value lifecycle behavior, a finalizer or a destructor, which never end part by part.
    pub(super) whole_lifecycle: BTreeSet<TypeId>,
    pub(super) owners: BTreeSet<TypeId>,
    /// What the finalizers promise that can have nothing to do, or that can be known to return no error.
    pub(super) finalizers: HashMap<TypeId, FinalizerPromise>,
}

impl Compilation {
    /// Returns what decides how the values that end in a body do so.
    pub(super) fn ended_types(
        &self,
        mir: &MirUnit,
        facts: &BodyFacts,
        can_wait: bool,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndedTypes, FactQueryError> {
        let paths = facts.move_paths();
        let parts = self.parts_of_ended_values(mir, facts)?;
        let mut whole_lifecycle = BTreeSet::new();

        for ty in parts.keys() {
            if self.has_whole_value_lifecycle(*ty, cancellation)? {
                whole_lifecycle.insert(*ty);
            }
        }

        let mut owners = parts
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
            if let Some(finalizer) = self.completable_finalizer(*ty, can_wait, known, cancellation)? {
                finalizers.insert(*ty, finalizer);
            }
        }

        Ok(EndedTypes { parts, whole_lifecycle, owners, finalizers })
    }

    /// Returns the parts of the types whose values can end part by part in a body. Such a value is a destructor's
    /// receiver or one that the body moves parts out of.
    pub(super) fn parts_of_ended_values(
        &self,
        mir: &MirUnit,
        facts: &BodyFacts,
    ) -> Result<HashMap<TypeId, Vec<MirProjection>>, FactQueryError> {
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

        moved_out.into_iter().map(|ty| Ok((ty, self.cleanup_parts(ty)?))).collect()
    }

    /// Whether a type declares whole-value lifecycle behavior: a finalizer or a destructor.
    fn has_whole_value_lifecycle(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<bool, FactQueryError> {
        let TypeData::Named { definition, .. } = self.semantic_value_store()?.type_data(ty) else {
            return Ok(false);
        };

        let surface = self.type_associated_surface_result_with_cancellation(*definition, cancellation)?;

        Ok(surface.value().lifecycle_members().iter().any(|member| {
            matches!(
                member.slot(),
                TypeAssociatedLifecycleSlot::Finalizer | TypeAssociatedLifecycleSlot::Destructor
            )
        }))
    }

    /// Whether the end of a value of a type does nothing at all, whatever the value holds.
    pub(super) fn is_plain_data(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.available_compiler_known_symbols();
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            if !may_need_cleanup(values, symbols, ty) {
                continue;
            }

            match values.type_data(ty) {
                TypeData::Tuple(_) | TypeData::Array { .. } | TypeData::Nullable(_) => {}
                TypeData::Named { .. } => match self.basic_content(ty)? {
                    // Such storage never ends what it holds.
                    Some((basic, _)) if basic.may_be_empty || !basic.ends_content => continue,
                    Some((basic, _)) if basic.location == ContentLocation::Inside => {}
                    Some(_) => return Ok(false),
                    None => {
                        if symbols.type_representation(values, ty).is_some()
                            || self.has_whole_value_lifecycle(ty, cancellation)?
                        {
                            return Ok(false);
                        }
                    }
                },
                _ => return Ok(false),
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.stored_types(ty, cancellation)?);
            }
        }

        Ok(true)
    }

    /// Returns what the declaration of a type's finalizer promises. A finalizer that never promises to be pure and
    /// total, and whose declaration says nothing about a `Result` it returns, has none here. `can_wait` says whether the
    /// body can wait for an async finalizer.
    pub(super) fn completable_finalizer(
        &self,
        ty: TypeId,
        can_wait: bool,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<Option<FinalizerPromise>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.available_compiler_known_symbols();

        let selected =
            self.selected_lifecycle_signature(ty, TypeAssociatedLifecycleSlot::Finalizer, known, cancellation)?;

        let Some((callable, signature)) = selected.value() else {
            return Ok(None);
        };

        let contract = self.declared_execution_contract(*callable, known, cancellation)?;

        let finalizer = LifecycleCallable::from_signature(values, symbols, *callable, signature)
            .map_err(FactQueryError::SemanticValueStore)?;

        let success = symbols
            .result_payloads(values, finalizer.result.completion_type())
            .and_then(|_| symbols.result_representation())
            .map(|result| result.success_variant());

        let completable = contract.domains.iter().any(|domain| {
            [ExecutionProperty::Pure, ExecutionProperty::Total]
                .iter()
                .all(|property| domain.properties.contains(property))
        });

        let can_succeed = success.is_some() && contract.domains.iter().any(|domain| !domain.postconditions.is_empty());

        if !completable && !can_succeed {
            return Ok(None);
        }

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a finalizer has a callable type");
        };

        let requires = callable
            .phase_behaviors()
            .invocation()
            .predicate_requirements()
            .iter()
            .filter_map(|predicate| predicate.condition())
            .collect();

        Ok(Some(FinalizerPromise {
            contract: Arc::new(contract),
            success,
            requires,
            waits: callable.execution() == CallableExecution::Asynchronous && !can_wait,
        }))
    }

    /// Whether a body can wait for an end, because it is async.
    pub(super) fn can_wait(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        Ok(match bound.result().value().root() {
            BoundUnitRoot::CallableBody { execution, .. } | BoundUnitRoot::AnonymousCallable { execution, .. } => {
                execution == CallableExecution::Asynchronous
            }
            _ => false,
        })
    }

    /// Returns the values that can't end where they do, each with whether its end only has to wait, in a synchronous
    /// body.
    pub(super) fn unfinished_end_causes(
        &self,
        key: &BoundUnitKey,
        scope: BodyScope<'_>,
        unfinished: Vec<UnfinishedEnd>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(UnfinishedEnd, bool)>, FactQueryError> {
        let can_wait = self.can_wait(key, cancellation)?;
        let premises = self.stated_type_conditions(key, scope.guards(), cancellation)?;

        unfinished
            .into_iter()
            .map(|end| {
                let waits =
                    end.waits || (!can_wait && self.can_end_on_success(end.part, &premises, true, cancellation)?);

                Ok((end, waits))
            })
            .collect()
    }

    /// Returns the results of the operations of a body that create an inactive future whose captured values all end
    /// without waiting. The future's type doesn't show what it captured, so only the body that creates it knows.
    pub(super) fn waitless_futures(
        &self,
        mir: &MirUnit,
        premises: &[(TypeCondition, TypeId)],
        cancellation: &CancellationToken,
    ) -> Result<Vec<MirValueId>, FactQueryError> {
        let mut waitless = Vec::new();

        for operation in mir.operations() {
            let MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) = operation.kind()
            else {
                continue;
            };

            if matches!(call.target(), MirCallTarget::Lifecycle { .. }) {
                continue;
            }

            let mut captured = call
                .arguments()
                .iter()
                .map(|argument| mir.operand_type(argument.value()).expect("a captured argument has a type"));

            if let Some(result) = operation.result()
                && captured.try_fold(true, |ends, ty| {
                    Ok::<_, FactQueryError>(ends && self.can_end_on_success(ty, premises, false, cancellation)?)
                })?
            {
                waitless.push(result);
            }
        }

        Ok(waitless)
    }

    /// Returns the paths to the parts of a value of `ty` that can't end on a successful exit, because their end can
    /// return an error that no code receives or has to wait although the body can't, given what the enclosing
    /// declarations state. An empty path stands for the value itself, when its own finalizer can't end there or it
    /// doesn't end by separate parts. The parts of a union are the payload members of each variant, and the part of a
    /// nullable is its contents. With `whole` false,
    /// the value's own finalizer step is complete and only its parts count.
    pub(super) fn unfinished_parts(
        &self,
        ty: TypeId,
        whole: bool,
        premises: &[(TypeCondition, TypeId)],
        can_wait: bool,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Vec<MirProjection>>, FactQueryError> {
        if whole && self.can_end_on_success(ty, premises, can_wait, cancellation)? {
            return Ok(Vec::new());
        }

        let separate = self.has_separate_parts(ty)?;

        if whole && (!separate || !self.finalizer_can_end_on_success(ty, can_wait, cancellation)?) {
            return Ok(vec![Vec::new()]);
        }

        let mut unfinished = Vec::new();

        for part in self.cleanup_parts(ty)? {
            for path in self.unfinished_parts(part.result_type(), true, premises, can_wait, cancellation)? {
                unfinished.push(std::iter::once(part.clone()).chain(path).collect());
            }
        }

        // A value whose end can fail although none of its parts can, such as one whose parts grow too deep to follow, is
        // unfinished as a whole.
        if (!separate && !unfinished.is_empty()) || (whole && unfinished.is_empty()) {
            return Ok(vec![Vec::new()]);
        }

        Ok(unfinished)
    }

    /// Whether a value of a type is a tuple, a nullable, a struct or a union whose members end as separate values. The
    /// members of a compiler-known struct may stand for more than their declaration shows.
    fn has_separate_parts(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.type_data(ty) {
            TypeData::Tuple(_) | TypeData::Nullable(_) => true,
            TypeData::Named { definition, .. } => {
                let representation =
                    self.declared_type_representation_with_cancellation(*definition, &self.state.cancellation)?;

                match representation.value().storage() {
                    DeclaredStorageShape::Union(_) => true,
                    DeclaredStorageShape::Structure(_) => {
                        self.available_compiler_known_symbols()
                            .type_representation(values, ty)
                            .is_none()
                            && self.basic_type(*definition).is_none()
                    }
                }
            }
            _ => false,
        })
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
pub(super) fn may_need_cleanup(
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
