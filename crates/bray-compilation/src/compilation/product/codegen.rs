mod content_identity;
mod demand;
mod direct_completion;
mod error;
mod host;
mod implementation;
mod inlining;
mod link;
mod native;
pub(in crate::compilation) use native::NativeLibraries;
mod plan;
mod preparation;
mod reachability;
pub(in crate::compilation) mod reuse;
mod roots;
#[cfg(test)]
pub(in crate::compilation::product) mod test_support;

pub(in crate::compilation::product) use content_identity::mir_content_identity;
pub(crate) use demand::{ConcreteCodegenDemand, ConcreteCodegenRoot, NativeDemand, NativeDemandReason};
pub use error::NativeProductPlanningError;
pub(in crate::compilation) use error::{
    codegen_backend_failure_kind, codegen_preparation_failure_kind, native_product_preparation_diagnostic,
};
pub use plan::NativeProductPlan;
pub(in crate::compilation) use reuse::native_producer_identity;
