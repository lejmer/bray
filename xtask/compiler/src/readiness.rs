mod codegen;
mod command;
mod dependencies;
mod emission;
mod formats;
mod linker;
mod lowering;
mod memory;
mod native_execution;
mod parser;
mod semantic;
mod workspace;

pub(crate) use command::run;
