use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

/// Returns the English predicate for a broken package-interface semantic rule.
///
/// The phrase follows the validation context, such as "package-interface semantic record directory section lists
/// execution evidence out of strictly increasing obligation order".
pub(super) const fn format_english_interface_semantic_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::CapturedValuesWithoutNormalCompletion => {
            "declares captured values for a contract that never completes normally"
        }
        Rule::CapturedBindingOrder => "lists captured value bindings out of strictly increasing destination order",
        Rule::ReportPayloadOrder => "lists report payloads out of strictly increasing destination order",
        Rule::ReportPayloadDestination => "writes a report payload to a destination outside the result",
        Rule::FailureWriteOrder => "lists failure outcome writes out of strictly increasing destination order",
        Rule::FailureWriteDestination => {
            "writes a failure outcome to a destination that is neither the receiver nor a parameter"
        }
        Rule::DeferredValueWithoutAlternatives => {
            "declares a deferred captured value with no alternatives that is not marked unknown"
        }
        Rule::OwnedInputOrder => "lists the owned inputs of a deferred alternative out of strictly increasing order",
        Rule::OwnedInputOutOfRange => "names an owned input past the captures of its deferred alternative",
        Rule::DeferredCallSignatureNotCallable => "gives a deferred call a signature type that is not a callable type",
        Rule::DeferredCallCaptureCount => {
            "gives a deferred call a capture count that differs from the parameter count of its signature"
        }
        Rule::CapturedOperationOperandCount => {
            "gives a captured operation a different operand count than the operation requires"
        }
        Rule::AggregateFieldDuplicate => "selects the same field more than once in a captured aggregate",
        Rule::CapturedProjectionAnyElement => "projects a captured value through any element of an array",
        Rule::CapturedProjectionAddressTarget => "projects a captured value through an address target",
        Rule::CarrierOwnerRoot => {
            "names an owner of a carried guarantee outside the receiver, the parameters, the result and the static instances"
        }
        Rule::CarrierElementOrdinal => {
            "projects an element of a carried guarantee through a term that is not a 32-bit integer constant"
        }
        Rule::SupportOwnerParameterOutOfRange => {
            "names a support owner of a carried guarantee through a parameter past the inputs of the callable"
        }
        Rule::BindingParameterOutOfRange => "writes a captured binding to a parameter past the inputs of the callable",
        Rule::TaggedValueVariantKind => "tags a captured value with a symbol that is not a union variant",
        Rule::StaticValueKind => "captures a static value through a declaration that is not a static",
        Rule::CallTargetNotCallable => "names a callable instance whose definition is not callable",
        Rule::SubstitutionOwner => "applies a substitution that belongs to a different declaration than its definition",
        Rule::PreservationInputOutOfRange => {
            "preserves a transfer input through a callable argument past the inputs of the callable"
        }
        Rule::PreservationInputShape => {
            "preserves a transfer input that is neither a callable argument nor a projection of one"
        }
        Rule::PreservationTypeParameterUnbound => {
            "projects a preservation through a type parameter that has no type bound to it"
        }
        Rule::PreservationSelfImplementationMissing => {
            "projects a preservation through the contextual self of an implementation that the interface does not declare"
        }
        Rule::PreservationTupleElementOutOfRange => "preserves a tuple element past the end of the tuple",
        Rule::PreservationArrayElementOutOfRange => "preserves an array element past the length of the array",
        Rule::PreservationProjectionMismatch => {
            "applies a preservation projection to a type that the projection does not select from"
        }
        Rule::PreservationRepresentationMissing => {
            "projects a preservation into a named type that has no type representation"
        }
        Rule::PreservationFieldMissing => "preserves a field that the type representation does not declare",
        Rule::PreservationLengthArgumentKind => {
            "binds an array length parameter of a preservation to a type instead of a constant"
        }
        Rule::PreservationLengthRange => {
            "gives a preserved array a length that does not fit an unsigned 64-bit integer"
        }
        Rule::PreservationLengthKind => "gives a preserved array a length value that is not an integer",
        Rule::ExecutionContractWithoutSignature => {
            "declares execution semantics for a callable that has no callable signature"
        }
        Rule::EvidenceOrder => "lists execution evidence out of strictly increasing obligation order",
        Rule::EvidenceUndeclared => "supplies execution evidence for an obligation that the contract does not declare",
        Rule::EvidenceDuplicate => "supplies execution evidence for the same obligation more than once",
        Rule::EvidenceMissing => "declares an obligation that no public execution evidence proves",
        Rule::DomainOrdinalOrder => "numbers execution domains out of consecutive order from zero",
        Rule::PostconditionOrdinalOrder => "numbers execution postconditions out of consecutive order from zero",
        Rule::RequirementEvidenceOrigin => {
            "depends on a requirement from evidence that does not come from a checked body"
        }
        Rule::RequirementEvidenceObligation => {
            "depends on a requirement for an obligation that is neither internal nor an unconditional property"
        }
        Rule::RequirementNotOwnedByApplication => {
            "depends on a requirement callable that its trait application does not own"
        }
        Rule::IndirectEvidenceNotCallable => "depends on an indirect call through a type that is not a callable type",
        Rule::IndirectEvidenceObligation => {
            "requires indirect call evidence for an obligation other than unconditional purity"
        }
        Rule::IndirectCallableNotPure => {
            "depends on an indirect call through a callable type that does not promise purity"
        }
        Rule::IntrinsicEvidenceWithBody => "claims compiler intrinsic evidence for a callable that has a body",
        Rule::IntrinsicEvidenceWithDependencies => "gives compiler intrinsic evidence dependencies",
        Rule::IntrinsicEvidenceObligation => {
            "claims compiler intrinsic evidence for an obligation outside observation, termination, finite iteration, purity and totality"
        }
        Rule::RequirementOriginWithBody => "claims requirement evidence for a callable that has a body",
        Rule::RequirementOriginOwnerNotTrait => "claims requirement evidence for a callable whose owner is not a trait",
        Rule::RequirementOriginWithDependencies => "gives requirement evidence dependencies",
        Rule::ForeignAssertionWithBody => "asserts foreign execution evidence for a callable that has a body",
        Rule::ForeignAssertionWithDependencies => "gives foreign assertion evidence dependencies",
        Rule::ForeignAssertionUntrusted => "asserts foreign execution evidence for a callable that is not trusted",
        Rule::ForeignAssertionDeferred => "asserts foreign execution evidence for a callable with deferred execution",
        Rule::ForeignAssertionBrayAbi => {
            "asserts foreign execution evidence for a callable with the Bray calling convention"
        }
        Rule::ForeignAssertionWithoutForeignCall => {
            "asserts foreign execution evidence for a callable without the trusted foreign call capability"
        }
        Rule::CheckedBodyWithoutBody => "claims checked body evidence for a callable that has no body",
        Rule::PromisesWithoutContract => "promises execution properties for a callable that has no callable contract",
        Rule::PhasePropertiesMismatch => {
            "gives a callable type phase execution properties that differ from the phase execution properties of its contract"
        }
        Rule::PhasePromiseUndeclared => "promises execution in a callable type that its contract does not declare",
        Rule::PropertyWithoutDomain => {
            "declares an execution property that no execution domain with only the preconditions provides"
        }
        Rule::ReturnedInputOutOfRange => "returns an input through a callable argument past the inputs of the callable",
        Rule::ReturnedInputShape => "returns an input that is neither a callable argument nor a projection of one",
        Rule::TermParameterKind => "uses an execution condition parameter that is not a generic constant parameter",
        Rule::TermArgumentOutOfRange => "uses an execution condition argument past the inputs of the callable",
        Rule::TermVariantKind => "tests an execution condition variant through a symbol that is not a union variant",
        Rule::TermPredicateKind => "calls an execution condition predicate through a symbol that is not a predicate",
        Rule::TermKindUnsupported => "uses a term kind that an execution condition cannot hold",
        Rule::TermPathNumber => "numbers an execution path condition zero, but path numbers start at one",
        Rule::TermCycle => "contains a cycle among execution condition terms",
        Rule::ProjectionFieldKind => "projects a product field through a symbol that is not a struct field",
        Rule::ProjectionPayloadFieldKind => {
            "projects a union payload through a symbol that is not a union payload field"
        }
        Rule::ProjectionPayloadFieldOwner => "projects a union payload field that its variant does not own",
        Rule::ProjectionKindUnsupported => "uses a projection kind that an execution condition cannot hold",
        Rule::PromiseEntryWithoutCondition => "gives an execution promise an entry predicate without a condition",
        Rule::PromiseWithoutDomain => {
            "promises an execution property that no execution domain with the same entry conditions provides"
        }
        Rule::ExecutionConditionWorkExceeded => {
            "needs more steps to follow execution condition terms than the fixed work limit allows"
        }
        Rule::StoredValueDestinationDuplicate => "stores two values to the same destination",
        Rule::ReferenceRelationDuplicate => "lists the same reference relation more than once",
        Rule::StoredValueDestinationRoot => {
            "stores a value to a destination rooted outside the receiver, the parameters, the statics and the result"
        }
        Rule::StoredValueSourceRoot => {
            "stores a value from a source rooted outside the receiver, the parameters and the statics"
        }
        Rule::StoredValueDereferenceLimit => {
            "follows more dereferences in a stored value path than the fixed work limit allows"
        }
        Rule::TransferOutputSelectsElement => "transfers ownership through an output that selects array elements",
        Rule::PreservationMaskSelectsElement => "preserves ownership through a path that selects array elements",
        Rule::CleanupRequirementKind => {
            "lists a requirement that is not a cleanup requirement among the synchronous cleanup requirements"
        }
        Rule::CleanupCallWithInputs => "passes inputs to a synchronous cleanup call among the cleanup requirements",
        Rule::CleanupRequirementOutsideCleanup => "lists a cleanup requirement among the output requirements",
        Rule::CleanupCallOutsideCleanup => {
            "requests synchronous cleanup through a result call among the output requirements"
        }
        Rule::DependencyVariableUnbound => "names a dependency variable that no enclosing equation defines",
        Rule::ResultCallInputOrder => "lists result call inputs out of strictly increasing root order",
        Rule::ResultCallInputRoot => "passes a result call input rooted outside the receiver and the parameters",
    }
}

/// Returns the English location of a broken semantic rule, starting with a comma.
pub(super) fn format_english_interface_semantic_subject(subject: Subject) -> String {
    match subject {
        Subject::Declaration(declaration) => format!(", concerning declaration {declaration}"),
        Subject::ConstantTerm(term) => format!(", concerning constant term {term}"),
        Subject::Type(ty) => format!(", concerning type {ty}"),
        Subject::Parameter(parameter) => format!(", concerning parameter {parameter}"),
        Subject::ConstantValue(value) => format!(", concerning constant value {value}"),
        Subject::Capture(capture) => format!(", concerning capture {capture}"),
        Subject::Operand(operand) => format!(", concerning operand {operand}"),
        Subject::Value(value) => format!(", concerning value {value}"),
        Subject::Operation(operation) => format!(", concerning operation {operation}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticInterfaceSemanticRule;

    use super::format_english_interface_semantic_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_distinct_plain_english() {
        let mut phrases = BTreeSet::new();

        for rule in DiagnosticInterfaceSemanticRule::ALL {
            let phrase = format_english_interface_semantic_rule(*rule);
            let message = format!("package-interface semantic record directory section {phrase}");

            assert!(!phrase.is_empty(), "{rule:?}");
            assert!(phrases.insert(phrase), "{rule:?} repeats another phrase: {phrase}");
            assert!(!phrase.split(' ').any(|word| word == "or"), "{rule:?}: {message}");
            assert!(!message.contains(['_', ';', '—']), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
