mod check;
mod directive;
mod growth;
mod model;
mod representation;
mod stored;

pub use check::check_declared_type_representation;
pub use model::{
    DeclaredStorageMember, DeclaredTypeDefinition, DeclaredUnionVariant, RepresentationIntegerType, StoredParts,
    TypeRepresentationContext,
};
pub(crate) use stored::is_unsized;
pub use stored::{invalid_stored_type_diagnostic, stored_type_problem};
