mod assembly;
mod calls;
mod frames;
mod memory;
mod operations;
mod references;
mod terminators;
mod unit;
mod values;

pub use unit::{
    ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError, encode_codegen_mir, encode_executable_template,
    encode_pre_specialized_mir,
};
#[cfg(test)]
pub(super) use unit::{encode_phases_for_test, encode_projection_for_test};
