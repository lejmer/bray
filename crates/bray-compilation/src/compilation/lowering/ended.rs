use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::LifecycleCallable;
use bray_checker::body::{BodyFacts, FinalizerPromise};
use bray_ir::{MirFieldReference, MirOperationKind, MirProjection, MirProjectionKind, MirUnit};
use bray_symbols::{
    DeclaredStorageShape, ExecutionProperty, SemanticValueStore, SymbolOrdinal, TypeAssociatedLifecycleSlot,
    TypeCondition, TypeData, TypeId,
};

use super::super::Compilation;
use super::elaboration::is_plain;
use crate::fact::{CancellationToken, FactQueryError};

/// The types of the values that end in a body.
pub(super) struct EndedTypes {
    /// The parts of those that end part by part.
    pub(super) parts: HashMap<TypeId, Vec<MirProjection>>,
    pub(super) owners: BTreeSet<TypeId>,
    /// What the finalizers promise that can have nothing to do.
    pub(super) finalizers: HashMap<TypeId, FinalizerPromise>,
}

impl Compilation {
    /// Returns what decides how the values that end in a body do so.
    pub(super) fn ended_types(
        &self,
        mir: &MirUnit,
        facts: &BodyFacts,
        cancellation: &CancellationToken,
    ) -> Result<EndedTypes, FactQueryError> {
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

        let mut parts = HashMap::new();

        for ty in moved_out {
            parts.insert(ty, self.cleanup_parts(ty)?);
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
            if let Some(finalizer) = self.completable_finalizer(*ty, cancellation)? {
                finalizers.insert(*ty, finalizer);
            }
        }

        Ok(EndedTypes { parts, owners, finalizers })
    }

    /// Returns what the declaration of a type's finalizer promises. A finalizer that never promises to be pure and
    /// total always runs, so it has none here.
    pub(super) fn completable_finalizer(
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

    /// Returns the paths to the parts of a value of `ty` whose end can return an error that no code receives, given
    /// what the enclosing declarations state. An empty path stands for the value itself, when its own finalizer can
    /// return an error or it doesn't end by separate parts. The parts of a union are the payload members of each variant.
    /// With `whole` false, the value's own finalizer step is complete and only its parts count.
    pub(super) fn unfinished_parts(
        &self,
        ty: TypeId,
        whole: bool,
        premises: &[(TypeCondition, TypeId)],
        cancellation: &CancellationToken,
    ) -> Result<Vec<Vec<MirProjection>>, FactQueryError> {
        if whole && !self.end_can_fail(ty, premises, cancellation)? {
            return Ok(Vec::new());
        }

        let separate = self.has_separate_parts(ty)?;

        if whole && (!separate || self.finalizer_can_fail(ty, cancellation)?) {
            return Ok(vec![Vec::new()]);
        }

        let mut unfinished = Vec::new();

        for part in self.cleanup_parts(ty)? {
            for path in self.unfinished_parts(part.result_type(), true, premises, cancellation)? {
                unfinished.push(std::iter::once(part.clone()).chain(path).collect());
            }
        }

        // The contents of a nullable are one with it. A value whose end can fail although none of its parts can, such as
        // one whose parts grow too deep to follow, is unfinished as a whole.
        if (!separate && !unfinished.is_empty()) || (whole && unfinished.is_empty()) {
            return Ok(vec![Vec::new()]);
        }

        Ok(unfinished)
    }

    /// Whether a value of a type is a tuple, a struct or a union whose members end as separate values. The members of a
    /// compiler-known struct may stand for more than their declaration shows.
    fn has_separate_parts(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.type_data(ty) {
            TypeData::Tuple(_) => true,
            TypeData::Named { definition, substitution } => {
                let representation =
                    self.declared_type_representation_with_cancellation(*definition, &self.state.cancellation)?;

                match representation.value().storage() {
                    DeclaredStorageShape::Union(_) => true,
                    DeclaredStorageShape::Structure(_) => {
                        self.available_compiler_known_symbols()
                            .type_representation(values, ty)
                            .is_none()
                            && self.memory_field(*definition, *substitution)?.is_none()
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
