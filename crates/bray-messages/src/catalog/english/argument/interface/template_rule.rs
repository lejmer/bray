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
        Rule::CallStateInputArgument => "names a call state input that is not a state argument of the call",
        Rule::ConstructTypeNotNamed => "gives a construct node a type that is not a named type",
        Rule::ConstructTypeNotStruct => "constructs a struct value from a named type that is not a struct",
        Rule::ConstructFieldKind => "names a constructed field through a symbol of another member kind",
        Rule::ConstructFieldOwner => "names a constructed field that the constructed aggregate does not own",
        Rule::ConstructFieldDuplicate => "names the same constructed field twice",
        Rule::VariantReferenceKind => "names a variant through a symbol that is not a union variant",
        Rule::VariantOwner => "names a variant that the union of the subject does not own",
        Rule::ConstraintDispatchOwner => "dispatches through a constraint whose owner cannot take generic arguments",
        Rule::TraitDispatchNotTrait => "dispatches through a substitution whose owner is not a trait",
        Rule::CallTargetKind => "calls a symbol that a template cannot call",
        Rule::ImplementationReferenceKind => "names an implementation through a symbol that is not an implementation",
        Rule::PredicateTemplateOrdinal => "gives a predicate definition template an ordinal other than zero",
        Rule::PredicateTemplateCount => {
            "gives a predicate a number of definition templates that its definition state does not allow"
        }
        Rule::TemplateWithoutPredicate => {
            "gives a predicate definition template to a declaration without a predicate definition"
        }
        Rule::NodeNotPrior => "refers to a node that does not come before the referring node",
        Rule::LoopValueType => "gives a loop value node a type other than its initial value",
        Rule::LoopShape => "gives a loop node bindings, a condition, a body and a type that do not agree",
        Rule::StateAfterType => "gives a state-after node a type other than the state output it reads",
        Rule::UpdateShape => "gives an update node a subject, a base, a component and a value that do not agree",
        Rule::SnapshotType => "gives a snapshot node a type other than its value",
        Rule::SequenceType => "gives a sequence node a type other than its value",
        Rule::InputType => "gives an input node a type other than its input",
        Rule::UnaryType => "gives a unary node a type other than its operand",
        Rule::MachineUnaryType => "gives a machine unary node a type other than its operand",
        Rule::BorrowTypeNotBorrow => "gives a borrow node a type that is not a borrow",
        Rule::BorrowType => "gives a borrow node a borrow kind and target that its operand cannot produce",
        Rule::ConvertType => "gives a conversion node a type other than its target",
        Rule::TupleType => "gives a tuple node a type other than the tuple of its elements",
        Rule::ArrayElementType => "gives an array element node a type other than the element type of its subject",
        Rule::ArrayTransformShape => {
            "gives an array transform node a subject, an element binding and a value that do not agree"
        }
        Rule::RepeatedArrayType => "gives a repeated array node an element type other than its value",
        Rule::ArrayTypeNotArray => "gives an array node a type that is not an array",
        Rule::ArrayType => "gives an array node an element type that differs from one of its elements",
        Rule::IndexType => "gives an index node a type other than the element type of its subject",
        Rule::SliceType => "gives a slice node a type other than a slice of the element type of its subject",
        Rule::ConditionalType => {
            "gives a conditional node a condition, branches and state outputs that do not agree with its type"
        }
        Rule::PostconditionCheckType => {
            "gives a postcondition check node a condition and a value that do not agree with its type"
        }
        Rule::ShortCircuitType => {
            "gives a short-circuit node operands and a type that are not all the same Boolean type"
        }
        Rule::NullableValueType => "gives a nullable value node a type other than the value type of its subject",
        Rule::TupleElementType => "gives a tuple element node a type other than the selected element of its subject",
        Rule::TemporaryType => "gives a temporary node a type other than its temporary",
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
