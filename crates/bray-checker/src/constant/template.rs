mod evaluation;
mod resolution;

pub use evaluation::{
    TemplateSource, evaluate_constant_call, evaluate_constant_definition_template,
    evaluate_constant_expression_template, evaluate_constant_term, evaluate_generic_constraint_template,
    evaluate_static_initializer_template,
};
pub use resolution::{
    CheckedConstantTerms, CheckedConstantTermsBuildError, resolve_callable_signature_template,
    resolve_trait_application_template, resolve_type_expression_template,
};
pub(crate) use resolution::{checked_constant_terms, checked_substituted_type};
