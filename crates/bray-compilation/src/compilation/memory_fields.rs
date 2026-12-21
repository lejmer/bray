//! The compiler-known memory field types. Their fields say nothing about who owns the memory or who can reach the
//! content, so type conditions and stored borrows treat them by what they are.

use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_symbols::{GenericArgument, GenericSubstitutionId, NamedTypeSymbolId, StructSymbolId, TypeId};

use super::Compilation;
use crate::fact::FactQueryError;

/// A compiler-known memory field type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MemoryField {
    /// Memory that the value owns alone.
    OwnedPointer,
    /// Memory that several threads can access, which the value doesn't own.
    SharedPointer,
    /// Memory that the value owns while other values can still reach it.
    SharedOwner,
    /// Storage inside the value that can change behind a shared borrow.
    Guarded,
}

impl Compilation {
    /// Returns which memory field type a named type is.
    pub(super) fn memory_field_kind(&self, definition: NamedTypeSymbolId) -> Option<MemoryField> {
        let NamedTypeSymbolId::Struct(definition) = definition else {
            return None;
        };

        let available = self.available_compiler_known_symbols();

        [
            (MemoryField::OwnedPointer, "OwnedPointer"),
            (MemoryField::SharedPointer, "SharedPointer"),
            (MemoryField::SharedOwner, "SharedOwner"),
            (MemoryField::Guarded, "Guarded"),
        ]
        .into_iter()
        .find_map(|(field, name)| {
            let key = CompilerKnownDeclarationKey::try_new(name).expect("a memory field type has a catalog key");

            (available.declaration_symbol::<StructSymbolId>(&key) == Some(definition)).then_some(field)
        })
    }

    /// Returns which memory field type an application of a named type is, with the type of its content.
    pub(super) fn memory_field(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<Option<(MemoryField, TypeId)>, FactQueryError> {
        let Some(field) = self.memory_field_kind(definition) else {
            return Ok(None);
        };

        let content = self
            .semantic_value_store()?
            .generic_substitution_data(substitution)
            .bindings()
            .iter()
            .find_map(|binding| match binding.argument() {
                GenericArgument::Type(ty) => Some(ty),
                GenericArgument::Constant(_) => None,
            })
            .expect("a memory field type has a content type");

        Ok(Some((field, content)))
    }
}
