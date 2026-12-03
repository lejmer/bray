mod copyability;
mod expression;
pub(crate) mod observation;
mod pattern;
mod plan;
mod projection;
mod protocol;
mod scope;

pub(crate) use plan::plan_storage;
pub use projection::projected_storage_type;
pub(crate) use projection::{
    buffer_backings_disjoint,
    effect_reference_path,
    dependency_projection, dependency_projections, dependency_value_projection, expression_storage_projections, nullable_wrapping, owned_storage_preservation, owned_storage_projections, projected_value_type, projected_owned_type,
    paths_at_root, reference_path, unadapted_projections, resolve_effect_projections, resolve_owned_storage_projections, resolve_storage_projections, storage_projections,
    static_subject_type, value_dependency_projection,
};
pub(crate) use protocol::{implicit_input_type, selected_storage_protocol_call};
pub(crate) use scope::{
    pattern_binding_sources,
    value_transfer_destinations,
};

pub use copyability::{closed_type_is_copyable, type_is_copyable, type_is_copyable_in_context};
