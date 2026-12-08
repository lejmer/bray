mod array;
mod call;
mod conversion;
mod diagnostic;
pub use diagnostic::constant_eligibility_diagnostic;
pub(crate) use diagnostic::diagnostic_operation;
mod equality;
mod evaluation;
pub(crate) mod floating;
mod input;
mod integer;
mod intrinsic;
mod layout;
mod limits;
mod literal;
mod machine;
mod materialization;
mod operation;
pub(crate) mod operator;
mod template;
mod template_evaluation;

pub(crate) use array::known_array_length;
pub use array::{ArrayLengthError, check_array_length};
pub use call::{
    ConstantCallContract, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantCallTarget,
    ConstantContractEntry, ConstantTemplateResolver, EvaluatedConstantCall, constant_invocation_targets,
    contract_argument_names,
};
pub(crate) use equality::constant_values_equal;
pub use evaluation::EvaluatedConstant;
pub(crate) use evaluation::check_constant_term;
pub(crate) use evaluation::{evaluate_constant, evaluate_constant_with_references};
pub use input::{ConstantEvaluationInput, ConstantReferenceResolution};
pub use integer::ConstantSpelling;
pub(crate) use integer::{fits_integer_representation, from_big_integer, integer_to_usize, to_big_integer};
pub use limits::{ConstantEvaluationLimits, ConstantEvaluationUsage};
pub use literal::{ConstantLiteralError, check_constant_literal, normalize_integer_literal};
pub(crate) use literal::{
    StringLiteralSourceMap, check_byte_string_literal, check_negated_integer_operand_literal, literal_diagnostic_kind,
    parse_byte_string,
};
pub use machine::{fold_machine_integer_binary, fold_machine_integer_truncate, fold_machine_integer_unary};
pub(crate) use operation::{fold_binary, fold_numeric_sign};
pub(crate) use template::checked_substituted_type;
pub use template::{
    CheckedConstantTerms, CheckedConstantTermsBuildError, resolve_callable_signature_template,
    resolve_trait_application_template, resolve_type_expression_template,
};
pub use template_evaluation::{
    evaluate_constant_call, evaluate_constant_definition_template, evaluate_constant_term,
    evaluate_generic_constraint_template, evaluate_static_initializer_template,
};

pub use intrinsic::evaluate_constant_intrinsic;

pub(crate) use layout::portable_layout_answer;
pub use layout::{ConstantMemoryLayout, evaluate_constant_layout_intrinsic};
