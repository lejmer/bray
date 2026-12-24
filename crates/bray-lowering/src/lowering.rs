mod asynchronous;
mod block;
mod cleanup;
mod elaboration;
mod end_calls;
mod error;
pub(crate) mod expression;
mod guards;
mod inputs;
mod lowerer;
mod outgoing;
mod owned;
mod projection;
mod raw_place;
mod receiver;
mod replacement;
mod reports;
mod representation;
mod requirements;
mod scoped;

pub use asynchronous::lower_execution_requirements;
pub use elaboration::{
    add_reached_storage, elaborate_cleanup, enter_directly, expose_end_calls, lower_empty_body, prune_cleanup,
    record_assumed_targets, record_call_behaviors, record_decided_checks, record_raw_accesses,
};
pub use end_calls::{EndCall, EndCalls, EndedPart, TypeEndCalls};
pub use error::LoweringError;
pub use lowerer::lower_unit;
pub(crate) use owned::reach_owned_target;
pub use receiver::lay_out_receiver_record;
