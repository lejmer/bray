use std::collections::{BTreeSet, HashSet};

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::CleanupReceiver;
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_ir::{MirOperand, MirOperationKind, MirProjection, MirStorageKind, MirUnit};
use bray_symbols::{PredicateDefinitionSymbolId, PredicateSymbolId, SymbolKind, TypeData, TypeId};

use super::super::Compilation;
use super::super::memory_fields::MemoryField;
use crate::fact::FactQueryError;

impl Compilation {
    /// Returns the value that a finalizer or a destructor ends: the receiver, which a destructor consumes.
    pub(super) fn cleanup_receiver(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
    ) -> Result<Option<CleanupReceiver>, FactQueryError> {
        if !is_cleanup_body(key) {
            return Ok(None);
        }

        // A destructor whose body ends its receiver by parts keeps the receiver where its cleanup continues. A body that
        // never names its receiver has no storage for it, and then no parts of it either.
        let storage = match mir.cleanup_continuation() {
            Some(continuation) => Some(continuation.receiver()),
            None => mir
                .storages_with_ids()
                .find(|(_, data)| {
                    matches!(data.kind(), MirStorageKind::Parameter(0) | MirStorageKind::BorrowedParameter(0))
                })
                .map(|(storage, _)| storage),
        };

        let Some(storage) = storage else {
            return Ok(None);
        };

        Ok(Some(CleanupReceiver {
            storage,
            part_of: self.compiler_known_predicate("PartOf"),
            memory_owners: self.memory_owners(mir)?,
        }))
    }

    /// Returns a trusted predicate that the compiler knows, when the package can use it.
    pub(super) fn compiler_known_predicate(&self, key: &str) -> Option<PredicateDefinitionSymbolId> {
        self.available_compiler_known_symbols()
            .declaration_symbol::<PredicateSymbolId>(&CompilerKnownDeclarationKey::try_new(key).expect("a key"))
            .map(Into::into)
    }

    /// Returns the memory field types that own the memory they point to, of those that the pointers which a body copies
    /// or reads through reach through.
    fn memory_owners(&self, mir: &MirUnit) -> Result<HashSet<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut reached = BTreeSet::new();

        for (_, operation) in mir.operations_with_ids() {
            let read = match operation.kind() {
                MirOperationKind::Store {
                    value: MirOperand::Copy(place) | MirOperand::Move(place),
                    ..
                } => Some(place),
                MirOperationKind::Memory(memory) => match memory.operands().first() {
                    Some(MirOperand::Copy(place) | MirOperand::Move(place)) => Some(place),
                    _ => None,
                },
                _ => None,
            };

            reached.extend(
                read.into_iter()
                    .flat_map(|place| place.projections().iter().map(MirProjection::source_type)),
            );
        }

        let mut owners = HashSet::new();

        for ty in reached {
            let TypeData::Named { definition, substitution } = values.type_data(ty) else {
                continue;
            };

            if let Some((MemoryField::OwnedPointer | MemoryField::SharedOwner, _)) =
                self.memory_field(*definition, *substitution)?
            {
                owners.insert(ty);
            }
        }

        Ok(owners)
    }
}

/// Whether a unit is the body of a finalizer or a destructor.
pub(super) fn is_cleanup_body(key: &BoundUnitKey) -> bool {
    key.kind() == BoundUnitKind::CallableBody
        && matches!(key.declared_owner().kind(), SymbolKind::Destructor | SymbolKind::Finalizer)
}
