use bray_diagnostics::DiagnosticExecutableTemplateRule as Rule;

/// Returns the English predicate for a broken executable template rule.
///
/// The phrase follows the validation context, such as "executable template gives inline assembly more than 32
/// operands".
pub(super) const fn format_english_executable_template_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::FrameDescriptorOtherFrame => {
            "attaches a protected frame layout that describes another protected frame than its own"
        }
        Rule::ProtectedMemoryOperandCount => {
            "gives a protected memory operation a number of operands that its kind does not take"
        }
        Rule::ProtectedMemoryOperandType => {
            "gives a protected memory operation an operand whose type its kind does not accept"
        }
        Rule::ProtectedMemoryResultType => {
            "gives a protected memory operation a result whose type its kind does not produce"
        }
        Rule::CompareExchangeResultNotTuple => "gives a compare-exchange a result type that is not a tuple",
        Rule::CompareExchangeResultArity => "gives a compare-exchange a result tuple without exactly two elements",
        Rule::CompareExchangeResultValue => {
            "gives a compare-exchange a result whose first element is not the exchanged value type"
        }
        Rule::CompareExchangeResultFlag => "gives a compare-exchange a result whose second element is not Boolean",
        Rule::NullableQueryTypeNotNullable => "gives a nullable test a tested type that is not nullable",
        Rule::NullableQueryResultNotBoolean => "gives a nullable test a result type that is not Boolean",
        Rule::NullableQueryOperandType => {
            "gives a nullable test an operand that is neither the tested value nor a shared borrow of it"
        }
        Rule::InlineAssemblyOperandLimit => "gives inline assembly more than 32 operands",
        Rule::InlineAssemblyValueGroupType => {
            "gives an inline assembly operand group a type that is neither a tuple nor the unit type"
        }
        Rule::InlineAssemblyIntegerRange => {
            "gives inline assembly an integer constant that does not fit 64 unsigned bits"
        }
        Rule::InlineAssemblyOperandType => {
            "gives an inline assembly operand a type other than the matching element of its operand group"
        }
        Rule::InlineAssemblyOperandSlots => {
            "gives inline assembly an operand count that does not match its filled operand slots"
        }
        Rule::InlineAssemblyConstraintEmpty => "gives inline assembly a constraint list with an empty part",
        Rule::InlineAssemblyConstraintLength => {
            "places an inline assembly constraint past the offsets an operand can record"
        }
        Rule::InlineAssemblyOperandFields => {
            "gives an inline assembly operand input, output, constant and symbol parts that its kind does not take"
        }
        Rule::InlineAssemblyConstraintSpan => {
            "records an inline assembly constraint span other than the operand's part of the constraint list"
        }
        Rule::InlineAssemblyConstraintUnknown => {
            "gives an inline assembly operand a constraint that is not a known constraint"
        }
        Rule::InlineAssemblyConstraintKind => {
            "gives an inline assembly operand a constraint of another kind than the operand"
        }
        Rule::InlineAssemblyOrdinalGap => "numbers inline assembly inputs, runtime inputs and outputs with a gap",
        Rule::InlineAssemblyTemplateNul => "puts a NUL character in an inline assembly template",
        Rule::InlineAssemblyTemplatePlaceholder => {
            "writes an inline assembly template placeholder without an operand number"
        }
        Rule::InlineAssemblyTemplateOperand => "names an operand past the last one in an inline assembly template",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticExecutableTemplateRule;

    use super::format_english_executable_template_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_distinct_plain_english() {
        let mut phrases = BTreeSet::new();

        for rule in DiagnosticExecutableTemplateRule::ALL {
            let phrase = format_english_executable_template_rule(*rule);
            let message = format!("executable template {phrase}");

            assert!(!phrase.is_empty(), "{rule:?}");
            assert!(phrases.insert(phrase), "{rule:?} repeats another phrase: {phrase}");
            assert!(!phrase.split(' ').any(|word| word == "or"), "{rule:?}: {message}");
            assert!(!message.contains(['_', ';', '—']), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
