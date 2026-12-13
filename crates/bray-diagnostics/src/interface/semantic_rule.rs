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
        /// A callable signature names an input in its borrows clause that it does not have.
        SignatureBorrowsInput => "signature_borrows_input";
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
        /// A predicate definition was recovered from an error.
        PredicateDefinitionRecovered => "predicate_definition_recovered";
        /// A defined predicate is marked trusted, although its meaning is checked.
        PredicateDefinitionTrusted => "predicate_definition_trusted";
        /// An opaque predicate is not marked trusted, although nothing checks its meaning.
        PredicateDefinitionUntrusted => "predicate_definition_untrusted";
        /// A predicate definition belongs to a declaration whose kind its state does not admit.
        PredicateDefinitionOwnerKind => "predicate_definition_owner_kind";
        /// A predicate signature lists parameters other than the declared predicate parameters.
        PredicateParametersMismatch => "predicate_parameters_mismatch";
        /// A directory entry places a record in a section that does not hold that record kind.
        DirectoryRecordSection => "directory_record_section";
        /// A directory lists no record for an owner that requires exactly one.
        DirectoryRecordMissing => "directory_record_missing";
        /// The directory entries of declaration templates do not name each template record exactly once.
        DirectoryTemplateRecords => "directory_template_records";
        /// A module key belongs to a symbol that is not a package.
        ModuleOwnerNotPackage => "module_owner_not_package";
        /// An external declaration key names a kind that another package cannot declare.
        ExternalDeclarationKind => "external_declaration_kind";
        /// A compiler-known declaration key names a kind that source cannot declare.
        CompilerKnownDeclarationKind => "compiler_known_declaration_kind";
        /// A compiler-known declaration key is not a catalog identifier.
        CompilerKnownKeyNotIdentifier => "compiler_known_key_not_identifier";
        /// A synthesized symbol key has no ordinal although its role numbers its symbols.
        SynthesizedOrdinalRequired => "synthesized_ordinal_required";
        /// A synthesized symbol key has an ordinal although its role names a single symbol.
        SynthesizedOrdinalForbidden => "synthesized_ordinal_forbidden";
        /// A compiler-known reference has more key components than its limit of 256.
        CompilerKnownReferenceDepth => "compiler_known_reference_depth";
        /// A compiler-known reference does not lead to a compiler-known declaration.
        CompilerKnownReferenceRoot => "compiler_known_reference_root";
        /// A constant callable body belongs to a declaration that is not callable.
        ConstantBodyOwnerNotCallable => "constant_body_owner_not_callable";
        /// A module key belongs to a symbol that is not a module.
        ModuleKeyKind => "module_key_kind";
        /// A package key belongs to a symbol that is not a package.
        PackageKeyKind => "package_key_kind";
        /// A package key belongs to a symbol that has a container.
        PackageKeyContainer => "package_key_container";
        /// A synthesized key produces a kind other than the kind of its symbol.
        SynthesizedKeyKind => "synthesized_key_kind";
        /// A directory lists more than one record of one kind for an owner.
        DirectoryRecordDuplicate => "directory_record_duplicate";
    }
}

define_interface_rules! {
    /// Rule of package-interface checked templates that structural decoding cannot check.
    DiagnosticInterfaceTemplateRule {
        /// A declaration template belongs to a declaration whose kind the template kind does not accept.
        TemplateOwnerKind => "template_owner_kind";
        /// Generic constraint templates differ from the declared generic constraints that have predicates.
        ConstraintTemplatesMismatch => "constraint_templates_mismatch";
        /// A declaration template is not in strictly increasing owner, kind and ordinal order after the previous template.
        TemplateOrder => "template_order";
        /// A template that may unwind promises totality.
        UnwindingTotalTemplate => "unwinding_total_template";
        /// A constant-eligible template has storage effects.
        ConstantTemplateEffects => "constant_template_effects";
        /// A constant-eligible template uses capabilities.
        ConstantTemplateCapabilities => "constant_template_capabilities";
        /// A constant-eligible template has trusted obligations.
        ConstantTemplateTrustedObligations => "constant_template_trusted_obligations";
        /// A constant-eligible template has execution requirements.
        ConstantTemplateExecutionRequirements => "constant_template_execution_requirements";
        /// A constant-eligible template enters current-run cancellation.
        ConstantTemplateCancellation => "constant_template_cancellation";
        /// A constant-eligible template has execution properties other than exactly pure and total.
        ConstantTemplateProperties => "constant_template_properties";
        /// A template has no nodes.
        TemplateWithoutNodes => "template_without_nodes";
        /// Template execution properties are not in strictly increasing order.
        TemplatePropertyOrder => "template_property_order";
        /// Template storage effects are not in strictly increasing order.
        TemplateEffectOrder => "template_effect_order";
        /// Template capabilities are not in strictly increasing order.
        TemplateCapabilityOrder => "template_capability_order";
        /// Template trusted obligations are not in strictly increasing order.
        TemplateTrustedObligationOrder => "template_trusted_obligation_order";
        /// Template execution requirements are not in strictly increasing order.
        TemplateExecutionRequirementOrder => "template_execution_requirement_order";
        /// Template lifecycle obligations are not in strictly increasing order.
        TemplateLifecycleObligationOrder => "template_lifecycle_obligation_order";
        /// The implementations that a template relies on are not in strictly increasing order.
        TemplateImplementationEvidenceOrder => "template_implementation_evidence_order";
        /// Two template inputs have the same kind.
        InputKindDuplicate => "input_kind_duplicate";
        /// A template input has a state output outside a constant callable body.
        StateOutputOutsideConstantBody => "state_output_outside_constant_body";
        /// A template input that is neither the receiver nor a parameter has a state output.
        StateOutputInputKind => "state_output_input_kind";
        /// A template input has a state output whose node type differs from the input type.
        StateOutputType => "state_output_type";
        /// A generic type input names a symbol that is not a generic type parameter.
        GenericTypeInputKind => "generic_type_input_kind";
        /// A generic constant input names a symbol that is not a generic constant parameter.
        GenericConstantInputKind => "generic_constant_input_kind";
        /// A template temporary has an initializer of another type.
        TemporaryInitializerType => "temporary_initializer_type";
        /// The template result depends on a binding node outside the construct that binds it.
        ResultUnbound => "result_unbound";
        /// A state-after node reads a node that has no state outputs.
        StateAfterSource => "state_after_source";
        /// A state-after node names a state output that its source node does not have.
        StateAfterOrdinal => "state_after_ordinal";
        /// A conditional state output has a source in neither branch.
        ConditionalStateOutputEmpty => "conditional_state_output_empty";
        /// A variant is applied to a type that is not a named type.
        VariantTypeNotNamed => "variant_type_not_named";
        /// An array transform reads a subject that is not an array.
        ArrayTransformSubjectNotArray => "array_transform_subject_not_array";
        /// A template state output depends on a binding node outside the construct that binds it.
        StateOutputUnbound => "state_output_unbound";
        /// A node with an unsigned value width has a type without an integer representation.
        UnsignedWidthType => "unsigned_width_type";
        /// A call has a different number of argument ordinals than arguments.
        CallOrdinalCount => "call_ordinal_count";
        /// The argument ordinals of a call are not consecutive from zero.
        CallOrdinalGap => "call_ordinal_gap";
        /// Call state inputs are not in strictly increasing order.
        CallStateInputOrder => "call_state_input_order";
        /// A call state input names an ordinal that no argument of the call has.
        CallStateInputArgument => "call_state_input_argument";
        /// A construct node has a type that is not a named type.
        ConstructTypeNotNamed => "construct_type_not_named";
        /// A construct node without a variant names a type that is not a struct.
        ConstructTypeNotStruct => "construct_type_not_struct";
        /// A constructed field names a symbol of another member kind.
        ConstructFieldKind => "construct_field_kind";
        /// A constructed field belongs to another aggregate than the constructed one.
        ConstructFieldOwner => "construct_field_owner";
        /// A construct node names the same field twice.
        ConstructFieldDuplicate => "construct_field_duplicate";
        /// A variant reference names a symbol that is not a union variant.
        VariantReferenceKind => "variant_reference_kind";
        /// A variant reference names a variant that the named type it applies to does not own.
        VariantOwner => "variant_owner";
        /// A constraint dispatch names an owner that cannot take generic arguments.
        ConstraintDispatchOwner => "constraint_dispatch_owner";
        /// A trait default dispatch uses a substitution whose owner is not a trait.
        TraitDispatchNotTrait => "trait_dispatch_not_trait";
        /// A call names a symbol that a template cannot call.
        CallTargetKind => "call_target_kind";
        /// An implementation reference names a symbol that is not an implementation.
        ImplementationReferenceKind => "implementation_reference_kind";
        /// A node has a type other than the value it passes on.
        PassedValueType => "passed_value_type";
        /// A loop, conditional, or postcondition check has a condition whose type is not Boolean.
        ConditionNotBoolean => "condition_not_boolean";
        /// A short-circuit node has a type that is not Boolean.
        ShortCircuitNotBoolean => "short_circuit_not_boolean";
        /// A loop starts at a node that does not come before the loop node.
        LoopStartOrder => "loop_start_order";
        /// A loop has different numbers of bindings, next values and outputs.
        LoopBindingCount => "loop_binding_count";
        /// A loop binds the same node twice.
        LoopBindingDuplicate => "loop_binding_duplicate";
        /// A loop node has a type other than its completed value.
        LoopResultType => "loop_result_type";
        /// A loop that returns early has a type other than the nullable value its body returns.
        LoopReturnType => "loop_return_type";
        /// A loop binding is not a loop value node inside the loop.
        LoopBinding => "loop_binding";
        /// A loop binding has a type other than its next value and its output.
        LoopBindingType => "loop_binding_type";
        /// An update writes a value whose type differs from the updated component.
        UpdateComponentType => "update_component_type";
        /// An update names a component that is not an inline part of its base.
        UpdateComponentPath => "update_component_path";
        /// A borrow node has a borrow kind other than the borrow kind of its type.
        BorrowKind => "borrow_kind";
        /// A borrow node has an operand that cannot reach the borrowed target.
        BorrowTarget => "borrow_target";
        /// A tuple node has a type that is neither a tuple nor a well-formed range.
        TupleTypeShape => "tuple_type_shape";
        /// A tuple node has a different number of elements than its type.
        TupleArity => "tuple_arity";
        /// An aggregate node has an element whose type differs from the element type of its own type.
        ElementType => "element_type";
        /// A node has a type other than the part of its subject that it reads.
        ProjectedValueType => "projected_value_type";
        /// An array transform produces a type that is not an array of its subject's length holding the value type.
        ArrayTransformType => "array_transform_type";
        /// An array transform binds an element that is not an element of its subject.
        ArrayTransformBinding => "array_transform_binding";
        /// An array transform binds its element after its value.
        ArrayTransformBindingOrder => "array_transform_binding_order";
        /// A conditional has state outputs whose branches have different types.
        ConditionalStateOutputType => "conditional_state_output_type";
        /// A predicate definition template has an ordinal other than zero.
        PredicateTemplateOrdinal => "predicate_template_ordinal";
        /// A predicate has a number of definition templates other than its definition state requires.
        PredicateTemplateCount => "predicate_template_count";
        /// A predicate definition template belongs to a declaration without a predicate definition.
        TemplateWithoutPredicate => "template_without_predicate";
        /// A constant callable body holds a template of another kind.
        ConstantBodyTemplateKind => "constant_body_template_kind";
        /// A node refers to a node that does not come before it.
        NodeNotPrior => "node_not_prior";
        /// A borrow node has a type that is not a borrow.
        BorrowTypeNotBorrow => "borrow_type_not_borrow";
        /// A conversion node has a type other than its target.
        ConvertType => "convert_type";
        /// An array node has a type that is not an array.
        ArrayTypeNotArray => "array_type_not_array";
        /// A slice node has a type other than a slice of the element type of its subject.
        SliceType => "slice_type";
    }
}

define_interface_rules! {
    /// Rule of executable template payloads that structural decoding cannot check.
    DiagnosticExecutableTemplateRule {
        /// A frame descriptor describes another protected frame than its unit.
        FrameDescriptorOtherFrame => "frame_descriptor_other_frame";
        /// A panic location names a generated source instead of a stored source file.
        PanicSourceGenerated => "panic_source_generated";
        /// A block lists a value that an operation produces as one of its parameters.
        BlockParameterFromOperation => "block_parameter_from_operation";
        /// An operation names a block parameter as its result.
        OperationResultFromBlock => "operation_result_from_block";
        /// A protected memory operation has an operand whose type its kind does not accept.
        ProtectedMemoryOperandType => "protected_memory_operand_type";
        /// A protected memory operation has a result whose type its kind does not produce.
        ProtectedMemoryResultType => "protected_memory_result_type";
        /// A compare-exchange has a result type that is not a tuple.
        CompareExchangeResultNotTuple => "compare_exchange_result_not_tuple";
        /// A compare-exchange has a result tuple without exactly two elements.
        CompareExchangeResultArity => "compare_exchange_result_arity";
        /// A compare-exchange result's first element is not the exchanged value type.
        CompareExchangeResultValue => "compare_exchange_result_value";
        /// A compare-exchange result's second element is not Boolean.
        CompareExchangeResultFlag => "compare_exchange_result_flag";
        /// A nullable query queries a type that is not nullable.
        NullableQueryTypeNotNullable => "nullable_query_type_not_nullable";
        /// A nullable query has a result type that is not Boolean.
        NullableQueryResultNotBoolean => "nullable_query_result_not_boolean";
        /// A nullable query operand is neither the queried value nor a shared borrow of it.
        NullableQueryOperandType => "nullable_query_operand_type";
        /// Inline assembly has more than 32 operands.
        InlineAssemblyOperandLimit => "inline_assembly_operand_limit";
        /// The inline assembly input group has a type that is neither a tuple nor the unit type.
        InlineAssemblyInputGroupType => "inline_assembly_input_group_type";
        /// The inline assembly output group has a type that is neither a tuple nor the unit type.
        InlineAssemblyOutputGroupType => "inline_assembly_output_group_type";
        /// The inline assembly label group has a type that is neither a tuple nor the unit type.
        InlineAssemblyLabelGroupType => "inline_assembly_label_group_type";
        /// An inline assembly text constant is not a string.
        InlineAssemblyTextConstantKind => "inline_assembly_text_constant_kind";
        /// An inline assembly integer constant is not an integer.
        InlineAssemblyIntegerConstantKind => "inline_assembly_integer_constant_kind";
        /// An inline assembly integer constant does not fit 64 unsigned bits.
        InlineAssemblyIntegerRange => "inline_assembly_integer_range";
        /// An inline assembly operand has a runtime input type other than its element of the input group.
        InlineAssemblyInputType => "inline_assembly_input_type";
        /// An inline assembly operand has an output type other than its element of the output group.
        InlineAssemblyOutputType => "inline_assembly_output_type";
        /// An inline assembly label has a type other than its element of the label group.
        InlineAssemblyLabelType => "inline_assembly_label_type";
        /// An inline assembly constraint list has an empty part.
        InlineAssemblyConstraintEmpty => "inline_assembly_constraint_empty";
        /// An inline assembly constraint lies past the offsets an operand can record.
        InlineAssemblyConstraintLength => "inline_assembly_constraint_length";
        /// An inline assembly operand lacks the input position that its kind requires.
        InlineAssemblyInputMissing => "inline_assembly_input_missing";
        /// An inline assembly operand has an input position that its kind does not take.
        InlineAssemblyInputUnexpected => "inline_assembly_input_unexpected";
        /// An inline assembly operand lacks the runtime input position that its kind requires.
        InlineAssemblyRuntimeInputMissing => "inline_assembly_runtime_input_missing";
        /// An inline assembly operand has a runtime input position that its kind does not take.
        InlineAssemblyRuntimeInputUnexpected => "inline_assembly_runtime_input_unexpected";
        /// An inline assembly operand lacks the output position that its kind requires.
        InlineAssemblyOutputMissing => "inline_assembly_output_missing";
        /// An inline assembly operand has an output position that its kind does not take.
        InlineAssemblyOutputUnexpected => "inline_assembly_output_unexpected";
        /// An inline assembly operand lacks the constant that its kind requires.
        InlineAssemblyConstantMissing => "inline_assembly_constant_missing";
        /// An inline assembly operand has a constant that its kind does not take.
        InlineAssemblyConstantUnexpected => "inline_assembly_constant_unexpected";
        /// An inline assembly operand records a constraint span other than its part of the constraint list.
        InlineAssemblyConstraintSpan => "inline_assembly_constraint_span";
        /// An inline assembly constraint has a modifier without a register class after it.
        InlineAssemblyConstraintMissingClass => "inline_assembly_constraint_missing_class";
        /// An inline assembly register class starts with a modifier character.
        InlineAssemblyConstraintModifierInClass => "inline_assembly_constraint_modifier_in_class";
        /// An inline assembly constraint contains a NUL character.
        InlineAssemblyConstraintNul => "inline_assembly_constraint_nul";
        /// An inline assembly explicit register opens a brace without closing it.
        InlineAssemblyConstraintUnclosedRegister => "inline_assembly_constraint_unclosed_register";
        /// An inline assembly explicit register closes a brace without opening it.
        InlineAssemblyConstraintUnopenedRegister => "inline_assembly_constraint_unopened_register";
        /// An inline assembly explicit register has empty braces.
        InlineAssemblyConstraintEmptyRegister => "inline_assembly_constraint_empty_register";
        /// An inline assembly register name contains a brace.
        InlineAssemblyConstraintBraceInClass => "inline_assembly_constraint_brace_in_class";
        /// An inline assembly output constraint names a reserved class.
        InlineAssemblyConstraintReservedClassOutput => "inline_assembly_constraint_reserved_class_output";
        /// An inline assembly operand has a constraint of another kind than the operand.
        InlineAssemblyConstraintKind => "inline_assembly_constraint_kind";
        /// An inline assembly template contains a NUL character.
        InlineAssemblyTemplateNul => "inline_assembly_template_nul";
        /// An inline assembly template has a placeholder without an operand number.
        InlineAssemblyTemplatePlaceholderNumber => "inline_assembly_template_placeholder_number";
        /// An inline assembly template opens a braced placeholder without closing it.
        InlineAssemblyTemplatePlaceholderUnclosed => "inline_assembly_template_placeholder_unclosed";
        /// An inline assembly template names an operand past the last one.
        InlineAssemblyTemplateOperand => "inline_assembly_template_operand";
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
    /// Inline assembly operand, by zero-based position.
    Operand(u32),
    /// Executable template value, by table slot.
    Value(u32),
    /// Executable template operation, by table slot.
    Operation(u32),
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
            Self::Operand(_) => "operand",
            Self::Value(_) => "value",
            Self::Operation(_) => "operation",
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
            | Self::Capture(slot)
            | Self::Operand(slot)
            | Self::Value(slot)
            | Self::Operation(slot) => slot,
        }
    }
}
