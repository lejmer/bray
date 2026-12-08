use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;

/// Returns the English phrase for a semantic value defect.
///
/// The phrase follows the field that holds the value, such as "executable template has semantic value
/// with an empty symbol name".
pub(super) const fn format_english_semantic_value_defect(defect: Defect) -> &'static str {
    match defect {
        Defect::CharacterCodePoint => "with a character code that is not a Unicode scalar value",
        Defect::NonZeroIntegerRange => "with a nonzero integer that does not fit its width",
        Defect::NonZeroIntegerZero => "with a nonzero integer that is zero",
        Defect::IntegerLeadingZero => "with an integer constant whose magnitude starts with a zero byte",
        Defect::IntegerNegativeZero => "with a negative integer constant whose magnitude is zero",
        Defect::RealConstantWidth => "with a real constant whose byte length is not 2, 4, 8 or 16",
        Defect::EmptySymbolName => "with an empty symbol name",
        Defect::EmptyTargetIdentity => "with an empty target identity",
        Defect::SupportOwnerOrder => "with support owners that are not in strictly increasing order",
        Defect::SupportAddressOrder => {
            "with support addresses that are not in strictly increasing order of their conditions"
        }
        Defect::SupportAddressOwnerOrder => "with support address owners that are not in strictly increasing order",
        Defect::PreservationSelectorOrder => "with preservation selectors that are not in strictly increasing order",
        Defect::PreservationRedundantEntry => {
            "with a preservation entry that repeats its parent's default and has no children"
        }
        Defect::ConstantValueNotPortable => "with a constant value that only exists inside one compilation",
        Defect::TypeNotPortable => "with a type that only exists inside one compilation",
        Defect::RequirementSubjectProjection => {
            "with a dependency subject that projects from an implementation requirement"
        }
        Defect::EffectEnvelope => "with possible effects that differ from the effects of its outcomes",
        Defect::ReferenceExactProvenance => "with a reference that claims exact provenance without an input origin",
        Defect::ReferenceAlternativesProvenance => {
            "with a reference to an empty or payload-free origin whose provenance is not a set of alternatives"
        }
        Defect::ReferenceAllocationKind => "with a reference to an allocation that is not an address",
        Defect::ReferenceDereference => "with a reference that dereferences its target without an input origin",
        Defect::ReferenceTargetProjection => {
            "with a reference that projects its target without an input or allocation origin"
        }
        Defect::ContractClauseRole => "with a callable contract clause whose role differs from its list",
        Defect::ContractPhasePredicates => "with phase behaviors whose predicates differ from the declared clauses",
        Defect::LayoutAlignment => "with a layout alignment that is not a power of two",
        Defect::TemplateIntegerWidth => "with an unsigned value width above 64 bits",
        Defect::SetOrder => "with set members that are not in strictly increasing order",
        Defect::LayoutSize => "with a layout size that is not a multiple of its alignment",
        Defect::OwnershipAllNested => {
            "with a group of simultaneous ownership mappings directly inside another such group"
        }
        Defect::OwnershipAllSingle => "with a group of simultaneous ownership mappings that holds exactly one mapping",
        Defect::OwnershipChoiceNested => "with a choice of ownership layouts directly inside another choice",
        Defect::OwnershipChoiceEmpty => "with a choice of ownership layouts that has no alternatives",
        Defect::OwnershipChoiceSingle => "with a choice of ownership layouts that has exactly one alternative",
        Defect::OwnershipCaseOverChoice => {
            "with an ownership condition that guards a choice instead of each of its alternatives"
        }
        Defect::OwnershipCaseOrder => {
            "with nested ownership conditions that are not in increasing order from the outside in"
        }
        Defect::OwnershipCaseRepeated => "with an ownership condition that directly guards the same condition again",
        Defect::RetirementWithoutDischarges => "with an ordered retirement that lists no discharges",
        Defect::RetirementNotAddressed => "with an ordered retirement whose retirement is not an addressed retirement",
        Defect::RetiredDischargeNotAddressed => {
            "with an ordered retirement that lists a discharge that is not an addressed discharge of a typed cell"
        }
        Defect::UnaddressedDisposal => "with a direct or indirect disposal that has no addressed route",
        Defect::UnaddressedDischarge => "with a direct or indirect discharge that has no addressed route",
        Defect::AddressedCapturedDisposal => {
            "with a direct or indirect disposal of captured values that has an addressed route"
        }
        Defect::UnboundedCapturedDisposal => "with an unbounded mutation that disposes captured values",
        Defect::UnboundedDischarge => "with an unbounded mutation that discharges a typed cell",
        Defect::IndirectReadOrder => "with an indirect effect whose read positions are not in increasing order",
        Defect::IndirectReadPastProjections => "with an indirect effect that reads at a position past its projections",
        Defect::InvocationRouteNotIndirect => {
            "with a pending invocation that binds an input through a route that is not indirect"
        }
        Defect::CellChangeKind => {
            "with an outcome cell change that is not an addressed replacement or discharge of a typed cell"
        }
        Defect::PossibleEffectDischarge => "with possible effects that include a definite discharge",
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticSemanticValueDefect;

    use super::format_english_semantic_value_defect;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_defect_renders_as_plain_english() {
        for defect in DiagnosticSemanticValueDefect::ALL {
            let message = format!(
                "executable template has semantic value {}",
                format_english_semantic_value_defect(*defect)
            );

            assert!(!message.contains(['_', ';', '—']), "{defect:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{defect:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{defect:?}: {message}");
        }
    }
}
