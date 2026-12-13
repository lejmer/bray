use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperationKind, MirProjection, MirProjectionKind, MirUnit};
use bray_symbols::{BorrowKind, DeclaredStorageShape, TypeData, TypeId};

use super::super::Compilation;
use super::borrows::{BodyBorrowTypes, TypeContents};
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

/// The immutable fields of the structs that a body lends out mutably.
///
/// Such a field changes only together with the whole struct. Code that gets a mutable borrow of something inside the
/// struct, or of something that the struct leads to, leaves it as it is.
#[derive(Default)]
pub(super) struct KeptFields {
    structs: HashMap<TypeId, LentStruct>,
}

struct LentStruct {
    fields: Arc<[StorageProjection]>,
    /// Which values let the code that gets them replace the whole struct.
    replacing: TypeContents,
}

impl KeptFields {
    /// Returns the fields of a struct that stay when code that gets a value of another type writes to the struct.
    pub(super) fn kept(&self, whole: TypeId, given: TypeId) -> Option<Arc<[StorageProjection]>> {
        self.structs
            .get(&whole)
            .filter(|lent| !lent.replacing.known(given))
            .map(|lent| Arc::clone(&lent.fields))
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
        let mut structs = HashMap::new();

        for operation in mir.operations() {
            if let MirOperationKind::Borrow { kind: BorrowKind::Mutable, place } = operation.kind()
                && !structs.contains_key(&place.ty())
            {
                let fields = self.immutable_fields(place.ty(), cancellation)?;

                structs.insert(
                    place.ty(),
                    LentStruct {
                        fields: fields.into(),
                        replacing: TypeContents::whole(place.ty(), types.unknown_takes_borrows),
                    },
                );
            }
        }

        structs.retain(|_, lent| !lent.fields.is_empty());

        if structs.is_empty() {
            return Ok(KeptFields::default());
        }

        let written_through = written_through(mir);

        for lent in structs.values_mut() {
            for ty in types.any.containing().chain(written_through.iter().copied()) {
                self.may_contain(ty, &mut lent.replacing)?;
            }
        }

        Ok(KeptFields { structs })
    }

    /// Returns the immutable fields of a struct, without those that lead to something that can change.
    fn immutable_fields(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<StorageProjection>, FactQueryError> {
        let TypeData::Named { definition, substitution } = *self.semantic_value_store()?.type_data(ty) else {
            return Ok(Vec::new());
        };

        let declared = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let DeclaredStorageShape::Structure(members) = declared.value().storage() else {
            return Ok(Vec::new());
        };

        let context = self.binding_context(cancellation)?;
        let mut mutable = TypeContents::mutable_borrows();
        let mut fields = Vec::new();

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
                }
            }
        }

        Ok(fields)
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
