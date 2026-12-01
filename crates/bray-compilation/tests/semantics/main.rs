//! Compiler behavior scenarios that drive semantic queries through the public compiler API.

#[path = "../support/fixtures.rs"]
mod test_support;

mod support;

mod array_generators;
mod array_repetition;
mod associated_constants;
mod asynchronous;
mod atomic_operations;
mod box_storage;
mod call_result_lowering;
mod callbacks;
mod cleanup;
mod cleanup_shapes;
mod complex_literals;
mod condition_refinements;
mod constant_patterns;
mod construction;
mod expression_typing;
mod generic_cleanup;
mod generic_recovery;
mod generic_selection;
mod indexing;
mod memory_operations;
mod nullable_and_union_patterns;
mod operators;
mod overloads;
mod pattern_conditions;
mod pattern_coverage;
mod pattern_lowering;
mod pattern_names;
mod raw_memory_refinements;
mod raw_pointer_storage;
mod real_power;
mod reborrowing;
mod recursive_dependencies;
mod replacement;
mod returned_assignments;
mod returned_values;
mod scalar_target;
mod sequence_and_nullable;
mod storage_flow;
mod storage_plans;
mod structural_patterns;
mod terminal_destructor;
mod trait_result_dependencies;
mod trait_selection;
mod trait_views;
