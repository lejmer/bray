use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_checker::flow::{KeptParts, SharedChanges};
use bray_ir::{MirOperationKind, MirProjection, MirProjectionKind, MirStorageKind, MirUnit};
use bray_symbols::{BorrowKind, DeclaredStorageShape, TypeData, TypeId};

use super::super::Compilation;
use super::super::basic_types::BasicType;
use super::borrow_types::BodyBorrowTypes;
use super::borrows::TypeContents;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

/// What stays in the values that a body lends out mutably: the immutable fields of the structs.
///
/// Such a field changes only together with the whole struct. Code that gets a mutable borrow of something inside the
/// struct, or of something that the struct leads to, leaves it as it is.
///
/// Behind a shared borrow, only atomic and guarded storage can change, so only the fields that hold it change.
#[derive(Default)]
pub(super) struct KeptFields {
    lent: HashMap<TypeId, LentValue>,
    shared: HashMap<TypeId, SharedChanges>,
}

struct LentValue {
    kept: KeptParts,
    /// Which values let the code that gets them replace the whole value.
    replacing: TypeContents,
}

impl KeptFields {
    /// Returns what stays in a value when code that gets a value of another type writes to it. `None` when that code may
    /// replace the whole value.
    pub(super) fn kept(&self, whole: TypeId, given: TypeId) -> Option<KeptParts> {
        self.lent
            .get(&whole)
            .filter(|lent| !lent.replacing.known(given))
            .map(|lent| lent.kept.clone())
    }

    /// Returns the paths to the parts of a struct that code can change through a shared borrow.
    pub(super) fn shared_changes(&self, whole: TypeId) -> Option<SharedChanges> {
        self.shared.get(&whole).map(Arc::clone)
    }
}

impl Compilation {
    /// Finds the fields that keep their values while a body writes through mutable borrows.
    pub(super) fn kept_fields(
        &self,
        mir: &MirUnit,
        types: &BodyBorrowTypes,
        cancellation: &CancellationToken,
    ) -> Result<KeptFields, FactQueryError> {
        let shared = self.shared_changes(types, cancellation)?;
        let mut lent = HashMap::new();

        let values = self.semantic_value_store()?;

        // The body gets some of the borrows from its caller.
        let inputs =
            mir.storages()
                .iter()
                .filter_map(|storage| match (storage.kind(), values.type_data(storage.ty())) {
                    (MirStorageKind::Parameter(_), TypeData::Borrow { kind: BorrowKind::Mutable, target }) => {
                        Some(*target)
                    }
                    _ => None,
                });

        let borrowed = mir.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::Borrow { kind: BorrowKind::Mutable, place } => Some(place.ty()),
            _ => None,
        });

        for ty in inputs.chain(borrowed) {
            if let Entry::Vacant(entry) = lent.entry(ty) {
                entry.insert(LentValue {
                    kept: self.immutable_fields(ty, cancellation)?,
                    replacing: TypeContents::whole(ty, types.unknown_takes_borrows),
                });
            }
        }

        if lent.is_empty() {
            return Ok(KeptFields { lent, shared });
        }

        let written_through = written_through(mir);

        for lent in lent.values_mut() {
            for ty in types.any.containing().chain(written_through.iter().copied()) {
                self.may_contain(ty, &mut lent.replacing)?;
            }
        }

        Ok(KeptFields { lent, shared })
    }

    /// Returns, for each struct that code can change through a shared borrow, the paths to the parts that hold atomic or
    /// guarded storage.
    fn shared_changes(
        &self,
        types: &BodyBorrowTypes,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<TypeId, SharedChanges>, FactQueryError> {
        let mut shared = TypeContents::shared_changes();
        let mut changes = HashMap::new();

        for ty in types.shared.containing().collect::<Vec<_>>() {
            let mut parts = Vec::new();

            if self.add_shared_changes(ty, &mut Vec::new(), &mut shared, &mut parts, cancellation)? {
                changes.insert(ty, parts.into());
            }
        }

        Ok(changes)
    }

    /// Adds the paths to the parts of a struct that hold atomic or guarded storage, below the path to the struct. Returns
    /// whether the type is such a struct, and not storage that changes whole.
    fn add_shared_changes(
        &self,
        ty: TypeId,
        path: &mut Vec<StorageProjection>,
        shared: &mut TypeContents,
        into: &mut Vec<Box<[StorageProjection]>>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        let TypeData::Named { definition, substitution } = *values.type_data(ty) else {
            return Ok(false);
        };

        // Atomic storage and the content of guarded storage are what change.
        if self
            .available_compiler_known_symbols()
            .type_representation(values, ty)
            .is_some()
            || self.basic_type(definition).is_some_and(BasicType::has_open_storage)
        {
            return Ok(false);
        }

        let declared = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        // A type with an error can hold itself, so its fields could lead on without end.
        if declared.value().is_recovered() {
            return Ok(false);
        }

        let DeclaredStorageShape::Structure(members) = declared.value().storage() else {
            return Ok(false);
        };

        for member in members.iter() {
            let Some(field) = member.field() else {
                continue;
            };

            let field_ty = self.resolve_codegen_type(member.ty(), substitution, cancellation)?;

            if self.may_contain(field_ty, shared)? {
                path.push(StorageProjection::ProductField(field));

                if !self.add_shared_changes(field_ty, path, shared, into, cancellation)? {
                    into.push(path.as_slice().into());
                }

                path.pop();
            }
        }

        Ok(true)
    }

    /// Returns the immutable fields of a struct, without those that lead to something that can change, or the whole
    /// struct when they are all of its fields. Another type has no such fields.
    fn immutable_fields(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<KeptParts, FactQueryError> {
        let nothing = KeptParts::Fields(Arc::default());

        let TypeData::Named { definition, substitution } = *self.semantic_value_store()?.type_data(ty) else {
            return Ok(nothing);
        };

        let declared = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let DeclaredStorageShape::Structure(members) = declared.value().storage() else {
            return Ok(nothing);
        };

        let context = self.binding_context(cancellation)?;
        let mut mutable = TypeContents::mutable_borrows();
        let mut fields = Vec::new();
        let mut all = true;

        for member in members.iter() {
            let Some(field) = member.field() else {
                continue;
            };

            let allows_mutation = context
                .struct_field(field)
                .map_err(binding_query_error)?
                .is_none_or(|field| field.allows_mutation());

            if !allows_mutation {
                let ty = self.resolve_codegen_type(member.ty(), substitution, cancellation)?;

                if !self.may_contain(ty, &mut mutable)? {
                    fields.push(StorageProjection::ProductField(field));

                    continue;
                }
            }

            all = false;
        }

        Ok(if all && !fields.is_empty() {
            KeptParts::Whole
        } else {
            KeptParts::Fields(fields.into())
        })
    }
}

/// Returns the types of the references and pointers that a body reaches places through.
fn written_through(mir: &MirUnit) -> BTreeSet<TypeId> {
    let mut types = BTreeSet::new();

    let mut visit = |_, projections: &[MirProjection], _| {
        types.extend(
            projections
                .iter()
                .filter(|projection| *projection.kind() == MirProjectionKind::Dereference)
                .map(MirProjection::source_type),
        );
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
