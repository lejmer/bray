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
        Rule::PanicSourceGenerated => "names a generated source instead of a stored source file in a panic location",
        Rule::BlockParameterFromOperation => "lists a value that an operation produces as a block parameter",
        Rule::OperationResultFromBlock => "names a block parameter as the result of an operation",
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
        Rule::InlineAssemblyInputGroupType => {
            "gives the inline assembly input group a type that is neither a tuple nor the unit type"
        }
        Rule::InlineAssemblyOutputGroupType => {
            "gives the inline assembly output group a type that is neither a tuple nor the unit type"
        }
        Rule::InlineAssemblyLabelGroupType => {
            "gives the inline assembly label group a type that is neither a tuple nor the unit type"
        }
        Rule::InlineAssemblyTextConstantKind => "gives inline assembly a text constant that is not a string",
        Rule::InlineAssemblyIntegerConstantKind => "gives inline assembly an integer constant that is not an integer",
        Rule::InlineAssemblyIntegerRange => {
            "gives inline assembly an integer constant that does not fit 64 unsigned bits"
        }
        Rule::InlineAssemblyInputType => {
            "gives an inline assembly operand a runtime input type other than its element of the input group"
        }
        Rule::InlineAssemblyOutputType => {
            "gives an inline assembly operand an output type other than its element of the output group"
        }
        Rule::InlineAssemblyLabelType => {
            "gives an inline assembly label a type other than its element of the label group"
        }
        Rule::InlineAssemblyConstraintEmpty => "gives inline assembly a constraint list with an empty part",
        Rule::InlineAssemblyConstraintLength => {
            "places an inline assembly constraint past the offsets an operand can record"
        }
        Rule::InlineAssemblyInputMissing => {
            "leaves out the input position of an inline assembly operand whose kind requires one"
        }
        Rule::InlineAssemblyInputUnexpected => {
            "gives an input position to an inline assembly operand whose kind takes none"
        }
        Rule::InlineAssemblyRuntimeInputMissing => {
            "leaves out the runtime input position of an inline assembly operand whose kind requires one"
        }
        Rule::InlineAssemblyRuntimeInputUnexpected => {
            "gives a runtime input position to an inline assembly operand whose kind takes none"
        }
        Rule::InlineAssemblyOutputMissing => {
            "leaves out the output position of an inline assembly operand whose kind requires one"
        }
        Rule::InlineAssemblyOutputUnexpected => {
            "gives an output position to an inline assembly operand whose kind takes none"
        }
        Rule::InlineAssemblyConstantMissing => {
            "leaves out the constant of an inline assembly operand whose kind requires one"
        }
        Rule::InlineAssemblyConstantUnexpected => {
            "gives a constant to an inline assembly operand whose kind takes none"
        }
        Rule::InlineAssemblyConstraintSpan => {
            "records an inline assembly constraint span other than the operand's part of the constraint list"
        }
        Rule::InlineAssemblyConstraintMissingClass => {
            "gives an inline assembly operand a constraint modifier without a register class"
        }
        Rule::InlineAssemblyConstraintModifierInClass => {
            "starts an inline assembly register class with a modifier character"
        }
        Rule::InlineAssemblyConstraintNul => "puts a NUL character in an inline assembly constraint",
        Rule::InlineAssemblyConstraintUnclosedRegister => {
            "opens an inline assembly explicit register with a brace without closing it"
        }
        Rule::InlineAssemblyConstraintUnopenedRegister => {
            "closes an inline assembly explicit register with a brace without opening it"
        }
        Rule::InlineAssemblyConstraintEmptyRegister => {
            "leaves the braces of an inline assembly explicit register empty"
        }
        Rule::InlineAssemblyConstraintBraceInClass => "puts a stray brace inside an inline assembly constraint name",
        Rule::InlineAssemblyConstraintReservedClassOutput => {
            "gives an inline assembly output constraint a reserved class"
        }
        Rule::InlineAssemblyConstraintKind => {
            "gives an inline assembly operand a constraint of another kind than the operand"
        }
        Rule::InlineAssemblyTemplateNul => "puts a NUL character in an inline assembly template",
        Rule::InlineAssemblyTemplatePlaceholderNumber => {
            "writes an inline assembly template placeholder without an operand number"
        }
        Rule::InlineAssemblyTemplatePlaceholderUnclosed => {
            "opens a braced inline assembly template placeholder without closing it"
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
