mod surface;
mod templates;

pub(super) use surface::static_reference_type;
pub(in crate::compilation) use templates::bind_declared_value_type_templates;
