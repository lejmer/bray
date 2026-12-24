mod callback;
#[cfg(test)]
mod execution;

pub(in crate::native) use callback::invoke_producer;
