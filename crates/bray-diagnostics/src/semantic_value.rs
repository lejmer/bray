macro_rules! define_semantic_value_defects {
    ($($(#[$documentation:meta])* $defect:ident => $key:literal;)+) => {
        /// Exact reason why decoded plain data is not a valid semantic value.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticSemanticValueDefect {
            $($(#[$documentation])* $defect,)+
        }

        impl DiagnosticSemanticValueDefect {
            /// Every defect in stable order.
            pub const ALL: &'static [Self] = &[$(Self::$defect,)+];

            /// Returns the stable key of this defect.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$defect => $key,)+
                }
            }
        }
    };
}

define_semantic_value_defects! {
    /// A character code is not a Unicode scalar value.
    CharacterCodePoint => "character_code_point";
    /// A nonzero integer does not fit its width.
    NonZeroIntegerRange => "nonzero_integer_range";
    /// A nonzero integer is zero.
    NonZeroIntegerZero => "nonzero_integer_zero";
    /// An integer constant magnitude starts with a zero byte.
    IntegerLeadingZero => "integer_leading_zero";
    /// A negative integer constant has a zero magnitude.
    IntegerNegativeZero => "integer_negative_zero";
    /// A real constant has a byte length other than 2, 4, 8 or 16.
    RealConstantWidth => "real_constant_width";
    /// A symbol name is empty.
    EmptySymbolName => "empty_symbol_name";
    /// A target identity is empty.
    EmptyTargetIdentity => "empty_target_identity";
    /// Support owners are not in strictly increasing order.
    SupportOwnerOrder => "support_owner_order";
    /// Support addresses are not in strictly increasing order of their conditions.
    SupportAddressOrder => "support_address_order";
    /// The owners of one support address are not in strictly increasing order.
    SupportAddressOwnerOrder => "support_address_owner_order";
    /// Preservation selectors are not in strictly increasing order.
    PreservationSelectorOrder => "preservation_selector_order";
    /// A preservation entry repeats its parent's default and has no children.
    PreservationRedundantEntry => "preservation_redundant_entry";
    /// A constant value is a recovery value, an address or a borrowed value, which a package interface cannot hold.
    ConstantValueNotPortable => "constant_value_not_portable";
    /// A type is a recovery type or an exact integer intermediate, which a package interface cannot hold.
    TypeNotPortable => "type_not_portable";
    /// A dependency subject projects from an implementation requirement.
    RequirementSubjectProjection => "requirement_subject_projection";
    /// The possible effects of a dependency contract differ from the effects of its outcomes.
    EffectEnvelope => "effect_envelope";
    /// A reference without an input origin claims exact provenance.
    ReferenceExactProvenance => "reference_exact_provenance";
    /// A reference to an empty or payload-free origin does not list alternatives.
    ReferenceAlternativesProvenance => "reference_alternatives_provenance";
    /// A reference to an allocation is not an address.
    ReferenceAllocationKind => "reference_allocation_kind";
    /// A reference without an input origin dereferences its target.
    ReferenceDereference => "reference_dereference";
    /// A reference without an input or allocation origin projects its target.
    ReferenceTargetProjection => "reference_target_projection";
    /// A callable contract clause has a different role than its list.
    ContractClauseRole => "contract_clause_role";
    /// Callable phase behaviors keep different predicates than the declared clauses.
    ContractPhasePredicates => "contract_phase_predicates";
    /// A layout alignment is not a power of two.
    LayoutAlignment => "layout_alignment";
    /// A layout size is not a multiple of its alignment.
    LayoutSize => "layout_size";
    /// A bit width is not a whole number of bytes.
    NotWholeBytes => "not_whole_bytes";
    /// The target name property differs from the target identity.
    TargetIdentityNameMismatch => "target_identity_name_mismatch";
    /// The target architecture property differs from the target machine.
    TargetArchitectureMismatch => "target_architecture_mismatch";
    /// The pointer bits property differs from the target machine.
    TargetPointerBitsMismatch => "target_pointer_bits_mismatch";
    /// The pointer bytes property differs from the target machine.
    TargetPointerBytesMismatch => "target_pointer_bytes_mismatch";
    /// The little-endian property differs from the target machine.
    TargetLittleEndianMismatch => "target_little_endian_mismatch";
    /// The big-endian property differs from the target machine.
    TargetBigEndianMismatch => "target_big_endian_mismatch";
    /// An alignment is not a power of two.
    NotPowerOfTwo => "not_power_of_two";
    /// A checked template node proves an unsigned value width above 64 bits.
    TemplateIntegerWidth => "template_integer_width";
    /// Members of a set are not in strictly increasing order.
    SetOrder => "set_order";
    /// A group of simultaneous ownership mappings directly contains another such group.
    OwnershipAllNested => "ownership_all_nested";
    /// A group of simultaneous ownership mappings holds exactly one mapping.
    OwnershipAllSingle => "ownership_all_single";
    /// A choice of ownership layouts directly contains another choice.
    OwnershipChoiceNested => "ownership_choice_nested";
    /// A choice of ownership layouts has no alternatives.
    OwnershipChoiceEmpty => "ownership_choice_empty";
    /// A choice of ownership layouts has exactly one alternative.
    OwnershipChoiceSingle => "ownership_choice_single";
    /// An ownership condition guards a choice instead of each alternative.
    OwnershipCaseOverChoice => "ownership_case_over_choice";
    /// Nested ownership conditions are not in increasing order from the outside in.
    OwnershipCaseOrder => "ownership_case_order";
    /// An ownership condition directly guards the same condition again.
    OwnershipCaseRepeated => "ownership_case_repeated";
    /// An ordered retirement lists no discharges.
    RetirementWithoutDischarges => "retirement_without_discharges";
    /// An ordered retirement retires through a route that is not an addressed retirement.
    RetirementNotAddressed => "retirement_not_addressed";
    /// An ordered retirement lists a discharge that is not an addressed discharge of a typed cell.
    RetiredDischargeNotAddressed => "retired_discharge_not_addressed";
    /// A direct disposal has no addressed route.
    UnaddressedDirectDisposal => "unaddressed_direct_disposal";
    /// An indirect disposal has no addressed route.
    UnaddressedIndirectDisposal => "unaddressed_indirect_disposal";
    /// A direct discharge has no addressed route.
    UnaddressedDirectDischarge => "unaddressed_direct_discharge";
    /// An indirect discharge has no addressed route.
    UnaddressedIndirectDischarge => "unaddressed_indirect_discharge";
    /// A direct disposal of captured values has an addressed route.
    AddressedDirectCapturedDisposal => "addressed_direct_captured_disposal";
    /// An indirect disposal of captured values has an addressed route.
    AddressedIndirectCapturedDisposal => "addressed_indirect_captured_disposal";
    /// An unbounded mutation disposes captured values.
    UnboundedCapturedDisposal => "unbounded_captured_disposal";
    /// An unbounded mutation discharges a typed cell.
    UnboundedDischarge => "unbounded_discharge";
    /// The read positions of an indirect effect are not in increasing order.
    IndirectReadOrder => "indirect_read_order";
    /// An indirect effect reads at a position past its projections.
    IndirectReadPastProjections => "indirect_read_past_projections";
    /// A pending invocation binds an input through a route that is not indirect.
    InvocationRouteNotIndirect => "invocation_route_not_indirect";
    /// An outcome records a cell change that is not an addressed replacement or discharge of a typed cell.
    CellChangeKind => "cell_change_kind";
    /// The possible effects of a dependency contract include a definite discharge.
    PossibleEffectDischarge => "possible_effect_discharge";
}
