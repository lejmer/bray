//! What the basic types of the language contain. Their fields don't say it, so this table does, and every rule asks for
//! these properties instead of naming a type.

use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_symbols::{GenericSubstitutionId, NamedTypeSymbolId, StructSymbolId, TypeData, TypeId};

use super::Compilation;
use crate::fact::FactQueryError;

/// How a basic type contains a value of its type argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct BasicType {
    pub(super) location: ContentLocation,
    /// Whether the value ends what it contains.
    pub(super) ends_content: bool,
    /// Whether others can reach the content at the same time.
    pub(super) shares_content: bool,
    /// Whether the content can change behind a shared borrow.
    pub(super) is_open: bool,
    /// Whether only the contracts around the value say when it holds content.
    pub(super) may_be_empty: bool,
    /// Whether the content is always plain data, so that nobody can put a borrow into it.
    is_plain: bool,
}

/// Where the content of a basic type lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ContentLocation {
    /// In the value itself.
    Inside,
    /// In memory whose address the value holds in a field.
    Addressed,
    /// In storage that no field leads to.
    Hidden,
}

/// Memory that the value owns alone, which every other basic type differs from.
const OWNED: BasicType = BasicType {
    location: ContentLocation::Addressed,
    ends_content: true,
    shares_content: false,
    is_open: false,
    may_be_empty: false,
    is_plain: false,
};

const INSIDE: BasicType = BasicType { location: ContentLocation::Inside, ..OWNED };

/// The basic types by their catalog keys.
const BASIC_TYPES: [(&str, BasicType); 7] = [
    ("OwnedPointer", OWNED),
    (
        "SharedPointer",
        BasicType { ends_content: false, shares_content: true, ..OWNED },
    ),
    ("SharedOwner", BasicType { shares_content: true, ..OWNED }),
    ("Guarded", BasicType { is_open: true, ..INSIDE }),
    ("Atomic", BasicType { is_open: true, is_plain: true, ..INSIDE }),
    ("Uninit", BasicType { may_be_empty: true, ..INSIDE }),
    // The run of a task stores the result, which the task then owns.
    (
        "Task",
        BasicType {
            location: ContentLocation::Hidden,
            shares_content: true,
            is_open: true,
            ..OWNED
        },
    ),
];

impl BasicType {
    /// Whether the value holds the address of memory that it owns.
    pub(super) fn owns_address(self) -> bool {
        self.location == ContentLocation::Addressed && self.ends_content
    }

    /// Whether the value holds the address of memory that belongs to something else.
    pub(super) fn shares_address(self) -> bool {
        self.location == ContentLocation::Addressed && !self.ends_content
    }

    /// Whether storage in the value itself can change behind a shared borrow.
    pub(super) fn has_open_storage(self) -> bool {
        self.location == ContentLocation::Inside && self.is_open
    }

    /// Whether others can put a borrow into storage in the value itself through a shared borrow.
    pub(super) fn takes_borrows(self) -> bool {
        self.has_open_storage() && !self.is_plain
    }
}

impl Compilation {
    /// Returns what a named type is in the table of basic types.
    pub(super) fn basic_type(&self, definition: NamedTypeSymbolId) -> Option<BasicType> {
        let NamedTypeSymbolId::Struct(definition) = definition else {
            return None;
        };

        let available = self.available_compiler_known_symbols();

        BASIC_TYPES.into_iter().find_map(|(name, ty)| {
            let key = CompilerKnownDeclarationKey::try_new(name).expect("a basic type has a catalog key");

            (available.declaration_symbol::<StructSymbolId>(&key) == Some(definition)).then_some(ty)
        })
    }

    /// Returns what a type is in the table of basic types, with the type of its content.
    pub(super) fn basic_content(&self, ty: TypeId) -> Result<Option<(BasicType, TypeId)>, FactQueryError> {
        match self.semantic_value_store()?.type_data(ty) {
            TypeData::Named { definition, substitution } => self.basic_content_of(*definition, *substitution),
            _ => Ok(None),
        }
    }

    /// Returns what an application of a named type is in the table of basic types, with the type of its content.
    pub(super) fn basic_content_of(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<Option<(BasicType, TypeId)>, FactQueryError> {
        let Some(ty) = self.basic_type(definition) else {
            return Ok(None);
        };

        let content = self
            .type_arguments(substitution)?
            .first()
            .copied()
            .expect("a basic type has a content type");

        Ok(Some((ty, content)))
    }
}
