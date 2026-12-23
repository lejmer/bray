mod anonymous;
mod binder;
mod block;
mod candidate;
mod contract;
mod directive;
mod enclosing;
mod error;
mod expression;
mod name;
mod pattern;
mod transaction;
mod type_expression;

#[cfg(test)]
mod test_support;

pub use candidate::{
    bind_expression_candidates, bind_expression_candidates_with_syntax, bind_member_callable_template,
    bind_trait_predicate_template, qualified_union_variant,
};
pub(crate) use contract::{callable_normal_completion_has_value, push_contract_scope};
pub use directive::{bind_callable_type_directives, bind_directive_template, malformed_directive_argument_diagnostic};
pub use error::BindingError;
pub(crate) use error::BindingResult;
pub(crate) use expression::{EntryScope, ExpressionBinder};
pub(crate) use name::symbol_name;
pub use type_expression::{
    AccessPathClauses, CallableTypeQualifiers, ClauseBound, ClauseName, ClausePath, ClauseRoot, ClauseStep,
    TypeExpressionBinder, TypeExpressionImports, TypeExpressionScope, TypeParameterBinding, bind_access_path_clauses,
    bind_callable_abi, callable_execution_properties, cyclic_type_definition_diagnostic,
    generic_argument_count_diagnostic, is_isolation, is_vouched_isolation,
};

#[cfg(test)]
pub(crate) use test_support::binder_and_block;
