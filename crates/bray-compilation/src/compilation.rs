mod behavior;
mod binder;
mod boundary;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs to check callable results, so they cover the checker, lowering and cleanup together")
#[cfg(test)]
mod callable_results;
mod callable_signature;
mod checker;
mod codegen;
mod configuration;
mod constant;
mod contribution_gate;
mod declaration_body;
mod diagnostics;
mod directive;
mod emission;
mod execution_guarantees;
mod export;
mod foreign;
mod generic_constraint;
mod implementation;
mod imported;
mod trusted_contracts;
pub use imported::diagnostic_native_artifact_cause;
mod basic_types;
mod input;
mod iteration;
mod lifecycle;
mod linking;
mod load;
mod lowering;
mod operation;
mod overlap;
mod overload;
mod pattern;
mod product;
mod representation;
mod semantic_error;
mod snapshot;
mod source_graph;
mod source_module;
mod source_output;
mod standard_library;
mod state;
mod stated_conditions;
mod static_conditions;
mod substitution;
mod symbol_surface;
mod template;
mod testing;
mod tooling;
mod trait_predicate;
mod trait_refinement;
mod trusted_operations;
mod type_conditions;
mod type_cycles;
mod type_parts;
mod type_representation;
mod type_requirements;
mod type_surface;
mod unit;

pub use codegen::CodegenPreparationError;
pub use configuration::BuildConfiguration;
pub use emission::{EmissionCodegenError, EmissionCodegenErrorKind};
pub use export::{
    PackageInterfaceExportError, PackageInterfaceInvalidCompilationCause, PackageInterfaceRequestMismatch,
};
pub use foreign::ForeignQueryError;
pub(crate) use foreign::{
    ForeignDataKind, ForeignIntegerWidth, ForeignQueryContext, ForeignQueryFailure, ForeignSourceRole, ForeignTypeKind,
};
pub use linking::LinkedProductEmissionError;
pub use load::CompilationLoadError;
pub(crate) use product::emission::diagnostics::diagnostic_evaluation_failure;
pub use product::emission::{ProductEmissionError, ProductEmissionErrorKind, ProductEmissionInputs};
pub(crate) use product::{
    NativeDemand, NativeDemandReason, ProductDataKind, ProductQueryContext, ProductQueryFailure,
    ProductTestCatalogFailureKind, ProductValueKind,
};
pub use product::{NativeProductPlan, NativeProductPlanningError, ProductQueryError};
pub use semantic_error::SemanticQueryError;
pub use source_graph::ProductSourceGraph;
pub use state::Compilation;
pub use testing::TestDiscovery;
pub use tooling::{CompletionCandidate, CompletionPosition, IdentifierMeaning, SemanticAvailability};
pub use unit::{ExpressionTypesView, LiteralValuesView, SemanticSelectionsView};

pub(crate) use semantic_error::{
    SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation, SemanticSymbolCategory,
};
