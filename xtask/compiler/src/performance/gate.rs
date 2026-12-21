mod command;
mod evaluation;
mod metrics;
mod model;
mod presentation;
mod waivers;

// rust-style: allow(separate-test-module, reason = "the tests cover gate evaluation, waivers and the gate command together")
#[cfg(test)]
mod tests;

pub(super) use command::run;
