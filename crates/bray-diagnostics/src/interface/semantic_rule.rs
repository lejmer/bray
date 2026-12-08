macro_rules! define_interface_rules {
    ($(#[$enum_documentation:meta])* $name:ident { $($(#[$documentation:meta])* $rule:ident => $key:literal;)+ }) => {
        $(#[$enum_documentation])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $name {
            $($(#[$documentation])* $rule,)+
        }

        impl $name {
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

define_interface_rules! {
    /// Rule of package-interface dependency contracts and execution evidence that structural decoding cannot check.
    DiagnosticInterfaceSemanticRule {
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
        /// A captured value projects through any element of an array.
        CapturedProjectionAnyElement => "captured_projection_any_element";
        /// A captured value projects through an address target.
        CapturedProjectionAddressTarget => "captured_projection_address_target";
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
        /// Following execution condition terms needs more steps than the fixed work limit.
        ExecutionConditionWorkExceeded => "execution_condition_work_exceeded";
        /// Two stored values share one destination.
        StoredValueDestinationDuplicate => "stored_value_destination_duplicate";
        /// A reference relation appears more than once.
        ReferenceRelationDuplicate => "reference_relation_duplicate";
        /// A stored value destination is rooted outside the receiver, a parameter, a static or the result.
        StoredValueDestinationRoot => "stored_value_destination_root";
        /// A stored value source is rooted outside the receiver, a parameter or a static.
        StoredValueSourceRoot => "stored_value_source_root";
        /// A stored value path follows more dereferences than the fixed work limit.
        StoredValueDereferenceLimit => "stored_value_dereference_limit";
        /// An owned transfer output selects array elements.
        TransferOutputSelectsElement => "transfer_output_selects_element";
        /// An owned transfer preservation mask selects array elements.
        PreservationMaskSelectsElement => "preservation_mask_selects_element";
        /// A synchronous cleanup requirement is not a cleanup requirement.
        CleanupRequirementKind => "cleanup_requirement_kind";
        /// A synchronous cleanup call among the cleanup requirements has inputs.
        CleanupCallWithInputs => "cleanup_call_with_inputs";
        /// An output requirement is a cleanup requirement.
        CleanupRequirementOutsideCleanup => "cleanup_requirement_outside_cleanup";
        /// An output requirement requests synchronous cleanup through a result call.
        CleanupCallOutsideCleanup => "cleanup_call_outside_cleanup";
        /// A dependency variable names no definition of an enclosing equation.
        DependencyVariableUnbound => "dependency_variable_unbound";
        /// Result call inputs are not in strictly increasing order of their roots.
        ResultCallInputOrder => "result_call_input_order";
        /// A result call input is rooted outside the receiver and the parameters.
        ResultCallInputRoot => "result_call_input_root";
    }
}

define_interface_rules! {
    /// Rule of package-interface declaration records that structural decoding cannot check.
    DiagnosticInterfaceDeclarationRule {
        /// An execution requirement predicate has arguments.
        ExecutionRequirementArguments => "execution_requirement_arguments";
        /// An execution requirement names a symbol that is not a predicate.
        ExecutionRequirementKind => "execution_requirement_kind";
        /// A callable signature names a type that is not a callable type.
        SignatureTypeNotCallable => "signature_type_not_callable";
        /// A dependency symbol key names a package other than its dependency.
        DependencyKeyPackageMismatch => "dependency_key_package_mismatch";
        /// A receiver names a symbol that is not a receiver parameter.
        ReceiverParameterKind => "receiver_parameter_kind";
        /// A callable parameter names a symbol that is not a callable parameter.
        CallableParameterKind => "callable_parameter_kind";
        /// A predicate parameter names a symbol that is not a predicate parameter.
        PredicateParameterKind => "predicate_parameter_kind";
        /// A trait type member names a symbol that is not a trait type member.
        TraitTypeMemberKind => "trait_type_member_kind";
        /// A trait constant member names a symbol that is not a trait constant member.
        TraitConstantMemberKind => "trait_constant_member_kind";
        /// A parameter belongs to another declaration.
        ParameterOwner => "parameter_owner";
        /// A trait member belongs to another trait than the applied trait.
        TraitMemberOwner => "trait_member_owner";
        /// A trait application names a symbol that is not a trait.
        TraitApplicationNotTrait => "trait_application_not_trait";
        /// A semantic record is not in strictly increasing key order after the previous record.
        RecordOrder => "record_order";
        /// Coherence records are not in strictly increasing order.
        CoherenceOrder => "coherence_order";
        /// Provenance records are not in strictly increasing order.
        ProvenanceOrder => "provenance_order";
        /// A type representation belongs to a declaration that is neither a struct nor a union.
        RepresentationOwnerKind => "representation_owner_kind";
        /// An exported type representation has a contract derived after error recovery.
        RepresentationRecovered => "representation_recovered";
        /// A type representation alignment is not a power of two.
        RepresentationAlignment => "representation_alignment";
        /// A type representation packing is not a power of two.
        RepresentationPacking => "representation_packing";
        /// A type representation that is not a union has a union tag type or union tags.
        UnionTagsOnNonUnion => "union_tags_on_non_union";
        /// A union tag names a symbol that is not a union variant.
        UnionTagVariantKind => "union_tag_variant_kind";
        /// A union tag names a variant of another union.
        UnionTagVariantOwner => "union_tag_variant_owner";
        /// A conditional copy contract has no copy dependencies.
        CopyDependenciesEmpty => "copy_dependencies_empty";
        /// Copy dependencies are not in strictly increasing order.
        CopyDependencyOrder => "copy_dependency_order";
        /// A copy contract that is not conditional has copy dependencies.
        CopyDependenciesWithoutConditionalCopy => "copy_dependencies_without_conditional_copy";
        /// A copy dependency names a symbol that is not a generic type parameter.
        CopyDependencyKind => "copy_dependency_kind";
        /// A copy dependency names a generic parameter of another declaration.
        CopyDependencyOwner => "copy_dependency_owner";
        /// A coherence record lists no implementations.
        CoherenceEmpty => "coherence_empty";
        /// Coherence implementations are not in strictly increasing order.
        CoherenceImplementationOrder => "coherence_implementation_order";
        /// A provenance range starts after it ends.
        ProvenanceRange => "provenance_range";
        /// An exported runtime requirement names a runtime.
        RuntimeRequirementRuntime => "runtime_requirement_runtime";
        /// An exported runtime requirement names runtime roles.
        RuntimeRequirementRoles => "runtime_requirement_roles";
        /// A runtime requirement lists runtime frames without a frame calling convention.
        FramesWithoutFrameAbi => "frames_without_frame_abi";
        /// A runtime requirement names a frame calling convention without runtime frames.
        FrameAbiWithoutFrames => "frame_abi_without_frames";
        /// A union has a structure storage shape.
        StructureShapeOnUnion => "structure_shape_on_union";
        /// A struct has a union storage shape.
        UnionShapeOnStruct => "union_shape_on_struct";
        /// A stored field names a symbol that is not a struct field.
        StorageFieldKind => "storage_field_kind";
        /// A stored union variant names a symbol that is not a union variant.
        StorageVariantKind => "storage_variant_kind";
        /// A stored payload field names a symbol that is not a union payload field.
        StoragePayloadFieldKind => "storage_payload_field_kind";
        /// A storage member belongs to another declaration than its container.
        StorageMemberOwner => "storage_member_owner";
        /// A callable signature belongs to a declaration that is not callable.
        SignatureOwnerNotCallable => "signature_owner_not_callable";
        /// A callable signature and its callable type have different parameter counts.
        SignatureParameterCount => "signature_parameter_count";
        /// A callable signature and its callable type have different result types.
        SignatureResultMismatch => "signature_result_mismatch";
        /// A callable signature lists parameters other than the declared parameters of its callable.
        SignatureParametersMismatch => "signature_parameters_mismatch";
        /// A callable declares more than one receiver parameter.
        ReceiverDuplicate => "receiver_duplicate";
        /// A callable signature receiver differs from the declared receiver parameter.
        ReceiverMismatch => "receiver_mismatch";
        /// A generic declaration belongs to a declaration that cannot take generic arguments.
        GenericOwnerKind => "generic_owner_kind";
        /// A declaration that admits no generic parameters lists generic parameters.
        GenericParametersNotAdmitted => "generic_parameters_not_admitted";
        /// A generic parameter names a symbol that is not a generic parameter.
        GenericParameterKind => "generic_parameter_kind";
        /// A generic parameter belongs to another declaration.
        GenericParameterOwner => "generic_parameter_owner";
        /// A generic declaration lists parameters other than the declared generic parameters.
        GenericParametersMismatch => "generic_parameters_mismatch";
        /// Contract clauses are not in strictly increasing ordinal order.
        ClauseOrder => "clause_order";
        /// Two contract clauses share one ordinal.
        ClauseOrdinalDuplicate => "clause_ordinal_duplicate";
        /// A contract clause that is not static has no predicate.
        ClauseWithoutPredicate => "clause_without_predicate";
        /// An assertion message is not a string constant.
        AssertionMessageNotString => "assertion_message_not_string";
        /// A predicate outside the execution domain uses an execution requirement.
        ExecutionRequirementOutsideExecutionDomain => "execution_requirement_outside_execution_domain";
        /// A predicate in the execution domain uses no execution requirement.
        ExecutionDomainWithoutRequirement => "execution_domain_without_requirement";
        /// A predicate outside the value domain has an assertion.
        AssertionOutsideValueDomain => "assertion_outside_value_domain";
        /// An execution promise promises no properties.
        PromiseWithoutProperties => "promise_without_properties";
        /// Trusted capabilities are not in strictly increasing ordinal order.
        TrustedCapabilityOrder => "trusted_capability_order";
        /// A parameter default names a symbol that is not a callable parameter.
        DefaultParameterKind => "default_parameter_kind";
        /// A parameter default is marked present without a declared default provider.
        DefaultWithoutProvider => "default_without_provider";
        /// A parameter default is marked absent despite a declared default provider.
        ProviderWithoutDefault => "provider_without_default";
        /// A directory entry selects a record that names another owner.
        DirectoryRecordOwner => "directory_record_owner";
        /// An implementation refers to a coherence record that does not list the implementation.
        CoherenceOmitsImplementation => "coherence_omits_implementation";
        /// An implementation lists coherence records other than the records that list the implementation.
        ImplementationCoherenceMismatch => "implementation_coherence_mismatch";
        /// A provenance record names an empty document.
        ProvenanceDocumentEmpty => "provenance_document_empty";
        /// A directory entry places a record in a section that does not hold that record kind.
        DirectoryRecordSection => "directory_record_section";
        /// A directory lists no record for an owner that requires exactly one.
        DirectoryRecordMissing => "directory_record_missing";
        /// A directory lists more than one record of one kind for an owner.
        DirectoryRecordDuplicate => "directory_record_duplicate";
    }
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
    /// Constant value, by table slot.
    ConstantValue(u32),
    /// Captured value of a deferred alternative, by zero-based position.
    Capture(u32),
}

impl DiagnosticInterfaceSemanticSubject {
    /// Returns the stable machine key for this subject kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declaration(_) => "declaration",
            Self::ConstantTerm(_) => "constant_term",
            Self::Type(_) => "type",
            Self::Parameter(_) => "parameter",
            Self::ConstantValue(_) => "constant_value",
            Self::Capture(_) => "capture",
        }
    }

    /// Returns the number of the subject.
    pub const fn slot(self) -> u32 {
        match self {
            Self::Declaration(slot)
            | Self::ConstantTerm(slot)
            | Self::Type(slot)
            | Self::Parameter(slot)
            | Self::ConstantValue(slot)
            | Self::Capture(slot) => slot,
        }
    }
}
