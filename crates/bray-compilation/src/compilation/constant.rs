mod block;
mod call;
mod code;
mod contract;
mod definition;
mod embedded;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs to check layout queries on every native target, so they cover constant evaluation and layout lookup together")
#[cfg(test)]
mod layout_tests;
mod repetition;
mod type_form;

pub(in crate::compilation) use block::block_constant_key;
pub(in crate::compilation) use call::{CompilationConstantCallResolver, CompilationConstantTemplateResolver};
pub(in crate::compilation) use code::imported_code;
pub(in crate::compilation) use definition::collect_constant_references;
