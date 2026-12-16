mod arithmetic;
mod built_in;
mod construction;
mod conversion;
mod role;
mod select;
mod validation;

pub use arithmetic::{integer_input_limits, integer_operator_requirements};
pub(crate) use built_in::representation_supports_operator;
pub use built_in::{
    built_in_operation_result_type, built_in_operator_supported, built_in_trait_constant,
    built_in_trait_constant_default, built_in_trait_operation,
};
pub(crate) use conversion::c_variadic_promotion_target;
pub(super) use conversion::implicit_input_conversion;
pub use conversion::{
    built_in_conversion_plan, built_in_conversion_plan_for_context, callable_contract_conversion_is_valid,
    composite_conversion_children,
};
pub use role::compiler_known_operation_role;
pub(super) use select::select;
