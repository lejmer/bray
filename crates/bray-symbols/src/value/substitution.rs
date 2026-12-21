mod apply;
mod context;
mod data;
mod value;

pub(in crate::value) use context::Substitution;
pub use data::{
    GenericArgument, GenericArgumentKind, GenericBinding, GenericOwnerId, GenericSubstitutionData,
    GenericSubstitutionShapeError,
};
