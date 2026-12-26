//! LLVM implementation of Bray's code generation contract.

#![deny(unsafe_code)]

mod backend;
mod bitcode;
mod callbr;
mod comdat;
mod conversion;
mod environment;
mod errors;
mod initialization;
mod installation;
mod machine;
mod mapping;
mod native;
mod optimization;
mod pointer;
mod serialization;
mod session;
mod summary;
mod translation;

pub use backend::LlvmCodeGenerator;
pub use bitcode::{bitcode_bytes, parse_bitcode};
pub use environment::LLVM_PREFIX_ENVIRONMENT_VARIABLE;
pub use installation::COMPILED_LLVM_PREFIX;
pub use summary::inspect_bitcode_unit_summary;
