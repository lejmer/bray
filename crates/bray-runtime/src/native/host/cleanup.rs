/// Part of runtime cleanup that could not be released after a test entry.
///
/// Unless a variant says otherwise, its status is a runtime status code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NativeCleanupFailure {
    /// An execution scope could not be retired.
    ExecutionScope,
    /// A thread's attachment to the runtime could not be released. Its status is the attachment exit code, where one
    /// means the attachment left with cleanup incidents.
    ThreadAttachment,
    /// A retained runtime owner could not be released. Only a count of these failures is known, with no status.
    RetainedOwner,
    /// A runtime step around the test entry failed, such as attaching the thread before it or retiring its scope
    /// after it. Its status comes from whichever step failed, so it has no single code space.
    EntryContinuation,
    /// The entry of a product task could not be retired.
    ProductTaskEntry,
    /// A rejected timeout registration could not be released.
    TimeoutRegistration,
}
