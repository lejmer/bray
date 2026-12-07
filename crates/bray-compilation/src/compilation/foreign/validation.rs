mod abi;
mod check;
mod platform;
mod shape;
mod temporal;

pub(in crate::compilation) use abi::{compiler_known_representation, target_abi_value_from_type};
pub(super) use check::{callable_surface, foreign_type_is_supported, validate_callable_surface};
pub(super) use platform::validate_platform_service_surface;
pub(in crate::compilation) use shape::{AbiField, abi_type_matches};
