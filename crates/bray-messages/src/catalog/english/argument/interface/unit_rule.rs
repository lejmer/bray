use bray_diagnostics::{
    DiagnosticMirValidationRule as Rule, DiagnosticMirValidationSite as Site, DiagnosticMirValidationSubject as Subject,
};

/// Returns the English predicate for a broken executable template rule.
///
/// The phrase completes a sentence whose subject is the executable template, such as "executable template stores a
/// value whose type differs from its destination type".
pub(super) const fn format_english_mir_validation_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::UnknownBlock => "refers to a block that does not exist",
        Rule::UnknownValue => "refers to a value that does not exist",
        Rule::UnknownStorage => "refers to a storage that does not exist",
        Rule::UnknownOperation => "refers to an operation that does not exist",
        Rule::UnknownFrameState => "refers to a frame state that its protected frame layout does not declare",
        Rule::UnknownHostEntry => "refers to a host entry that the executable host does not declare",
        Rule::EntryBlockKind => "starts in a cleanup block instead of an ordinary block",
        Rule::OperationListedTwice => "lists the same operation more than once across its blocks",
        Rule::OperationUnlisted => "contains an operation that no block lists",
        Rule::ValueOriginBlockParameter => {
            "defines a value as a parameter of a block that does not list it among its parameters"
        }
        Rule::ValueOriginOperation => "defines a value by an operation that produces a different value",
        Rule::ValueOutsideBlock => "uses a value that another block defines",
        Rule::ValueUsedBeforeDefinition => "uses a value before the operation that defines it",
        Rule::StorageKindMismatch => "uses a storage whose kind differs from the kind this use requires",
        Rule::ProjectionSourceType => {
            "projects a place from a type that differs from the type the previous projection produces"
        }
        Rule::PlaceType => "declares a place type that differs from the type its projections produce",
        Rule::RuntimeVersionMismatch => {
            "uses a runtime entry point whose runtime ABI version differs from the target's"
        }
        Rule::RuntimeRoleMismatch => "uses a runtime entry point with a different role than this use requires",
        Rule::CleanupContinuationUnitKind => "declares a cleanup continuation in a template that is not synchronous",
        Rule::CleanupContinuationContext => {
            "declares a cleanup continuation whose context is not the second parameter storage"
        }
        Rule::CleanupSelectorStorage => {
            "declares a cleanup continuation selector that reads a different storage than its context"
        }
        Rule::CleanupSelectorProjection => {
            "declares a cleanup continuation selector that is not a tuple field behind a dereference of its context"
        }
        Rule::CleanupContinuationEmpty => "declares a cleanup continuation without entries",
        Rule::CleanupHandoffReturn => "declares a cleanup handoff block that does not end by returning without a value",
        Rule::CleanupTargetEntry => "declares a cleanup continuation entry that targets the entry block",
        Rule::CleanupTargetDuplicate => {
            "declares cleanup continuation entries that target the same block more than once"
        }
        Rule::ProtectedFrameWithoutLayout => "has no protected frame layout",
        Rule::FrameConstructWithoutLayout => "uses a frame construct in a template without a protected frame layout",
        Rule::FrameDescriptorUnexpected => {
            "declares a protected frame layout in a template that is not a protected frame"
        }
        Rule::FrameDescriptorFrame => "declares a protected frame layout for a different protected frame",
        Rule::FrameDescriptorRuntimeVersion => {
            "declares a protected frame layout whose runtime ABI version differs from the target's"
        }
        Rule::FrameCompletionWithoutDescriptor => {
            "declares a frame completion storage in a template that has no protected frame layout"
        }
        Rule::CompletionStateWithoutStorage => {
            "names a frame completion state in its protected frame layout but declares no frame completion storage"
        }
        Rule::CompletionStorageWithoutState => {
            "declares a frame completion storage, but its protected frame layout names no frame completion state"
        }
        Rule::FrameCompletionDuplicate => "declares more than one frame completion storage",
        Rule::FrameCompletionCleanup => "names a frame completion state that does not keep frame completion cleanup",
        Rule::FrameCompletionType => {
            "declares a frame completion storage whose type differs from the protected frame result type"
        }
        Rule::RetentionCompletionCleanup => {
            "keeps frame completion cleanup although its protected frame layout names no frame completion state"
        }
        Rule::ForeignFrame => "refers to a different protected frame than its own",
        Rule::TerminalStateOutsideFrame => {
            "publishes a task terminal state in a template that is not a protected frame"
        }
        Rule::AwaitedCompletionType => "stores an awaited result whose type differs from its completion storage type",
        Rule::OperationBlockKind => "places an operation in a block whose kind excludes that operation",
        Rule::OperationResultMissing => "has an operation that produces a value but declares no result",
        Rule::OperationResultUnexpected => "has an operation that produces no value but declares a result",
        Rule::OperationResultType => {
            "declares an operation result whose type differs from the type the operation produces"
        }
        Rule::AnonymousCallableKind => {
            "refers to an anonymous function body that belongs to something other than an anonymous function"
        }
        Rule::StoreType => "stores a value whose type differs from its destination type",
        Rule::IncomingReportType => "takes an incoming report whose type differs from its destination type",
        Rule::SuppressReportType => "suppresses a report whose type differs from its incident type",
        Rule::SuppressReportAliasing => "uses the same place for a suppressed report and its incident",
        Rule::NullableQueryOperandType => "tests a nullable operand whose type differs from the declared operand type",
        Rule::ConvertOperandType => "converts an operand whose type differs from the conversion source type",
        Rule::AggregateArity => "builds an aggregate with a different operand count than its kind requires",
        Rule::TextOperandCount => "gives a text operation a different number of operands than operand types",
        Rule::TextOperandType => "gives a text operation an operand whose type differs from the declared type",
        Rule::ConstructionInputAccepted => "supplies a construction input that its target does not accept",
        Rule::ConstructionInputDuplicate => "supplies the same construction input more than once",
        Rule::ConstructionOrdinalDuplicate => "repeats an ordinal among construction inputs",
        Rule::ConstructionOrdinalGap => "numbers construction inputs with a gap instead of consecutively from zero",
        Rule::CleanupCallTarget => {
            "makes a cleanup call through a target that is neither a direct function nor a lifecycle step"
        }
        Rule::LifecycleCallCleanup => "calls a lifecycle step outside cleanup",
        Rule::LifecycleCallResult => "calls a lifecycle step that does not produce a lazy future",
        Rule::LifecycleCallRole => {
            "calls a lifecycle step other than quiescence, buffer release or dynamic destruction"
        }
        Rule::CallContractOwner => "attaches a call contract that belongs to a different function than the call target",
        Rule::PredicateCallResult => "calls a predicate that does not produce an immediate result",
        Rule::DefaultValueProvider => "calls a default value provider that its owner does not accept",
        Rule::DefaultValueCallResult => "calls a default value provider that does not produce an immediate result",
        Rule::ImmediateCallWithDeferredExecution => {
            "gives deferred execution behavior to a call with an immediate result"
        }
        Rule::LazyCallWithoutDeferredExecution => {
            "gives phase behaviors without deferred execution to a call that produces a lazy future"
        }
        Rule::CallReceiverAfterArgument => "passes a call receiver after another argument",
        Rule::CallReceiverRepeated => "passes more than one call receiver",
        Rule::CallParameterDuplicate => "passes call arguments that name the same parameter more than once",
        Rule::CallOrdinalDuplicate => "repeats an ordinal among explicit call arguments",
        Rule::MemoryAtomicOrdering => {
            "gives a memory operation an atomic memory order that its operation kind cannot use"
        }
        Rule::MemoryOperandCount => "gives a memory operation a different operand count than its kind requires",
        Rule::MemoryOperandTypeCount => {
            "declares a different number of operand types for a memory operation than its kind requires"
        }
        Rule::MemoryOperandType => "gives a memory operation an operand whose type differs from the declared type",
        Rule::MemoryResultTypeWithoutValue => "declares a result type for a memory operation that produces no value",
        Rule::MemoryAssemblySymbols => "gives assembly symbols to a memory operation that is not inline assembly",
        Rule::MemoryAssemblyLabels => "declares label types for inline assembly inside an operation",
        Rule::MemoryKindOperandType => {
            "gives a memory operation an operand type that differs from the type its kind names"
        }
        Rule::MemoryKindResultType => {
            "gives a memory operation a result type that differs from the type its kind names"
        }
        Rule::HostOperationOutsideHost => "contains a host operation outside an executable host",
        Rule::HostInitializationRole => {
            "initializes the runtime through an entry point whose role does not initialize the runtime"
        }
        Rule::HostTestSelectionNotRequired => {
            "selects a test entry although the host requirements exclude test selection"
        }
        Rule::HostRootKind => "runs a root that is not a function body",
        Rule::HostRootExecutionMode => "runs a root with a different execution mode than its host entry declares",
        Rule::HostEntryErrorType => "resolves a root result with a different error type than its host entry declares",
        Rule::HostExecutionShutdownMissing => {
            "shuts down without stopping execution workers, although the host requires it"
        }
        Rule::HostExecutionShutdownNotRequired => {
            "stops execution workers at shutdown, although the host does not require it"
        }
        Rule::HostRuntimeVersion => "declares an executable host whose runtime ABI version differs from the target's",
        Rule::HostShutdownLast => "does not end its host operations with the structured shutdown",
        Rule::HostRuntimeInitialization => "lacks the required runtime initialization step at this position",
        Rule::HostProductEntry => "does not admit product entry right after runtime initialization",
        Rule::HostEntryCount => "has fewer host operations than its entries and static cleanup need",
        Rule::HostTestEntrySelection => "starts a host entry without first selecting its test entry",
        Rule::HostEntrySequence => "does not execute, observe and resolve a host entry root in that order",
        Rule::HostEntryOutOfOrder => "runs a host entry step out of order",
        Rule::HostStaticCleanup => "does not follow its host entries with static cleanup and incident reporting",
        Rule::EdgeArgumentCount => "jumps to a block with a different argument count than the block's parameter count",
        Rule::EdgeArgumentType => "passes an argument whose type differs from the target block's parameter type",
        Rule::EdgeBlockKind => "jumps to a block of a different kind than the jump requires",
        Rule::SwitchCaseDuplicate => "switches on two cases with the same value",
        Rule::SuspensionPayloadMissing => "suspends for a task event without a payload",
        Rule::SuspensionPayloadUnexpected => "suspends for an await or a yield with a payload",
        Rule::SuspensionResumeTarget => "resumes a suspension at a different block than its frame state starts at",
        Rule::CallReportWithoutCall => "takes a call report in a block that does not end with a call",
        Rule::CallOutcomeWithoutFallibleOperation => {
            "checks a call outcome in a block whose last operation cannot panic"
        }
        Rule::CallFailureTargetKind => "sends a failed call to a block of a different kind than the calling block",
        Rule::CallFailureTargetParameters => "sends a failed call to a block that has parameters",
        Rule::CallFailureReturnedInput => {
            "hands back a different input after a failed call than the one the call leaves with its caller"
        }
        Rule::ContinueCleanupOutsideBroadcast => {
            "continues cleanup from a block that is not a cancellation cleanup block"
        }
        Rule::ContinueCleanupPhase => "continues cleanup into a phase other than lifecycle cleanup",
        Rule::CleanupStartPhase => "starts cleanup with a phase other than task cancellation",
        Rule::CleanupBroadcastTerminator => {
            "ends a cancellation cleanup block with something other than a jump, branch, switch, inline assembly, cleanup continuation, call outcome check, call report, plain return, unreachable mark, panic propagation or cancellation propagation"
        }
        Rule::ReturnReportInProtectedFrame => "returns a report from a protected frame template",
        Rule::RangeItemBlockKind => "iterates a range into an item block that is not an ordinary block",
        Rule::RangeItemParameterCount => "iterates a range into an item block that does not have exactly one parameter",
        Rule::RangeItemParameterType => {
            "iterates a range into an item block whose parameter type differs from the element type"
        }
        Rule::AssemblyInputsType => "gives inline assembly inputs whose type differs from the declared input type",
        Rule::AssemblyLabelCount => "gives inline assembly a different number of alternate blocks than its labels",
        Rule::AssemblySymbolCount => "gives inline assembly a different number of symbols than its symbol operands",
        Rule::AssemblyAlternateDuplicate => "lists the same inline assembly successor block more than once",
        Rule::AssemblyAlternateKind => "continues inline assembly at an alternate block that is not an ordinary block",
        Rule::AssemblyAlternateParameters => "continues inline assembly at an alternate block that has parameters",
        Rule::AssemblyNormalKind => "continues inline assembly at a normal successor that is not an ordinary block",
        Rule::AssemblyNormalParameterCount => {
            "continues inline assembly at a normal successor that does not have exactly one parameter"
        }
        Rule::AssemblyNormalParameterType => {
            "continues inline assembly at a normal successor whose parameter type differs from the output type"
        }
    }
}

/// Returns the English location of a broken rule, starting with a comma when it is not empty.
pub(super) fn format_english_unit_rule_location(site: Site, subject: Option<Subject>) -> String {
    let mut location = match site {
        Site::Unit => String::new(),
        Site::Block(block) => format!(", in block {block}"),
        Site::BlockEnd(block) => format!(", at the end of block {block}"),
        Site::Operation(operation) => format!(", at operation {operation}"),
        Site::Value(value) => format!(", in the definition of value {value}"),
        Site::Storage(storage) => format!(", in the declaration of storage {storage}"),
        Site::FrameState(state) => format!(", in frame state {state}"),
    };

    if let Some(subject) = subject {
        location.push_str(&match subject {
            Subject::Block(block) => format!(", concerning block {block}"),
            Subject::Value(value) => format!(", concerning value {value}"),
            Subject::Storage(storage) => format!(", concerning storage {storage}"),
            Subject::Operation(operation) => format!(", concerning operation {operation}"),
            Subject::FrameState(state) => format!(", concerning frame state {state}"),
            Subject::HostEntry(entry) => format!(", concerning host entry {entry}"),
            Subject::Operand(operand) => format!(", concerning operand {operand}"),
            Subject::Case(case) => format!(", concerning case {case}"),
        });
    }

    location
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticMirValidationRule;

    use super::format_english_mir_validation_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_plain_english() {
        for rule in DiagnosticMirValidationRule::ALL {
            let message = format!("executable template {}", format_english_mir_validation_rule(*rule));

            assert!(message.len() > "executable template ".len(), "{rule:?}");
            assert!(!message.contains(['_', ';', '—']), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
