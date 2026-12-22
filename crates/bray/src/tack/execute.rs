mod invocation;
mod product;
mod standalone;
mod test_run;

#[cfg(test)]
pub(super) use invocation::run_tack_result_with_input;
pub use invocation::{run_tack, run_tack_result};
