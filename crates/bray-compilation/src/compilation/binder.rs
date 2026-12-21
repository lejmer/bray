mod context;
mod error;
mod symbol;
mod value_type;
mod value_type_surface;

pub(super) use context::CompilationBindingContext;
pub(in crate::compilation) use error::{
    BindingQueryResult, binding_error, binding_query_error, callable_signature_binding_error,
    semantic_contract_binding_error, symbol_query_contract_binding_error,
};
pub(in crate::compilation) use symbol::{
    ClauseInputs, CompilationSymbolSemantics, ContractClauseEntries, bind_clause_unit,
    bind_declared_execution_requirements, bind_module_part_directives_for_selection, callable_clause_conditions,
    callable_postcondition_sources, callable_requirement_source, clause_header, clauses_in_force,
    compiler_known_type_requirements, contract_entry_predicate, contract_target_inputs, default_dependency_contract,
    extend_dependency_contract_with_statics, generic_parameter_ids, guarded_access_paths,
    has_visible_generic_parameters, imported_call_facts, imported_declaration_template,
    imported_declaration_template_at, imported_implementation, imported_target_dependencies,
    imported_type_requirements, own_entry_count, present_result_guards, static_dependencies_from_contract,
    static_group_predicate_clauses, static_guard_groups, symbol_ancestry, trusted_capability_use_errors, type_binder,
    type_scope, using_path_candidates, visible_generic_parameters, with_declaration_root,
};
pub(in crate::compilation) use value_type::bind_declared_value_type_templates;
