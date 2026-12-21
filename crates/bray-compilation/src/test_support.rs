// The integration test targets include the same public-API fixtures.
#[path = "../tests/support/fixtures.rs"]
mod fixtures;

mod compilations;
mod facts;
mod production;
mod queries;
mod runtime;
mod sources;

pub(crate) use compilations::{
    compilation_with_dependencies, compilation_with_product, compilation_with_sources_and_target_profile,
    compilation_with_target_profile, encoded_semantic_dependency, package_version, profile_context,
};
pub(crate) use facts::{FactEvaluationLog, FactTestGate};
pub(crate) use fixtures::{
    AWAIT_IN_SYNCHRONOUS_CALLABLE_SOURCE, CLEANUP_TAKEOVER_SOURCE, NULL_POINTER_SOURCE,
    assert_expression_representation, compilation, compilation_with_options, compilation_with_sources_and_options,
    compilation_with_sources_and_worker_budget, compilation_with_sources_product_and_worker_budget,
    compilation_with_target_operations, diagnostic_at_call, diagnostic_kinds, lowered_mir, only_call_selection,
    package_identity, pattern_compilation, source_callable_body_key, source_callable_body_key_from_symbols,
    source_constant_value, source_function, source_function_body_key, source_function_diagnostics,
    source_function_lowering, source_input, source_inputs, source_symbol_body_key,
    source_trait_callable_fulfillment_body_key, source_trait_callable_member_body_key,
    source_type_callable_member_body_key, valid_key,
};
pub(crate) use production::{
    FixtureCases, ProductionFixtureCache, production_fixture, production_native_link_inputs, production_source_inputs,
    production_standard_library_compilation, with_fixture_caller, with_fixture_callers,
};
pub(crate) use queries::{
    assert_boolean_constants, callable_body_key, declaration_diagnostics, diagnostic_source_fragments,
    executing_operations, reported_error_ends, source_function_parameter_type, source_module_function_body_key,
    source_named_trait_callable_fulfillment_body_key, symbol_graph,
};
pub(crate) use runtime::{
    RUNTIME_CHARACTER_SOURCE, RUNTIME_MEMORY_SOURCE, RUNTIME_TEXT_SOURCE, runtime_standard_library_dependency,
};
pub(crate) use sources::{
    FIELD_ORIGIN_ADDRESS_DECLARATIONS, INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE, MUTATED_ADDRESS_SOURCE_DECLARATIONS,
    PLATFORM_FLUSH_IMPLEMENTATION_SOURCE, SAME_THREAD_ASYNC_REQUIREMENT_SOURCE, TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE,
    finite_iterator_source,
};
