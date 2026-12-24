mod binding;
mod cache;
mod clause_path;
mod completion;
mod compute;
mod constant;
mod contract;
mod declaration_body;
mod directive;
mod environment;
mod imported;
mod initializer;
mod module_surface;
mod static_storage;
pub(in crate::compilation) use module_surface::using_path_candidates;
mod surface;
pub(in crate::compilation) use clause_path::ClauseInputs;
pub(in crate::compilation) use compute::guarded_access_clauses;
pub(in crate::compilation) use surface::with_declaration_root;
mod template;

#[cfg(test)]
mod test_support;

pub(in crate::compilation) use binding::binder_error;
pub(in crate::compilation) use cache::CompilationSymbolSemantics;
pub(in crate::compilation) use contract::{
    ContractOwner, PermittedCapabilities, bind_declared_clause_unit, bind_declared_execution_requirements,
    compiler_known_type_requirements, contract_entry_predicate, contract_target_inputs, enclosing_static_guards,
    implied_constraints, is_guarded_postcondition, own_entry_count, present_result_guards,
    states_guarded_postcondition, static_group_predicate_clauses, static_groups, static_guard_groups,
    trusted_capability_use_errors,
};
pub(in crate::compilation) use declaration_body::{
    ContractClauseEntries, bind_clause_unit, callable_clause_conditions, callable_postcondition_sources,
    callable_requirement_source, checked_callable_type_contracts, clause_header, clauses_in_force,
    isolation_postcondition_sources, type_group_clauses,
};
pub(in crate::compilation) use directive::bind_module_part_directives_for_selection;
pub(in crate::compilation) use environment::{
    generic_parameter_ids, has_visible_generic_parameters, symbol_ancestry, type_binder, type_scope,
    visible_generic_const_parameters, visible_generic_parameters,
};
pub(in crate::compilation) use imported::{
    imported_call_facts, imported_declaration_template, imported_declaration_template_at, imported_generic_needs,
    imported_implementation, imported_target_inputs, imported_type_requirements, target_mismatch,
};
