//! Shared test infrastructure for Bray compiler tests.
//!
//! MIR construction authority stays with `bray-mir-construction`, so this crate does not reexport
//! it and a crate without that dependency cannot name it here.
//!
//! ```compile_fail
//! // Fails to compile while the capability stays unreachable through this crate.
//! use bray_testing::MirConstructionCapability;
//! ```

#![forbid(unsafe_code)]

#[cfg(feature = "bound-unit")]
mod bound_unit;
mod command_help;
mod diagnostic;
#[cfg(feature = "mir-unit")]
mod mir_unit;
mod panic;
#[cfg(feature = "runtime-artifact")]
mod runtime_artifact;
mod source;
mod syntax;
mod temporary;

#[cfg(feature = "bound-unit")]
pub use bound_unit::{
    test_bound_unit, test_bound_unit_with_declaration, test_constant_template_unit,
    test_runtime_default_unit,
};
pub use command_help::assert_complete_command_help;
pub use diagnostic::{
    assert_diagnostic_free, assert_error_free, assert_goal_state_diagnostic,
    assert_goal_state_diagnostic_kind,
    assert_goal_state_diagnostic_outcome, assert_goal_state_diagnostics,
    diagnostic_at, diagnostics_of_kind, single_diagnostic,
};
#[cfg(feature = "mir-unit")]
pub use mir_unit::{
    test_async_executable_host_contract, test_async_executable_host_contract_for,
    test_async_executable_host_contract_for_frame, test_executable_host_contract,
    test_executable_host_contract_for, test_executable_host_contract_with_result,
    nullable_presence_branch, test_mir_content_identity, test_mir_target, test_mir_type,
    test_mir_unit,
    test_mir_unit_for_target, test_mir_unit_with_declaration,
    test_mir_unit_with_declaration_for_target,
};
pub use panic::panic_payload_text;
#[cfg(feature = "runtime-artifact")]
pub use runtime_artifact::test_runtime_native_index;
pub use source::{
    test_source_at, test_source_inputs, test_source_snapshot, test_source_store,
    try_test_source_store,
};
pub use syntax::{
    EXECUTION_GUARANTEES_SOURCE, assert_single_final_eof, assert_tokens_cover_source_text,
    first_syntax_descendant, syntax_descendants,
};
pub use temporary::{TemporaryFile, temporary_directory};
