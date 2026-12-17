mod authority;
mod copyability;
mod diagnostic;
mod expression;
pub(crate) mod observation;
mod pattern;
mod plan;
mod projection;
mod protocol;
mod scope;

pub(crate) use authority::borrowed_access;
pub use diagnostic::{
    escaping_borrow_diagnostics, kept_value_diagnostics, mutual_borrow_diagnostics, rejected_access_diagnostics,
    terminal_breach_diagnostics, unfinished_end_diagnostics,
};
pub(crate) use plan::plan_storage;
pub use projection::projected_storage_type;
pub(crate) use projection::{
    buffer_backings_disjoint, constant_projection, constant_storage_projection, dependency_projection,
    dependency_projections, effect_projections, effect_reference_path, expression_storage_projections,
    nullable_wrapping, owned_storage_preservation, owned_storage_projections, projected_value_type, reference_path,
    static_subject_type, storage_projection, storage_projections, unadapted_projections,
};
pub(crate) use protocol::{implicit_input_type, selected_storage_protocol_call};
pub(crate) use scope::{pattern_binding_sources, value_transfer_destinations};

pub(crate) use copyability::copyable_types;
pub use copyability::{closed_type_is_copyable, type_is_copyable, type_is_copyable_in_context};
