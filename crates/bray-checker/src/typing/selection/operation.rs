mod arithmetic;
mod built_in;
mod callable_contract;
mod construction;
mod conversion;
mod role;
mod select;
mod validation;

pub use arithmetic::{integer_input_limits, integer_operator_requirements};
pub(crate) use built_in::representation_supports_operator;
pub use built_in::{built_in_operator_supported, is_built_in_conversion};
pub use construction::construction_input_expectations;
pub use callable_contract::{callable_contract_conversion_is_valid, conversion_hides_end};
pub(crate) use callable_contract::callable_shapes_match;
pub(crate) use conversion::c_variadic_promotion_target;
pub use conversion::{
    built_in_conversion_plan, built_in_conversion_plan_for_context, composite_conversion_children,
};
pub use role::compiler_known_operation_role;
pub(super) use select::select;
