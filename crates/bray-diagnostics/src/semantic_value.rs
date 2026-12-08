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
    /// A checked template node proves an unsigned value width above 64 bits.
    TemplateIntegerWidth => "template_integer_width";
    /// Members of a set are not in strictly increasing order.
    SetOrder => "set_order";
}
