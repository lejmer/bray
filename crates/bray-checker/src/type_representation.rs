mod check;
mod directive;
mod growth;
mod model;
mod representation;

pub use check::check_declared_type_representation;
pub use model::{
    DeclaredStorageMember, DeclaredStorageMemberIdentity, DeclaredTypeDefinition, DeclaredUnionVariant,
    RepresentationIntegerType, StoredParts, TypeRepresentationContext,
};
