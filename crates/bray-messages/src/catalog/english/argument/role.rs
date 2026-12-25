use bray_diagnostics::DiagnosticRuntimeRole;

/// Names one runtime role in English.
pub(super) const fn format_english_runtime_role(role: DiagnosticRuntimeRole) -> &'static str {
    use DiagnosticRuntimeRole as Role;

    match role {
        Role::AtomicWordWait => "atomic word wait",
        Role::AtomicWordNotifyOne => "atomic word notification of one waiter",
        Role::AtomicWordNotifyAll => "atomic word notification of all waiters",
        Role::RealPower => "real number power",
        Role::ComplexMultiply => "complex number multiplication",
        Role::ComplexDivide => "complex number division",
        Role::ComplexPower => "complex number power",
        Role::ReportRecordAdmission => "report record admission",
        Role::ReportRecordTake => "report record removal",
        Role::ReportRecordExchange => "report record exchange",
        Role::ReportRecordAppend => "report record append",
        Role::CleanupIncidentConsumer => "cleanup incident consumer",
        Role::ReportConsumer => "report consumer",
        Role::ReportMessageCopy => "report message copy",
        Role::ReportMessageRelease => "report message release",
        Role::RuntimeInitialization => "runtime initialization",
        Role::MemoryObservationBegin => "start of memory observation",
        Role::MemoryAllocationObservation => "memory allocation observation",
        Role::MemoryCopyObservation => "memory copy observation",
        Role::PerformanceIntervalBegin => "start of performance interval",
        Role::PerformanceIntervalEnd => "end of performance interval",
        Role::RootExecution => "root execution",
        Role::SynchronousRootExecution => "synchronous root execution",
        Role::UnattachedRootExecution => "unattached root execution",
        Role::ForeignCallbackExecution => "foreign callback execution",
        Role::NativeThreadControlRegistration => "native thread control registration",
        Role::ThreadAttachmentEnter => "thread attachment entry",
        Role::ThreadAttachmentLeave => "thread attachment exit",
        Role::ThreadAttachmentMarkMain => "main thread marking",
        Role::ThreadAttachmentCleanup => "thread attachment cleanup",
        Role::ThreadStorageExit => "thread storage exit",
        Role::CurrentNativeThreadIdentity => "current native thread identity",
        Role::MainNativeThreadIdentity => "main native thread identity",
        Role::TaskEventCreation => "task event creation",
        Role::TaskEventSignal => "task event signal",
        Role::TaskEventDestruction => "task event destruction",
        Role::TaskEventDeadlineRegistration => "task event deadline registration",
        Role::TaskEventDeadlineWithdrawal => "task event deadline withdrawal",
        Role::ThreadAttachmentIdentity => "thread attachment identity",
        Role::ThreadStaticCleanupRegistration => "thread static cleanup registration",
        Role::ProductHostControl => "product host control",
        Role::UnattachedStaticControl => "unattached static control",
        Role::ProviderDomainAccess => "provider domain access",
        Role::ProductProviderFormation => "product provider formation",
        Role::ProductProviderControl => "product provider control",
        Role::ProductProviderRetirement => "product provider retirement",
        Role::ProductProviderNotification => "product provider notification",
        Role::ProductProviderRoot => "product provider root",
        Role::ProviderRootRetain => "provider root retain",
        Role::ProviderRootRelease => "provider root release",
        Role::ProviderRootReferences => "provider root reference count",
        Role::WorkerPointerEntry => "worker entry with a pointer argument",
        Role::WorkerWordEntry => "worker entry with a word argument",
        Role::ExecutionTaskWake => "execution task wake",
        Role::TaskAllocation => "task allocation",
        Role::TaskAdmissionFailure => "task admission failure",
        Role::TaskStart => "task start",
        Role::FrameResume => "frame resumption",
        Role::SuspensionRegistration => "suspension registration",
        Role::Wake => "task wake-up",
        Role::TaskCancellationRequest => "task cancellation request",
        Role::CurrentRunCancellationObservation => "current run cancellation observation",
        Role::CurrentRunCancellationDelivery => "current run cancellation delivery",
        Role::CleanupShieldEnter => "cleanup shield entry",
        Role::CleanupShieldLeave => "cleanup shield exit",
        Role::BlockingAnnouncement => "blocking announcement",
        Role::TaskObservationCreation => "task observation creation",
        Role::TaskObservationResume => "task observation resume",
        Role::TaskObservationCancel => "task observation cancellation",
        Role::TaskObservationBroadcast => "task observation broadcast",
        Role::TaskObservationResolve => "task observation resolution",
        Role::TaskObservationMove => "task observation move",
        Role::TaskObservationDestroy => "task observation destruction",
        Role::TaskObservationQuery => "task observation lookup",
        Role::TaskResolution => "task resolution",
        Role::TerminalPublication => "terminal publication",
        Role::MainThreadLaneStartup => "main thread lane startup",
        Role::MainThreadLaneDrive => "main thread lane driving",
        Role::ExecutionWorkersStartup => "execution workers startup",
        Role::RootTerminalObservation => "root terminal observation",
        Role::RootCompletionResolution => "root completion resolution",
        Role::PanicReporting => "panic reporting",
        Role::PanicReportDestruction => "panic report destruction",
        Role::ActivationPublication => "activation publication",
        Role::CleanupStorageRelease => "cleanup storage release",
        Role::OutgoingAdmission => "outgoing admission",
        Role::OutgoingDischarge => "outgoing discharge",
        Role::WaitingAdmission => "waiting admission",
        Role::WaitingDischarge => "waiting discharge",
        Role::OutgoingActivation => "outgoing activation",
        Role::OutgoingRetirement => "outgoing retirement",
        Role::PanicReportSuppression => "panic report suppression",
        Role::EntryFailureReporting => "entry failure reporting",
        Role::TestEntrySelection => "test entry selection",
        Role::ReportShutdown => "report shutdown",
        Role::StructuredShutdown => "structured shutdown",
        Role::FrameCompletionMove => "frame completion move",
        Role::PanicReportConstruction => "panic report construction",
        Role::PanicPropagation => "panic propagation",
        Role::ActivationCallback => "activation callback",
        Role::ActivationActionReadiness => "activation action readiness",
        Role::InactiveFrameBroadcast => "inactive frame broadcast",
        Role::InactiveFrameResolution => "inactive frame resolution",
        Role::InactiveFrameExecution => "inactive frame execution",
        Role::AwaitedFrameComposition => "awaited frame composition",
        Role::TaskDestruction => "task destruction",
        Role::ExecutionShutdown => "execution shutdown",
        Role::ContextStorageExit => "context storage exit",
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticRuntimeRole;

    use super::format_english_runtime_role;
    use crate::catalog::forbidden_ordinary_diagnostic_term;

    #[test]
    fn every_runtime_role_has_a_phrase_in_ordinary_vocabulary() {
        for role in DiagnosticRuntimeRole::ALL {
            let phrase = format_english_runtime_role(role);

            assert!(!phrase.contains('_'), "{role:?} phrase repeats its key: {phrase:?}");

            assert_eq!(forbidden_ordinary_diagnostic_term(phrase), None, "{role:?} phrase: {phrase:?}");
        }
    }
}
