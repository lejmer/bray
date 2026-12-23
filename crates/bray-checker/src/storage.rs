mod authority;
mod copyability;
mod diagnostic;
mod escaping;
mod expression;
mod pattern;
mod plan;
mod projection;
mod protocol;

pub use authority::takes_place_value;
pub use diagnostic::{
    ArgumentChange, MisalignedBorrow, argument_change_diagnostics, hidden_callable_store_diagnostics,
    incomplete_end_diagnostics, kept_value_diagnostics, misaligned_borrow_diagnostics, mutual_borrow_diagnostics,
    rejected_access_diagnostics, terminal_breach_diagnostics, unfinished_end_diagnostics, unrestored_move_diagnostics,
};
pub use escaping::escaping_borrow_diagnostics;
pub(crate) use plan::plan_storage;
pub use projection::projected_storage_type;
pub(crate) use projection::{constant_projection, constant_storage_projection, reference_path};
pub(crate) use protocol::selected_storage_protocol_call;

pub use copyability::{closed_type_is_copyable, type_is_copyable, type_is_copyable_in_context};
pub(crate) use copyability::{copyable_types, type_is_copyable_with};
