#[cfg(test)]
mod operations;
mod resident;

#[cfg(test)]
pub(super) use operations::{control, register_thread_static};
