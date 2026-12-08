mod build;
mod records;
mod tables;

pub(super) use build::directory_rule;
pub(in crate::semantic::codec::decoding) use build::{decode_selected_record_graph, decode_selected_template_values};
