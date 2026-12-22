//! Compiler behavior scenarios that drive semantic queries through the public compiler API.

/// Includes a repository file named by its path from the repository root.
macro_rules! repository_text {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path))
    };
}

#[path = "../support/fixtures.rs"]
mod test_support;

mod separate_elements;
mod support;

mod access_authority;
mod array_generators;
mod array_repetition;
mod associated_constants;
mod asynchronous;
mod atomic_operations;
mod borrows_entries;
mod box_storage;
mod call_requirements;
mod call_result_lowering;
mod callable_value_clauses;
mod callbacks;
mod changed_elements;
mod circular_borrows;
mod cleanup;
mod comparison;
mod complex_literals;
mod condition_refinements;
mod confined_execution;
mod const_bodies;
mod const_changes;
mod constant_evaluation;
mod constant_patterns;
mod constants_in_functions;
mod construction;
mod contextual_self;
mod contract_assertions;
mod contract_conditions;
mod default_borrows;
mod element_conditions;
mod element_contracts;
mod execution_promises;
mod expression_typing;
mod field_borrows;
mod finite_iteration;
mod generic_cleanup;
mod generic_constants;
mod generic_recovery;
mod generic_selection;
mod growing_types;
mod guarded_clauses;
mod immutable_fields;
mod indexing;
mod isolated_postconditions;
mod iterator_elements;
mod kept_across_await;
mod lent_borrows;
mod loop_results;
mod memory_operations;
mod mismatched_types;
mod nullable_and_union_patterns;
mod old_values;
mod operators;
mod overloads;
mod packed_borrows;
mod pattern_conditions;
mod pattern_coverage;
mod pattern_lowering;
mod pattern_names;
mod postconditions;
mod proof_constants;
mod raw_memory_refinements;
mod raw_moves;
mod raw_places;
mod raw_pointer_storage;
mod raw_pointers;
mod real_power;
mod reborrowing;
mod recursion;
mod recursive_dependencies;
mod reference_bindings;
mod replacement;
mod returned_assignments;
mod returned_values;
mod scalar_target;
mod scope_ends;
mod sequence_and_nullable;
mod sequence_iteration;
mod stated_types;
mod static_types;
mod storage_flow;
mod storage_plans;
mod structural_patterns;
mod target_paths;
mod terminal_destructor;
mod text_literals;
mod total_function_values;
mod trait_refinements;
mod trait_requirements;
mod trait_result_dependencies;
mod trait_selection;
mod trait_views;
mod trust_boundaries;
mod trusted_calls;
mod trusted_capabilities;
mod trusted_conditions;
mod trusted_witnesses;
mod type_conditions;
mod type_cycles;
mod type_members;
mod type_requirements;
mod unfinished_values;
mod write_sets;
mod written_types;
