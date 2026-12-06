mod assignment;
mod captured;
mod cleanup;
pub(super) use captured::ValuePublication;
mod entry;
mod escape;
mod invocation;
mod outputs;
mod ownership;
mod places;
mod prepare;
mod publication;
mod stored;
mod transfer;

pub(super) use escape::{ReachedReferenceRegions, ResolvedEscapes};
pub(super) use outputs::InvocationOutputs;
