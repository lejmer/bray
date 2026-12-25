mod apply;
mod context;
mod data;
mod value;

pub(in crate::value) use context::Substitution;
pub use data::{
    ConstraintChoice, ConstraintReference, GenericArgument, GenericArgumentKind, GenericBinding, GenericOwnerId,
    GenericSubstitutionData, GenericSubstitutionShapeError, InferredChoices, SatisfiedConstraint,
};
