mod codegen;
mod dependency;
pub(in crate::compilation) mod emission;
mod entry;
mod error;
mod lifecycle;
mod query;
mod realization;
mod specialization;
mod structural_order;
mod visibility;

pub(in crate::compilation) use codegen::NativeLibraries;
pub(crate) use codegen::{NativeDemand, NativeDemandReason};
pub use codegen::{NativeProductPlan, NativeProductPlanningError};
pub(in crate::compilation) use codegen::{
    codegen_backend_failure_kind, codegen_preparation_failure_kind, mir_content_identity, native_producer_identity,
    native_product_preparation_diagnostic,
};
pub use error::ProductQueryError;
pub(crate) use error::{
    ProductDataKind, ProductQueryContext, ProductQueryFailure, ProductSynchronizationComponent,
    ProductTestCatalogFailureKind, ProductValueKind,
};
pub(in crate::compilation) use lifecycle::CodegenLifecycleNeeds;
#[cfg(test)]
pub(in crate::compilation) use realization::{composed_lifecycle, generated_frame_symbol_name, generated_symbol_name};
pub(in crate::compilation) use specialization::identity::encoding::{
    StructuralValueEncoder, structural_dependency_order, structural_type_identity,
};
