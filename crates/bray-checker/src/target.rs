pub(crate) mod control;
mod validity;

pub(crate) use validity::check_target_validity;
pub use validity::{
    TargetAbiValue, TargetAggregateAbi, TargetCallableAbiRequirement, TargetLayoutRequirement, TargetLayoutUse,
    TargetValidity, TargetValidityContext, TargetValidityRequest, TargetValidityRequirement,
};
