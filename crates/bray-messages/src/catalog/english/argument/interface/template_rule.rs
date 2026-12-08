use bray_diagnostics::DiagnosticInterfaceTemplateRule as Rule;

/// Returns the English predicate for a broken package-interface template rule.
///
/// The phrase follows the validation context, such as "package-interface declaration template record 0 gives a template
/// no nodes".
pub(super) const fn format_english_interface_template_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::TemplateOwnerKind => "gives a declaration template an owner whose kind the template kind does not accept",
        Rule::ConstraintTemplatesMismatch => {
            "lists generic constraint templates that differ from the declared generic constraints"
        }
        Rule::TemplateOrder => {
            "is not in strictly increasing owner, kind and ordinal order after the previous template"
        }
        Rule::UnwindingTotalTemplate => "lets a template that promises totality unwind",
        Rule::ConstantTemplateEffects => "gives a constant-eligible template storage effects",
        Rule::ConstantTemplateCapabilities => "gives a constant-eligible template capabilities",
        Rule::ConstantTemplateTrustedObligations => "gives a constant-eligible template trusted obligations",
        Rule::ConstantTemplateExecutionRequirements => "gives a constant-eligible template execution requirements",
        Rule::ConstantTemplateCancellation => "lets a constant-eligible template enter current-run cancellation",
        Rule::ConstantTemplateProperties => {
            "gives a constant-eligible template execution properties other than exactly pure and total"
        }
        Rule::TemplateWithoutNodes => "gives a template no nodes",
        Rule::TemplatePropertyOrder => "lists template execution properties out of strictly increasing order",
        Rule::TemplateEffectOrder => "lists template storage effects out of strictly increasing order",
        Rule::TemplateCapabilityOrder => "lists template capabilities out of strictly increasing order",
        Rule::TemplateTrustedObligationOrder => "lists template trusted obligations out of strictly increasing order",
        Rule::TemplateExecutionRequirementOrder => {
            "lists template execution requirements out of strictly increasing order"
        }
        Rule::TemplateLifecycleObligationOrder => {
            "lists template lifecycle obligations out of strictly increasing order"
        }
        Rule::TemplateImplementationEvidenceOrder => {
            "lists the implementations that a template relies on out of strictly increasing order"
        }
        Rule::InputKindDuplicate => "gives two template inputs the same kind",
        Rule::StateOutputOutsideConstantBody => {
            "gives a template input a state output outside a constant callable body"
        }
        Rule::StateOutputInputKind => {
            "gives a state output to a template input that is neither the receiver nor a parameter"
        }
        Rule::StateOutputType => "gives a template input a state output whose node type differs from the input type",
        Rule::GenericTypeInputKind => {
            "names a generic type input through a symbol that is not a generic type parameter"
        }
        Rule::GenericConstantInputKind => {
            "names a generic constant input through a symbol that is not a generic constant parameter"
        }
        Rule::TemporaryInitializerType => "initializes a template temporary with a node of another type",
        Rule::ResultUnbound => "makes the template result depend on a binding node outside the construct that binds it",
        Rule::StateOutputUnbound => {
            "makes a template state output depend on a binding node outside the construct that binds it"
        }
        Rule::UnsignedWidthType => "gives an unsigned value width to a node whose type has no integer representation",
        Rule::CallOrdinalCount => "gives a call a different number of argument ordinals than arguments",
        Rule::CallOrdinalGap => "gives a call argument ordinals that are not consecutive from zero",
        Rule::CallStateInputOrder => "lists call state inputs out of strictly increasing order",
        Rule::CallStateInputArgument => "names a call state input ordinal that no argument of the call has",
        Rule::ConstructTypeNotNamed => "gives a construct node a type that is not a named type",
        Rule::ConstructTypeNotStruct => "constructs a struct value from a named type that is not a struct",
        Rule::ConstructFieldKind => "names a constructed field through a symbol of another member kind",
        Rule::ConstructFieldOwner => "names a constructed field that the constructed aggregate does not own",
        Rule::ConstructFieldDuplicate => "names the same constructed field twice",
        Rule::VariantReferenceKind => "names a variant through a symbol that is not a union variant",
        Rule::VariantOwner => "names a variant that the named type it applies to does not own",
        Rule::ConstraintDispatchOwner => "dispatches through a constraint whose owner cannot take generic arguments",
        Rule::TraitDispatchNotTrait => "dispatches through a substitution whose owner is not a trait",
        Rule::CallTargetKind => "calls a symbol that a template cannot call",
        Rule::ImplementationReferenceKind => "names an implementation through a symbol that is not an implementation",
        Rule::PassedValueType => "gives a node a type other than the value it passes on",
        Rule::ConditionNotBoolean => "gives a condition a type that is not Boolean",
        Rule::ShortCircuitNotBoolean => "gives a short-circuit node a type that is not Boolean",
        Rule::LoopStartOrder => "starts a loop at a node that does not come before the loop node",
        Rule::LoopBindingCount => "gives a loop different numbers of bindings, next values and outputs",
        Rule::LoopBindingDuplicate => "binds the same node twice in one loop",
        Rule::LoopResultType => "gives a loop node a type other than its completed value",
        Rule::LoopReturnType => {
            "gives an early-returning loop node a type other than the nullable value its body returns"
        }
        Rule::LoopBinding => "binds a loop to a node that is not a loop value inside the loop",
        Rule::LoopBindingType => "gives a loop binding a type that differs from its next value and its output",
        Rule::UpdateComponentType => "writes an update value whose type differs from the updated component",
        Rule::UpdateComponentPath => "updates a component that is not an inline part of its base",
        Rule::BorrowKind => "gives a borrow node a borrow kind other than the borrow kind of its type",
        Rule::BorrowTarget => "borrows an operand that cannot reach the borrowed target",
        Rule::TupleTypeShape => "gives a tuple node a type that is neither a tuple nor a well-formed range",
        Rule::TupleArity => "gives a tuple node a different number of elements than its type",
        Rule::ElementType => {
            "gives an aggregate node an element whose type differs from the element type of its own type"
        }
        Rule::ProjectedValueType => "gives a node a type other than the part of its subject that it reads",
        Rule::ArrayTransformType => {
            "transforms an array into a type that is not an array of the same length holding the value type"
        }
        Rule::ArrayTransformBinding => "binds an array transform to a node that is not an element of its subject",
        Rule::ArrayTransformBindingOrder => "binds an array transform element after the transformed value",
        Rule::ConditionalStateOutputType => "gives a conditional state outputs whose branches have different types",
        Rule::StateAfterSource => "reads the state after a node that has no state outputs",
        Rule::StateAfterOrdinal => "reads a state output that its source node does not have",
        Rule::ConditionalStateOutputEmpty => "gives a conditional state output a source in neither branch",
        Rule::VariantTypeNotNamed => "applies a variant to a type that is not a named type",
        Rule::ArrayTransformSubjectNotArray => "transforms a subject that is not an array",
        Rule::PredicateTemplateOrdinal => "gives a predicate definition template an ordinal other than zero",
        Rule::PredicateTemplateCount => {
            "gives a predicate a number of definition templates that its definition state does not allow"
        }
        Rule::TemplateWithoutPredicate => {
            "gives a predicate definition template to a declaration without a predicate definition"
        }
        Rule::ConstantBodyTemplateKind => "holds a template of another kind in a constant callable body",
        Rule::NodeNotPrior => "refers to a node that does not come before the referring node",
        Rule::BorrowTypeNotBorrow => "gives a borrow node a type that is not a borrow",
        Rule::ConvertType => "gives a conversion node a type other than its target",
        Rule::ArrayTypeNotArray => "gives an array node a type that is not an array",
        Rule::SliceType => "gives a slice node a type other than a slice of the element type of its subject",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticInterfaceTemplateRule;

    use super::format_english_interface_template_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_distinct_plain_english() {
        let mut phrases = BTreeSet::new();

        for rule in DiagnosticInterfaceTemplateRule::ALL {
            let phrase = format_english_interface_template_rule(*rule);
            let message = format!("package-interface declaration template record 0 {phrase}");

            assert!(!phrase.is_empty(), "{rule:?}");
            assert!(phrases.insert(phrase), "{rule:?} repeats another phrase: {phrase}");
            assert!(!phrase.split(' ').any(|word| word == "or"), "{rule:?}: {message}");
            assert!(!message.contains(['_', ';', '—']), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
