use bray_diagnostics::{
    DiagnosticSnippet, DiagnosticTargetControlProblem as Problem, DiagnosticTargetControlRequirement as Requirement,
};

use super::super::{DiagnosticProblemJson, problem_count_u64, problem_text};

pub(in crate::output::diagnostic::json) fn target_control_problem_json(problem: &Problem) -> DiagnosticProblemJson {
    let text = |name, snippet: &DiagnosticSnippet| problem_text(name, snippet.structured_output_source());

    let context = match problem {
        Problem::NotLiteral { parameter } => vec![problem_text("parameter", parameter.source_name())],
        Problem::UnknownOptionBits { bits } => vec![problem_count_u64("bits", *bits)],
        Problem::PureMemoryClobber { clobber } | Problem::EmptyClobberAbi { clobber } => {
            vec![text("clobber", clobber)]
        }
        Problem::EmptyListEntry { list } => vec![problem_text("list", list.source_name())],
        Problem::TooManyOperands { count, maximum } => {
            vec![
                problem_count_u64("count", *count),
                problem_count_u64("maximum", *maximum),
            ]
        }
        Problem::ConstraintListTooLong { length, maximum } => {
            vec![
                problem_count_u64("length", *length),
                problem_count_u64("maximum", *maximum),
            ]
        }
        Problem::GroupNotTuple { group } => vec![problem_text("group", group.source_name())],
        Problem::ConstraintWithoutElement { constraint, group } => {
            vec![
                text("constraint", constraint),
                problem_text("group", group.source_name()),
            ]
        }
        Problem::ElementsWithoutConstraint { group, elements, constraints } => vec![
            problem_text("group", group.source_name()),
            problem_count_u64("elements", *elements),
            problem_count_u64("constraints", *constraints),
        ],
        Problem::RegisterTooWide { constraint, width, limit } => vec![
            text("constraint", constraint),
            problem_count_u64("width", *width),
            problem_count_u64("limit", *limit),
        ],
        Problem::ConstraintMissingClass { constraint }
        | Problem::ConstraintModifierInClass { constraint }
        | Problem::ConstraintNul { constraint }
        | Problem::ConstraintUnclosedRegister { constraint }
        | Problem::ConstraintUnopenedRegister { constraint }
        | Problem::ConstraintEmptyRegister { constraint }
        | Problem::ConstraintBraceInClass { constraint }
        | Problem::ConstraintReservedClassOutput { constraint }
        | Problem::InOutTypeMismatch { constraint }
        | Problem::OutputAfterNonOutput { constraint }
        | Problem::InputsNotWrittenInPlace { constraint }
        | Problem::ImmediateNotLiteral { constraint }
        | Problem::ImmediateNotInteger { constraint }
        | Problem::ImmediateTooLarge { constraint }
        | Problem::SymbolNotCallable { constraint }
        | Problem::SymbolNotName { constraint }
        | Problem::SymbolNotDeclaration { constraint }
        | Problem::SymbolNotCallableDeclaration { constraint }
        | Problem::MemoryNotPointer { constraint }
        | Problem::LabelNotCallable { constraint }
        | Problem::LabelHasParameters { constraint }
        | Problem::LabelNotSynchronous { constraint }
        | Problem::LabelReturns { constraint }
        | Problem::RegisterTypeNoRepresentation { constraint }
        | Problem::RegisterTypeNotScalar { constraint }
        | Problem::RegisterIntegerInFloatingClass { constraint }
        | Problem::RegisterPointerInFloatingClass { constraint }
        | Problem::RegisterFloatingInIntegerClass { constraint } => vec![text("constraint", constraint)],
        Problem::TemplatePlaceholderNumber { placeholder } | Problem::TemplatePlaceholderUnclosed { placeholder } => {
            vec![text("placeholder", placeholder)]
        }
        Problem::TemplateOperand { placeholder, count } => {
            vec![
                text("placeholder", placeholder),
                problem_count_u64("count", *count),
            ]
        }
        Problem::FeatureNameCharacter { feature } => vec![text("feature", feature)],
        Problem::RelaxedFence
        | Problem::FenceOrderNotWrittenInPlace
        | Problem::UnwindOption
        | Problem::PureDivergingAssembly
        | Problem::TemplateNul => Vec::new(),
    };

    DiagnosticProblemJson { reason: problem.as_str(), context }
}

pub(in crate::output::diagnostic::json) fn target_control_requirement_json(
    requirement: &Requirement,
) -> DiagnosticProblemJson {
    let text = |name, snippet: &DiagnosticSnippet| vec![problem_text(name, snippet.structured_output_source())];

    let context = match requirement {
        Requirement::RegisterClass { class } => text("class", class),
        Requirement::PhysicalRegister { register } => text("register", register),
        Requirement::Clobber { clobber } => text("clobber", clobber),
        Requirement::ClobberAbi { abi } => text("abi", abi),
        Requirement::Feature { feature } => text("feature", feature),
        Requirement::IntelDialect => Vec::new(),
    };

    DiagnosticProblemJson { reason: requirement.as_str(), context }
}
