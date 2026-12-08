macro_rules! define_interface_semantic_rules {
    ($($(#[$documentation:meta])* $rule:ident => $key:literal;)+) => {
        /// Semantic rule of package-interface contracts that structural decoding cannot check.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticInterfaceSemanticRule {
            $($(#[$documentation])* $rule,)+
        }

        impl DiagnosticInterfaceSemanticRule {
            /// Every rule in stable order.
            pub const ALL: &'static [Self] = &[$(Self::$rule,)+];

            /// Returns the stable key of this rule.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$rule => $key,)+
                }
            }
        }
    };
}

define_interface_semantic_rules! {
    /// A dependency contract that never completes normally captures values.
    CapturedValuesWithoutNormalCompletion => "captured_values_without_normal_completion";
    /// Captured value bindings are not in strictly increasing order of their destinations.
    CapturedBindingOrder => "captured_binding_order";
    /// Report payloads are not in strictly increasing order of their destinations.
    ReportPayloadOrder => "report_payload_order";
    /// A report payload writes to a destination outside the result.
    ReportPayloadDestination => "report_payload_destination";
    /// Failure outcome writes are not in strictly increasing order of their destinations.
    FailureWriteOrder => "failure_write_order";
    /// A failure outcome writes to a destination that is neither the receiver nor a parameter.
    FailureWriteDestination => "failure_write_destination";
    /// A deferred captured value has no alternatives and is not marked unknown.
    DeferredValueWithoutAlternatives => "deferred_value_without_alternatives";
    /// The owned inputs of a deferred alternative are not in strictly increasing order.
    OwnedInputOrder => "owned_input_order";
    /// An owned input of a deferred alternative names a capture past its captures.
    OwnedInputOutOfRange => "owned_input_out_of_range";
    /// A deferred call names a signature type that is not a callable type.
    DeferredCallSignatureNotCallable => "deferred_call_signature_not_callable";
    /// A deferred call captures a different number of values than its signature has parameters.
    DeferredCallCaptureCount => "deferred_call_capture_count";
    /// A captured operation has a different operand count than its operation requires.
    CapturedOperationOperandCount => "captured_operation_operand_count";
    /// A captured aggregate selects the same field more than once.
    AggregateFieldDuplicate => "aggregate_field_duplicate";
    /// A captured value projects through any element or an address target.
    CapturedProjectionKind => "captured_projection_kind";
    /// A witness carrier owner is not the receiver, a parameter, the result or a static instance.
    CarrierOwnerRoot => "carrier_owner_root";
    /// A witness carrier element projection is not a 32-bit integer constant.
    CarrierElementOrdinal => "carrier_element_ordinal";
    /// A witness support owner names a parameter past the callable inputs.
    SupportOwnerParameterOutOfRange => "support_owner_parameter_out_of_range";
    /// A captured binding writes to a parameter past the callable inputs.
    BindingParameterOutOfRange => "binding_parameter_out_of_range";
    /// A tagged captured value names a symbol that is not a union variant.
    TaggedValueVariantKind => "tagged_value_variant_kind";
    /// A static captured value names a declaration that is not a static.
    StaticValueKind => "static_value_kind";
    /// A callable instance names a definition that is not callable.
    CallTargetNotCallable => "call_target_not_callable";
    /// A substitution belongs to another declaration than the definition it applies to.
    SubstitutionOwner => "substitution_owner";
    /// A preserved transfer input names a callable argument past the inputs.
    PreservationInputOutOfRange => "preservation_input_out_of_range";
    /// A preserved transfer input is neither a callable argument nor a projection of one.
    PreservationInputShape => "preservation_input_shape";
    /// A preservation projects through a type parameter with no type bound to it.
    PreservationTypeParameterUnbound => "preservation_type_parameter_unbound";
    /// A preservation projects through the contextual self of an implementation that the interface does not declare.
    PreservationSelfImplementationMissing => "preservation_self_implementation_missing";
    /// A preservation selects a tuple element past the end of the tuple.
    PreservationTupleElementOutOfRange => "preservation_tuple_element_out_of_range";
    /// A preservation selects an array element past the array length.
    PreservationArrayElementOutOfRange => "preservation_array_element_out_of_range";
    /// A preservation projection does not apply to the type it projects from.
    PreservationProjectionMismatch => "preservation_projection_mismatch";
    /// A preservation projects into a named type without a type representation.
    PreservationRepresentationMissing => "preservation_representation_missing";
    /// A preservation selects a field that the type representation does not declare.
    PreservationFieldMissing => "preservation_field_missing";
    /// An array length parameter is bound to a type instead of a constant.
    PreservationLengthArgumentKind => "preservation_length_argument_kind";
    /// An array length does not fit an unsigned 64-bit integer.
    PreservationLengthRange => "preservation_length_range";
    /// An array length is a constant value that is not an integer.
    PreservationLengthKind => "preservation_length_kind";
    /// A callable contract with execution semantics has no callable signature.
    ExecutionContractWithoutSignature => "execution_contract_without_signature";
    /// Execution evidence is not in strictly increasing order of its obligations.
    EvidenceOrder => "evidence_order";
    /// Public execution evidence proves an obligation that the contract does not declare.
    EvidenceUndeclared => "evidence_undeclared";
    /// Execution evidence proves the same obligation more than once.
    EvidenceDuplicate => "evidence_duplicate";
    /// A declared obligation has no public execution evidence.
    EvidenceMissing => "evidence_missing";
    /// Execution domain ordinals are not consecutive from zero.
    DomainOrdinalOrder => "domain_ordinal_order";
    /// Execution postcondition ordinals are not consecutive from zero.
    PostconditionOrdinalOrder => "postcondition_ordinal_order";
    /// Evidence that depends on a requirement does not come from a checked body.
    RequirementEvidenceOrigin => "requirement_evidence_origin";
    /// Evidence that depends on a requirement proves neither an internal obligation nor an unconditional property.
    RequirementEvidenceObligation => "requirement_evidence_obligation";
    /// A requirement dependency names a callable that the trait application does not own.
    RequirementNotOwnedByApplication => "requirement_not_owned_by_application";
    /// Indirect evidence names a type that is not a callable type.
    IndirectEvidenceNotCallable => "indirect_evidence_not_callable";
    /// Indirect evidence is required for an obligation other than unconditional purity.
    IndirectEvidenceObligation => "indirect_evidence_obligation";
    /// An indirectly called callable type does not promise purity.
    IndirectCallableNotPure => "indirect_callable_not_pure";
    /// Compiler intrinsic evidence belongs to a callable with a body.
    IntrinsicEvidenceWithBody => "intrinsic_evidence_with_body";
    /// Compiler intrinsic evidence has dependencies.
    IntrinsicEvidenceWithDependencies => "intrinsic_evidence_with_dependencies";
    /// Compiler intrinsic evidence proves an obligation that an intrinsic cannot prove.
    IntrinsicEvidenceObligation => "intrinsic_evidence_obligation";
    /// Requirement evidence belongs to a callable with a body.
    RequirementOriginWithBody => "requirement_origin_with_body";
    /// Requirement evidence belongs to a callable whose owner is not a trait.
    RequirementOriginOwnerNotTrait => "requirement_origin_owner_not_trait";
    /// Requirement evidence has dependencies.
    RequirementOriginWithDependencies => "requirement_origin_with_dependencies";
    /// Foreign assertion evidence belongs to a callable with a body.
    ForeignAssertionWithBody => "foreign_assertion_with_body";
    /// Foreign assertion evidence has dependencies.
    ForeignAssertionWithDependencies => "foreign_assertion_with_dependencies";
    /// Foreign assertion evidence belongs to a signature whose type is not a callable type.
    ForeignAssertionSignatureNotCallable => "foreign_assertion_signature_not_callable";
    /// Foreign assertion evidence belongs to a callable that is not trusted.
    ForeignAssertionUntrusted => "foreign_assertion_untrusted";
    /// Foreign assertion evidence belongs to a callable with deferred execution.
    ForeignAssertionDeferred => "foreign_assertion_deferred";
    /// Foreign assertion evidence belongs to a callable with the Bray calling convention.
    ForeignAssertionBrayAbi => "foreign_assertion_bray_abi";
    /// Foreign assertion evidence belongs to a callable without the trusted foreign call capability.
    ForeignAssertionWithoutForeignCall => "foreign_assertion_without_foreign_call";
    /// Checked body evidence belongs to a callable without a body.
    CheckedBodyWithoutBody => "checked_body_without_body";
    /// A callable signature names a type that is not a callable type.
    PhaseSignatureNotCallable => "phase_signature_not_callable";
    /// A callable type promises execution properties without a callable contract.
    PromisesWithoutContract => "promises_without_contract";
    /// The execution properties of the callable type differ from those of its contract.
    PhasePropertiesMismatch => "phase_properties_mismatch";
    /// A callable type promises execution that its contract does not declare.
    PhasePromiseUndeclared => "phase_promise_undeclared";
    /// An execution property has no execution domain that requires only the preconditions.
    PropertyWithoutDomain => "property_without_domain";
    /// A returned input names a callable argument past the inputs.
    ReturnedInputOutOfRange => "returned_input_out_of_range";
    /// A returned input is neither a callable argument nor a projection of one.
    ReturnedInputShape => "returned_input_shape";
    /// An execution condition term names a parameter that is not a generic constant parameter.
    TermParameterKind => "term_parameter_kind";
    /// An execution condition term names a callable argument past the inputs.
    TermArgumentOutOfRange => "term_argument_out_of_range";
    /// An execution condition variant test names a symbol that is not a union variant.
    TermVariantKind => "term_variant_kind";
    /// An execution condition predicate call names a symbol that is not a predicate.
    TermPredicateKind => "term_predicate_kind";
    /// An execution condition uses a term kind that a condition cannot hold.
    TermKindUnsupported => "term_kind_unsupported";
    /// Execution condition terms refer to each other in a cycle.
    TermCycle => "term_cycle";
    /// A product field projection names a symbol that is not a struct field.
    ProjectionFieldKind => "projection_field_kind";
    /// A union payload projection names a symbol that is not a union payload field.
    ProjectionPayloadFieldKind => "projection_payload_field_kind";
    /// A union payload projection names a field that its variant does not own.
    ProjectionPayloadFieldOwner => "projection_payload_field_owner";
    /// An execution condition uses a projection kind that a condition cannot hold.
    ProjectionKindUnsupported => "projection_kind_unsupported";
    /// An execution promise entry predicate has no condition.
    PromiseEntryWithoutCondition => "promise_entry_without_condition";
    /// An execution promise property has no execution domain with the same entry conditions.
    PromiseWithoutDomain => "promise_without_domain";
    /// An execution requirement predicate has arguments.
    ExecutionRequirementArguments => "execution_requirement_arguments";
    /// An execution requirement names a symbol that is not a predicate.
    ExecutionRequirementKind => "execution_requirement_kind";
    /// Following execution condition terms needs more steps than the fixed work limit.
    ExecutionConditionWorkExceeded => "execution_condition_work_exceeded";
}

/// Local entity that a broken package-interface semantic rule concerns.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceSemanticSubject {
    /// Local declaration, by symbol number.
    Declaration(u32),
    /// Constant term, by table slot.
    ConstantTerm(u32),
    /// Type, by table slot.
    Type(u32),
    /// Callable parameter, by zero-based position.
    Parameter(u32),
}

impl DiagnosticInterfaceSemanticSubject {
    /// Returns the stable machine key for this subject kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declaration(_) => "declaration",
            Self::ConstantTerm(_) => "constant_term",
            Self::Type(_) => "type",
            Self::Parameter(_) => "parameter",
        }
    }

    /// Returns the number of the subject.
    pub const fn slot(self) -> u32 {
        match self {
            Self::Declaration(slot) | Self::ConstantTerm(slot) | Self::Type(slot) | Self::Parameter(slot) => slot,
        }
    }
}
