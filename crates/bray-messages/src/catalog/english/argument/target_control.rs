use bray_diagnostics::{DiagnosticTargetControlProblem as Problem, DiagnosticTargetControlRequirement as Requirement};

use super::source::format_english_quoted_code;

/// Returns the English phrase for a target-control rule that an operation in source breaks.
pub(super) fn format_english_target_control_problem(problem: &Problem) -> String {
    let code = |snippet: &bray_diagnostics::DiagnosticSnippet| format_english_quoted_code(snippet.bounded());

    match problem {
        Problem::NotLiteral { parameter } => format!(
            "the {} argument is not a compile-time literal",
            format_english_quoted_code(parameter.source_name())
        ),
        Problem::RelaxedFence => {
            format!("a fence cannot use the {} memory order", format_english_quoted_code("Relaxed"))
        }
        Problem::FenceOrderNotWrittenInPlace => format!(
            "the {} argument is not a {} variant written in place",
            format_english_quoted_code("order"),
            format_english_quoted_code("MemoryOrder")
        ),
        Problem::UnknownOptionBits { bits } => {
            format!("the options set bits {bits:#x} outside the known option bits 0xf")
        }
        Problem::UnwindOption => String::from("assembly cannot unwind, so the options cannot set bit 0x8"),
        Problem::PureDivergingAssembly => String::from("diverging assembly cannot set the pure option"),
        Problem::PureMemoryClobber { clobber } => format!("pure assembly cannot clobber {}", code(clobber)),
        Problem::EmptyClobberAbi { clobber } => {
            format!("clobber {} names no ABI after its 'abi:' prefix", code(clobber))
        }
        Problem::EmptyListEntry { list } => {
            format!("the {} list has an empty entry", format_english_quoted_code(list.source_name()))
        }
        Problem::TooManyOperands { count, maximum } => {
            format!("the constraints declare {count} operands, more than the {maximum} allowed")
        }
        Problem::ConstraintListTooLong { length, maximum } => {
            format!("the constraint list is {length} bytes long, more than the {maximum} bytes allowed")
        }
        Problem::ConstraintMissingClass { constraint } => {
            format!("constraint {} has no register class after its modifier", code(constraint))
        }
        Problem::ConstraintModifierInClass { constraint } => format!(
            "the register class of constraint {} starts with a modifier character",
            code(constraint)
        ),
        Problem::ConstraintNul { constraint } => format!("constraint {} contains a NUL character", code(constraint)),
        Problem::ConstraintUnclosedRegister { constraint } => format!(
            "constraint {} opens an explicit register with '{{' without closing it",
            code(constraint)
        ),
        Problem::ConstraintUnopenedRegister { constraint } => format!(
            "constraint {} closes an explicit register with '}}' without opening it",
            code(constraint)
        ),
        Problem::ConstraintEmptyRegister { constraint } => {
            format!("constraint {} names no register between its braces", code(constraint))
        }
        Problem::ConstraintBraceInClass { constraint } => {
            format!("constraint {} has a stray brace inside its name", code(constraint))
        }
        Problem::ConstraintReservedClassOutput { constraint } => format!(
            "constraint {} gives an output modifier to a class that cannot hold an output",
            code(constraint)
        ),
        Problem::GroupNotTuple { group } => format!(
            "the {} type argument is not a tuple",
            format_english_quoted_code(group.source_name())
        ),
        Problem::ConstraintWithoutElement { constraint, group } => format!(
            "constraint {} has no matching element in {}",
            code(constraint),
            format_english_quoted_code(group.source_name())
        ),
        Problem::ElementsWithoutConstraint { group, elements, constraints } => format!(
            "{} has {elements} {} but the constraints describe {constraints}",
            format_english_quoted_code(group.source_name()),
            if *elements == 1 {
                "element"
            } else {
                "elements"
            }
        ),
        Problem::InOutTypeMismatch { constraint } => {
            format!("constraint {} ties an input to an output of a different type", code(constraint))
        }
        Problem::OutputAfterNonOutput { constraint } => {
            format!("output constraint {} follows a constraint without an output", code(constraint))
        }
        Problem::InputsNotWrittenInPlace { constraint } => format!(
            "constraint {} needs its value from a tuple written in place as the {} argument",
            code(constraint),
            format_english_quoted_code("inputs")
        ),
        Problem::ImmediateNotLiteral { constraint } => format!(
            "the value for immediate constraint {} is not an integer literal",
            code(constraint)
        ),
        Problem::ImmediateNotInteger { constraint } => format!(
            "the value for immediate constraint {} does not have an integer type",
            code(constraint)
        ),
        Problem::ImmediateTooLarge { constraint } => format!(
            "the value for immediate constraint {} does not fit in 64 bits",
            code(constraint)
        ),
        Problem::SymbolNotCallable { constraint } => {
            format!("the value for symbol constraint {} is not a callable", code(constraint))
        }
        Problem::SymbolNotName { constraint } => {
            format!("the value for symbol constraint {} is not a name", code(constraint))
        }
        Problem::SymbolNotDeclaration { constraint } => format!(
            "the value for symbol constraint {} names a local value, not a declaration",
            code(constraint)
        ),
        Problem::SymbolNotCallableDeclaration { constraint } => format!(
            "the value for symbol constraint {} names a declaration that is not a function",
            code(constraint)
        ),
        Problem::LabelNotCallable { constraint } => {
            format!("the label for constraint {} is not a function value", code(constraint))
        }
        Problem::LabelHasParameters { constraint } => {
            format!("the label for constraint {} takes parameters", code(constraint))
        }
        Problem::LabelNotSynchronous { constraint } => {
            format!("the label for constraint {} is not synchronous", code(constraint))
        }
        Problem::LabelReturns { constraint } => format!(
            "the label for constraint {} returns a value instead of {}",
            code(constraint),
            format_english_quoted_code("never")
        ),
        Problem::RegisterTypeNoRepresentation { constraint } => format!(
            "the value for constraint {} has a type without a machine representation",
            code(constraint)
        ),
        Problem::RegisterTypeNotScalar { constraint } => format!(
            "the value for constraint {} is neither a number nor a pointer",
            code(constraint)
        ),
        Problem::MemoryNotPointer { constraint } => {
            format!("the value for memory constraint {} is not a pointer", code(constraint))
        }
        Problem::RegisterIntegerInFloatingClass { constraint } => format!(
            "constraint {} places an integer in a floating-point register class",
            code(constraint)
        ),
        Problem::RegisterPointerInFloatingClass { constraint } => format!(
            "constraint {} places a pointer in a floating-point register class",
            code(constraint)
        ),
        Problem::RegisterFloatingInIntegerClass { constraint } => format!(
            "constraint {} places a floating-point value in a general-purpose register class",
            code(constraint)
        ),
        Problem::RegisterTooWide { constraint, width, limit } => format!(
            "constraint {} places a {width}-bit value in a register class of {limit} bits",
            code(constraint)
        ),
        Problem::TemplateNul => String::from("the template contains a NUL character"),
        Problem::TemplatePlaceholderNumber { placeholder } => {
            format!("template placeholder {} has no operand number", code(placeholder))
        }
        Problem::TemplatePlaceholderUnclosed { placeholder } => {
            format!("template placeholder {} opens '{{' without closing it", code(placeholder))
        }
        Problem::TemplateOperand { placeholder, count } => format!(
            "template placeholder {} names an operand beyond the {count} operand positions the constraints declare",
            code(placeholder)
        ),
        Problem::FeatureNameCharacter { feature } => format!(
            "feature name {} contains a character other than letters, digits, '_', '-' and '.'",
            code(feature)
        ),
    }
}

/// Returns the English noun phrase for a target-control facility that the selected target lacks.
pub(super) fn format_english_target_control_requirement(requirement: &Requirement) -> String {
    let code = |snippet: &bray_diagnostics::DiagnosticSnippet| format_english_quoted_code(snippet.bounded());

    match requirement {
        Requirement::RegisterClass { class } => format!("register class {}", code(class)),
        Requirement::PhysicalRegister { register } => format!("register {}", code(register)),
        Requirement::Clobber { clobber } => format!("clobber {}", code(clobber)),
        Requirement::ClobberAbi { abi } => format!("the caller-saved register set of ABI {}", code(abi)),
        Requirement::Feature { feature } => format!("target feature {}", code(feature)),
        Requirement::IntelDialect => String::from("the Intel assembly dialect"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::{
        DiagnosticInlineAssemblyGroup as Group, DiagnosticSnippet, DiagnosticTargetControlParameter as Parameter,
        DiagnosticTargetControlProblem as Problem, DiagnosticTargetControlRequirement as Requirement,
    };
    use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion, TextRange, TextSize};

    use super::{format_english_target_control_problem, format_english_target_control_requirement};
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    fn snippet() -> DiagnosticSnippet {
        let source = SourceSnapshot::new(
            SourceId::new(0),
            SourceIdentity::new(0),
            SourceOrigin::file("main.bray"),
            SourceVersion::new(0),
            "=reg",
        )
        .expect("a four-byte test source fits in a text size");

        DiagnosticSnippet::from_source(&source, TextRange::new(TextSize::new(0), TextSize::new(4)))
    }

    fn problems() -> Vec<Problem> {
        let text = snippet;

        vec![
            Problem::NotLiteral { parameter: Parameter::Template },
            Problem::RelaxedFence,
            Problem::FenceOrderNotWrittenInPlace,
            Problem::UnknownOptionBits { bits: 16 },
            Problem::UnwindOption,
            Problem::PureDivergingAssembly,
            Problem::PureMemoryClobber { clobber: text() },
            Problem::EmptyClobberAbi { clobber: text() },
            Problem::EmptyListEntry { list: Parameter::Clobbers },
            Problem::TooManyOperands { count: 33, maximum: 32 },
            Problem::ConstraintListTooLong { length: 70_000, maximum: 65_535 },
            Problem::ConstraintMissingClass { constraint: text() },
            Problem::ConstraintModifierInClass { constraint: text() },
            Problem::ConstraintNul { constraint: text() },
            Problem::ConstraintUnclosedRegister { constraint: text() },
            Problem::ConstraintUnopenedRegister { constraint: text() },
            Problem::ConstraintEmptyRegister { constraint: text() },
            Problem::ConstraintBraceInClass { constraint: text() },
            Problem::ConstraintReservedClassOutput { constraint: text() },
            Problem::GroupNotTuple { group: Group::Inputs },
            Problem::ConstraintWithoutElement { constraint: text(), group: Group::Outputs },
            Problem::ElementsWithoutConstraint { group: Group::Labels, elements: 2, constraints: 1 },
            Problem::InOutTypeMismatch { constraint: text() },
            Problem::OutputAfterNonOutput { constraint: text() },
            Problem::InputsNotWrittenInPlace { constraint: text() },
            Problem::ImmediateNotLiteral { constraint: text() },
            Problem::ImmediateNotInteger { constraint: text() },
            Problem::ImmediateTooLarge { constraint: text() },
            Problem::SymbolNotCallable { constraint: text() },
            Problem::SymbolNotName { constraint: text() },
            Problem::SymbolNotDeclaration { constraint: text() },
            Problem::SymbolNotCallableDeclaration { constraint: text() },
            Problem::MemoryNotPointer { constraint: text() },
            Problem::LabelNotCallable { constraint: text() },
            Problem::LabelHasParameters { constraint: text() },
            Problem::LabelNotSynchronous { constraint: text() },
            Problem::LabelReturns { constraint: text() },
            Problem::RegisterTypeNoRepresentation { constraint: text() },
            Problem::RegisterTypeNotScalar { constraint: text() },
            Problem::RegisterIntegerInFloatingClass { constraint: text() },
            Problem::RegisterPointerInFloatingClass { constraint: text() },
            Problem::RegisterFloatingInIntegerClass { constraint: text() },
            Problem::RegisterTooWide { constraint: text(), width: 32, limit: 8 },
            Problem::TemplateNul,
            Problem::TemplatePlaceholderNumber { placeholder: text() },
            Problem::TemplatePlaceholderUnclosed { placeholder: text() },
            Problem::TemplateOperand { placeholder: text(), count: 2 },
            Problem::FeatureNameCharacter { feature: text() },
        ]
    }

    fn requirements() -> Vec<Requirement> {
        vec![
            Requirement::RegisterClass { class: snippet() },
            Requirement::PhysicalRegister { register: snippet() },
            Requirement::Clobber { clobber: snippet() },
            Requirement::ClobberAbi { abi: snippet() },
            Requirement::Feature { feature: snippet() },
            Requirement::IntelDialect,
        ]
    }

    fn assert_plain_english(key: &str, phrase: &str) {
        assert!(!phrase.is_empty(), "{key}");
        assert!(!phrase.split(' ').any(|word| word == "or"), "{key}: {phrase}");
        assert!(!phrase.contains([';', '—']), "{key}: {phrase}");
        assert_eq!(forbidden_ordinary_diagnostic_term(phrase), None, "{key}: {phrase}");
        assert_eq!(vague_predicate(phrase), None, "{key}: {phrase}");
    }

    #[test]
    fn every_problem_renders_as_distinct_plain_english() {
        let mut keys = BTreeSet::new();
        let mut phrases = BTreeSet::new();

        for problem in problems() {
            let phrase = format_english_target_control_problem(&problem);

            assert_plain_english(problem.as_str(), &phrase);
            assert!(keys.insert(problem.as_str()), "{problem:?} repeats a key");
            assert!(phrases.insert(phrase.clone()), "{problem:?} repeats another phrase: {phrase}");
        }

        // The list above holds every variant once, so a new variant must join it.
        assert_eq!(keys.len(), 48);
    }

    #[test]
    fn every_requirement_renders_as_distinct_plain_english() {
        let mut keys = BTreeSet::new();
        let mut phrases = BTreeSet::new();

        for requirement in requirements() {
            let phrase = format_english_target_control_requirement(&requirement);
            let message = format!("target x86_64-unknown-linux-gnu does not provide {phrase}");

            assert_plain_english(requirement.as_str(), &message);
            assert!(keys.insert(requirement.as_str()), "{requirement:?} repeats a key");

            assert!(
                phrases.insert(phrase.clone()),
                "{requirement:?} repeats another phrase: {phrase}"
            );
        }

        assert_eq!(keys.len(), 6);
    }
}
