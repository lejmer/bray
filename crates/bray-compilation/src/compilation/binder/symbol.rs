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
mod result_dependencies;
pub(in crate::compilation) use result_dependencies::{
    BodyAnalysis, anonymous_result_dependencies, default_result_dependencies, expression_result_dependencies,
    source_body_semantics, static_result_dependencies,
};
mod static_storage;
pub(in crate::compilation) use module_surface::using_path_candidates;
pub(in crate::compilation) use static_storage::static_dependencies_from_contract;
mod surface;
pub(in crate::compilation) use surface::with_declaration_root;
mod template;

#[cfg(test)]
mod test_support;

pub(in crate::compilation) use binding::binder_error;
pub(in crate::compilation) use cache::CompilationSymbolSemantics;
pub(in crate::compilation) use contract::{
    bind_declared_execution_requirements, bind_declared_trusted_capabilities, compiler_known_type_requirements,
    contract_entry_predicate, contract_target_inputs, own_entry_count,
};
pub(in crate::compilation) use declaration_body::{
    ContractClauseEntries, bind_clause_unit, callable_clause_conditions, callable_clause_header,
    callable_postcondition_sources, callable_requirement_source, checked_callable_type_contracts,
    checked_source_expression, clause_header, clauses_in_force, extend_dependency_contract_with_statics,
    static_dependency_root,
};
pub(in crate::compilation) use directive::bind_module_part_directives_for_selection;
pub(in crate::compilation) use environment::{
    generic_parameter_ids, has_visible_generic_parameters, symbol_ancestry, type_binder, type_scope,
    visible_generic_const_parameters, visible_generic_parameters,
};
pub(in crate::compilation) use imported::{
    imported_call_facts, imported_declaration_template, imported_declaration_template_at, imported_implementation,
    imported_target_dependencies, imported_type_requirements,
};
