/// Part of runtime cleanup that could not be released after a test entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NativeCleanupFailure {
    /// An execution scope could not be retired.
    ExecutionScope,
    /// A thread's attachment to the runtime could not be released.
    ThreadAttachment,
    /// A retained runtime owner could not be released.
    RetainedOwner,
    /// The work that runs after the test entry returned reported a failure.
    EntryContinuation,
    /// The entry of a product task could not be retired.
    ProductTaskEntry,
    /// A rejected timeout registration could not be released.
    TimeoutRegistration,
}
