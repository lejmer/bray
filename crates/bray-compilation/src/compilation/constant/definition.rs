mod query;
mod static_initializer;
mod support;

pub(super) use support::checked_root_type;
pub(in crate::compilation) use support::{collect_constant_references, collect_constant_references_from};
