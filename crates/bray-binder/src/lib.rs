//! Name binding and semantic reference resolution.

#![forbid(unsafe_code)]

mod binder;
mod binding;
mod entry;
mod lookup;
mod publication;
mod query;
mod result;
mod surface;
mod unit;

pub use binder::BinderDependency;
pub use binding::{
    AccessPathClauses, BindingError, CallableTypeQualifiers, ClauseBound, ClauseName, ClausePath, ClauseRoot,
    ClauseStep, TypeExpressionBinder, TypeExpressionImports, TypeExpressionScope, TypeParameterBinding,
    bind_access_path_clauses, bind_callable_abi, bind_callable_type_directives, bind_directive_template,
    bind_expression_candidates, bind_expression_candidates_with_syntax, bind_member_callable_template,
    bind_trait_predicate_template, callable_execution_properties, cyclic_type_definition_diagnostic,
    generic_argument_count_diagnostic, is_isolation, is_vouched_isolation, malformed_directive_argument_diagnostic,
    qualified_union_variant,
};
pub use entry::{
    BoundUnitBindingError, bind_anonymous_callable, bind_callable_body, bind_callable_type_clause,
    bind_constant_template, bind_constraint, bind_contract_clause, bind_embedded_constant,
    bind_predicate_clause_expressions, bind_predicate_definition, bind_runtime_default, bind_target_gate,
};
pub use lookup::{
    BoundImplementationUsing, ImportedPathRoot, NameAccess, NamedPath, access_path_tokens, bind_implementation_using,
    bind_named_trait_implementation_path, bind_owner_static, bind_owner_surface_path,
    bind_surface_path_with_member_lookup, can_access_symbol, check_member_access, member_name_candidates,
    module_path_candidates, using_covers_path, using_scope_contains,
};
pub use query::{
    BindingQueryContext, BindingQueryError, BindingQueryResult, BindingSymbolQueryEvaluator, InherentTypeMemberLookup,
    SymbolQueryErrorProvider, SymbolQueryProvider,
};
pub use result::BoundUnitComputation;
pub use surface::{BoundTrustedCapability, PredicateClauseBindingContext, bind_trusted_capability_clause};
pub use unit::BoundUnitConstructionError;
