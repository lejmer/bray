use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_checker::body::{KeptParts, SharedChanges};
use bray_ir::{MirOperationKind, MirProjection, MirProjectionKind, MirUnit};
use bray_symbols::{BorrowKind, DeclaredStorageShape, TypeData, TypeId};

use super::super::Compilation;
use super::super::memory_fields::MemoryField;
use super::borrows::{BodyBorrowTypes, TypeContents};
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

/// The immutable fields of the structs that a body lends out mutably.
///
/// Such a field changes only together with the whole struct. Code that gets a mutable borrow of something inside the
/// struct, or of something that the struct leads to, leaves it as it is.
///
/// Behind a shared borrow, only atomic and guarded storage can change, so only the fields that hold it change.
#[derive(Default)]
pub(super) struct KeptFields {
    structs: HashMap<TypeId, LentStruct>,
    shared: HashMap<TypeId, SharedChanges>,
}

struct LentStruct {
    kept: KeptParts,
    /// Which values let the code that gets them replace the whole struct.
    replacing: TypeContents,
}

impl KeptFields {
    /// Returns what stays in a struct when code that gets a value of another type writes to the struct.
    pub(super) fn kept(&self, whole: TypeId, given: TypeId) -> Option<KeptParts> {
        self.structs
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
        let mut structs = HashMap::new();
        let mut seen = BTreeSet::new();

        for operation in mir.operations() {
            if let MirOperationKind::Borrow { kind: BorrowKind::Mutable, place } = operation.kind()
                && seen.insert(place.ty())
                && let Some(kept) = self.immutable_fields(place.ty(), cancellation)?
            {
                structs.insert(
                    place.ty(),
                    LentStruct {
                        kept,
                        replacing: TypeContents::whole(place.ty(), types.unknown_takes_borrows),
                    },
                );
            }
        }

        if structs.is_empty() {
            return Ok(KeptFields { structs, shared });
        }

        let written_through = written_through(mir);

        for lent in structs.values_mut() {
            for ty in types.any.containing().chain(written_through.iter().copied()) {
                self.may_contain(ty, &mut lent.replacing)?;
            }
        }

        Ok(KeptFields { structs, shared })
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
            || matches!(self.memory_field(definition, substitution)?, Some((MemoryField::Guarded, _)))
        {
            return Ok(false);
        }

        let declared = self.declared_type_representation_with_cancellation(definition, cancellation)?;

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
    /// struct when they are all of its fields. `None` when there are none.
    fn immutable_fields(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<KeptParts>, FactQueryError> {
        let TypeData::Named { definition, substitution } = *self.semantic_value_store()?.type_data(ty) else {
            return Ok(None);
        };

        let declared = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let DeclaredStorageShape::Structure(members) = declared.value().storage() else {
            return Ok(None);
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

        Ok(match (fields.is_empty(), all) {
            (true, _) => None,
            (false, true) => Some(KeptParts::Whole),
            (false, false) => Some(KeptParts::Fields(fields.into())),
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
