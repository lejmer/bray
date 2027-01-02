use bray_diagnostics::{
    DiagnosticCondition, DiagnosticConditionProjection, DiagnosticConstantOperation, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticName, bounded_snippet,
};

pub(super) fn format_witness_transfer(failure: &bray_diagnostics::DiagnosticWitnessTransfer) -> String {
    let carrier = format_condition(&failure.carrier);
    let guarantee = format_condition(&failure.guarantee);

    match failure.kind {
        bray_diagnostics::DiagnosticWitnessTransferKind::Copy => {
            format!("cannot copy `{carrier}`: it carries trusted guarantee `{guarantee}`")
        }
        bray_diagnostics::DiagnosticWitnessTransferKind::Separation => format!(
            "cannot separate this value from `{carrier}`: the complete owner carries trusted guarantee `{guarantee}`"
        ),
    }
}

pub(super) fn format_obligation(obligation: &DiagnosticContractObligation) -> String {
    let role = match obligation.kind {
        DiagnosticContractObligationKind::CallRequirement => "call requirement",
        DiagnosticContractObligationKind::CleanupRequirement => "cleanup requirement",
        DiagnosticContractObligationKind::OwnRequirement => "requirement",
        DiagnosticContractObligationKind::Postcondition => "postcondition",
        DiagnosticContractObligationKind::TypeRequirement => "type requirement",
        DiagnosticContractObligationKind::ExecutionRequirement => "execution-context requirement",
        DiagnosticContractObligationKind::ElementAccess => "index requirement",
    };

    let actual = format_condition(&obligation.actual);

    let condition = if matches!(obligation.actual, DiagnosticCondition::Unknown | DiagnosticCondition::Elided) {
        format!("{} (actual condition: {actual})", format_condition(&obligation.required))
    } else {
        actual
    };

    format!("{role} `{condition}`")
}

pub(crate) fn format_condition(condition: &DiagnosticCondition) -> String {
    match condition {
        DiagnosticCondition::Source(value)
        | DiagnosticCondition::SourceOperation(value)
        | DiagnosticCondition::Literal(value) => value.to_string(),
        DiagnosticCondition::Named(path) => format_path(path),
        DiagnosticCondition::Boolean(value) => value.to_string(),
        DiagnosticCondition::String(value) => {
            let literal = format!("{:?}", value.bounded());

            format!("\"{}\"", bounded_snippet(&literal[1..literal.len() - 1]))
        }
        DiagnosticCondition::Character(value) => format!("{value:?}"),
        DiagnosticCondition::Absent => "none".to_owned(),
        DiagnosticCondition::Unit => "()".to_owned(),
        DiagnosticCondition::Result => "result".to_owned(),
        DiagnosticCondition::Argument(ordinal) => format!("argument {}", u64::from(*ordinal) + 1),
        DiagnosticCondition::GenericArgument(ordinal) => format!("generic argument {}", u64::from(*ordinal) + 1),
        DiagnosticCondition::Application { subject, path, types, arguments } => {
            let types = super::source::format_english_type_arguments(types);
            let arguments = arguments.iter().map(format_condition).collect::<Vec<_>>().join(", ");

            match (subject, path.split_last()) {
                // A predicate on a type is shown as `T(Limit).fits`, with the arguments of the trait.
                (Some(subject), Some((member, path))) => format!(
                    "{}({}{types}).{member}({arguments})",
                    super::source::format_postfix_operand(subject),
                    format_path(path)
                ),
                _ => format!("{}{types}({arguments})", format_path(path)),
            }
        }
        DiagnosticCondition::Operation { operation, operands } => {
            let operator = operation_token(*operation);

            match operands.as_slice() {
                [value] => format!("{operator}({})", format_condition(value)),
                [left, right] => {
                    let [left, right] = [left, right].map(|operand| {
                        if needs_no_parentheses(operand, *operation) {
                            format_separate_condition(operand)
                        } else {
                            format_operand(operand)
                        }
                    });

                    format!("({left} {operator} {right})")
                }
                operands => {
                    let operands = operands.iter().map(format_condition).collect::<Vec<_>>();

                    format!("{operator}({})", operands.join(", "))
                }
            }
        }
        DiagnosticCondition::Projection { value, projection } => {
            let value = format_operand(value);

            match projection {
                DiagnosticConditionProjection::Field(field) => format!("{value}.{}", bounded_snippet(field.as_str())),
                DiagnosticConditionProjection::TupleElement(index) => format!("{value}.{index}"),
                DiagnosticConditionProjection::Element(index) => {
                    format!("{value}[{}]", format_separate_condition(index))
                }
                DiagnosticConditionProjection::Slice { start, end } => {
                    let [start, end] =
                        [start, end].map(|bound| bound.as_deref().map(format_separate_condition).unwrap_or_default());

                    format!("{value}[{start}..{end}]")
                }
                DiagnosticConditionProjection::NullableValue => format!("present_value({value})"),
            }
        }
        DiagnosticCondition::Present(value) => format!("?{}", format_condition(value)),
        DiagnosticCondition::VariantTest { value, variant } => {
            format!("{} matches {}", format_operand(value), bounded_snippet(variant.as_str()))
        }
        DiagnosticCondition::StaticAddress(path) => format!("address_of({})", format_path(path)),
        DiagnosticCondition::NullPointer => "null".to_owned(),
        DiagnosticCondition::Every { position, start, end, condition } => {
            let [start, end, condition] = [start, end, condition].map(|part| format_separate_condition(part));

            format!(
                "all({{ each {} in {start}..{end} {{ yield {condition}{STATEMENT_END} }} }})",
                format_position(*position)
            )
        }
        DiagnosticCondition::Position(position) => format_position(*position),
        DiagnosticCondition::Unknown => "unknown value".to_owned(),
        DiagnosticCondition::Elided => "...".to_owned(),
    }
}

/// The end of a statement in the source that a condition is written as. The rules for prose don't apply to it.
const STATEMENT_END: char = ';';

/// Names the integer of a condition about each integer of a range. Only nested conditions need more than one name.
fn format_position(position: u32) -> String {
    if position == 1 {
        "index".to_owned()
    } else {
        format!("index{position}")
    }
}

/// Formats a part that stands on its own. An operation such as `(index + 1)` then needs no parentheses.
pub(crate) fn format_separate_condition(condition: &DiagnosticCondition) -> String {
    let text = format_condition(condition);

    match condition {
        DiagnosticCondition::Operation { operands, .. } if operands.len() == 2 => text[1..text.len() - 1].to_owned(),
        _ => text,
    }
}

/// Whether `operand` needs no parentheses in an operation that binds less, as in `a + b < c && d < e`.
const fn needs_no_parentheses(operand: &DiagnosticCondition, joined: DiagnosticConstantOperation) -> bool {
    use DiagnosticConstantOperation::{
        Add, Divide, Equal, Exponentiate, Greater, GreaterEqual, Less, LessEqual, LogicalAnd, LogicalOr, Multiply,
        NotEqual, Remainder, Subtract,
    };

    let DiagnosticCondition::Operation { operation, .. } = operand else {
        return false;
    };

    match operation {
        Add | Subtract | Multiply | Divide | Remainder | Exponentiate => {
            matches!(joined, Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual)
        }
        Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual => matches!(joined, LogicalAnd | LogicalOr),
        // A chain of one operator reads the same in any order.
        LogicalAnd => matches!(joined, LogicalAnd),
        LogicalOr => matches!(joined, LogicalOr),
        _ => false,
    }
}

/// Formats a part that an operator or a selection applies to.
fn format_operand(operand: &DiagnosticCondition) -> String {
    let text = format_condition(operand);

    match operand {
        DiagnosticCondition::SourceOperation(_) => format!("({text})"),
        _ => text,
    }
}

fn format_path(path: &[DiagnosticName]) -> String {
    let path = path.iter().map(DiagnosticName::as_str).collect::<Vec<_>>().join(".");

    bounded_snippet(&path)
}

const fn operation_token(operation: DiagnosticConstantOperation) -> &'static str {
    match operation {
        DiagnosticConstantOperation::Add => "+",
        DiagnosticConstantOperation::Subtract => "-",
        DiagnosticConstantOperation::Multiply => "*",
        DiagnosticConstantOperation::Divide => "/",
        DiagnosticConstantOperation::Remainder => "%",
        DiagnosticConstantOperation::Exponentiate => "**",
        DiagnosticConstantOperation::LogicalAnd => "&&",
        DiagnosticConstantOperation::LogicalOr => "||",
        DiagnosticConstantOperation::LogicalNot => "!",
        DiagnosticConstantOperation::BitwiseAnd => "&",
        DiagnosticConstantOperation::BitwiseOr => "|",
        DiagnosticConstantOperation::BitwiseXor => "^",
        DiagnosticConstantOperation::BitwiseNot => "~",
        DiagnosticConstantOperation::ShiftLeft => "<<",
        DiagnosticConstantOperation::ShiftRight => ">>",
        DiagnosticConstantOperation::Equal => "==",
        DiagnosticConstantOperation::NotEqual => "!=",
        DiagnosticConstantOperation::Less => "<",
        DiagnosticConstantOperation::LessEqual => "<=",
        DiagnosticConstantOperation::Greater => ">",
        DiagnosticConstantOperation::GreaterEqual => ">=",
        DiagnosticConstantOperation::MatrixMultiply => "@",
        DiagnosticConstantOperation::Conversion => "as",
    }
}

pub(super) const fn format_owned_input_change(change: bray_diagnostics::DiagnosticOwnedInputChange) -> &'static str {
    match change {
        bray_diagnostics::DiagnosticOwnedInputChange::Changed => "changes",
        bray_diagnostics::DiagnosticOwnedInputChange::Moved => "moves",
    }
}

pub(super) const fn format_uncheckable_condition(
    condition: bray_diagnostics::DiagnosticUncheckableCondition,
) -> &'static str {
    match condition {
        bray_diagnostics::DiagnosticUncheckableCondition::Trusted => "a trusted condition",
        bray_diagnostics::DiagnosticUncheckableCondition::Storage => "a condition about storage",
        bray_diagnostics::DiagnosticUncheckableCondition::ExecutionRequirement => "an execution requirement",
        bray_diagnostics::DiagnosticUncheckableCondition::TypeRequirement => "a requirement on every value of a type",
    }
}

pub(super) fn format_proof_failure(cause: bray_diagnostics::DiagnosticExecutionProofFailure) -> String {
    use bray_diagnostics::DiagnosticExecutionProofFailure;

    match cause {
        DiagnosticExecutionProofFailure::Unproven => {
            "this operation or its cleanup does not establish the required contract".to_owned()
        }
        DiagnosticExecutionProofFailure::UnboundedLoop => "cannot prove this loop terminates".to_owned(),
        DiagnosticExecutionProofFailure::UnboundedRecursion => {
            "cannot prove that this recursive call terminates".to_owned()
        }
        DiagnosticExecutionProofFailure::Panic => "this operation can panic".to_owned(),
        DiagnosticExecutionProofFailure::MissingElement => "this can select an element that doesn't exist".to_owned(),
        DiagnosticExecutionProofFailure::Cancellation => "this operation can cancel the current run".to_owned(),
        DiagnosticExecutionProofFailure::NonReturningPath => "this path does not return normally".to_owned(),
        DiagnosticExecutionProofFailure::Recovery => "this source contains errors".to_owned(),
        DiagnosticExecutionProofFailure::InputMutation => "this operation changes pre-existing state".to_owned(),
        DiagnosticExecutionProofFailure::DependencyErrors => "this called function has a source error".to_owned(),
        DiagnosticExecutionProofFailure::MissingEvidence => {
            "this function does not provide the required guarantee".to_owned()
        }
        DiagnosticExecutionProofFailure::ContractMismatch => {
            "this callable's declared contract does not provide the required guarantee".to_owned()
        }
        DiagnosticExecutionProofFailure::Circular => "this dependency assumes its own unverified completion".to_owned(),
        DiagnosticExecutionProofFailure::DepthLimit { depth, limit } => {
            format!("proof depth {depth} exceeds the configured limit of {limit}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::format_condition;
    use bray_diagnostics::{
        DiagnosticBorrowKind, DiagnosticCondition, DiagnosticConditionProjection, DiagnosticConstantOperation,
        DiagnosticType, DiagnosticTypeArgument,
    };

    #[test]
    fn a_condition_about_each_integer_reads_like_its_source() {
        let source = |text| Box::new(DiagnosticCondition::Source(crate::test_support::snippet(text)));

        let every = |position, end, condition| DiagnosticCondition::Every {
            position,
            start: Box::new(DiagnosticCondition::Literal(crate::test_support::snippet("0"))),
            end: source(end),
            condition: Box::new(condition),
        };

        let element = |value: Box<DiagnosticCondition>, position| DiagnosticCondition::Projection {
            value,
            projection: DiagnosticConditionProjection::Element(Box::new(DiagnosticCondition::Position(position))),
        };

        assert_eq!(
            format_condition(&every(1, "count", element(source("flags"), 1))),
            "all({ each index in 0..count { yield flags[index]; } })"
        );

        let cell = element(Box::new(element(source("rows"), 2)), 1);

        assert_eq!(
            format_condition(&every(2, "height", every(1, "width", cell))),
            "all({ each index2 in 0..height { yield all({ each index in 0..width { yield rows[index2][index]; } }); } })"
        );
    }

    #[test]
    fn a_generic_argument_without_a_name_is_counted_from_one() {
        assert_eq!(format_condition(&DiagnosticCondition::GenericArgument(0)), "generic argument 1");
    }

    #[test]
    fn components_keep_their_source_access_forms() {
        let component = |projection| DiagnosticCondition::Projection {
            value: Box::new(DiagnosticCondition::Source(crate::test_support::snippet("packet"))),
            projection,
        };

        assert_eq!(
            format_condition(&component(DiagnosticConditionProjection::TupleElement(0))),
            "packet.0"
        );

        let index = DiagnosticCondition::Source(crate::test_support::snippet("index"));

        assert_eq!(
            format_condition(&component(DiagnosticConditionProjection::Element(Box::new(index.clone())))),
            "packet[index]"
        );

        let next = DiagnosticCondition::Operation {
            operation: DiagnosticConstantOperation::Add,
            operands: vec![
                index,
                DiagnosticCondition::Literal(crate::test_support::snippet("1")),
            ],
        };

        assert_eq!(
            format_condition(&component(DiagnosticConditionProjection::Element(Box::new(next.clone())))),
            "packet[index + 1]"
        );

        assert_eq!(
            format_condition(&component(DiagnosticConditionProjection::Slice {
                start: Some(Box::new(next)),
                end: None
            })),
            "packet[index + 1..]"
        );
    }

    #[test]
    fn source_with_an_operator_has_parentheses_only_as_an_operand() {
        let sum = DiagnosticCondition::SourceOperation(crate::test_support::snippet("a + 1"));

        assert_eq!(format_condition(&sum), "a + 1");

        let doubled = DiagnosticCondition::Operation {
            operation: DiagnosticConstantOperation::Multiply,
            operands: vec![
                sum,
                DiagnosticCondition::Literal(crate::test_support::snippet("2")),
            ],
        };

        assert_eq!(format_condition(&doubled), "((a + 1) * 2)");

        let start = DiagnosticCondition::Projection {
            value: Box::new(DiagnosticCondition::SourceOperation(crate::test_support::snippet("a..6"))),
            projection: DiagnosticConditionProjection::Field(crate::test_support::name("start")),
        };

        assert_eq!(format_condition(&start), "(a..6).start");
    }

    #[test]
    fn a_predicate_on_a_type_is_shown_with_its_type() {
        let named = |name| DiagnosticType::TypeParameter(crate::test_support::name(name));

        let condition = |subject| DiagnosticCondition::Application {
            subject: Some(subject),
            path: ["app", "Limit", "fits"].map(crate::test_support::name).to_vec(),
            types: vec![DiagnosticTypeArgument::Type(DiagnosticType::U32)],
            arguments: vec![DiagnosticCondition::Boolean(true)],
        };

        assert_eq!(format_condition(&condition(named("T"))), "T(app.Limit<u32>).fits(true)");

        let borrow = DiagnosticType::Borrow {
            kind: DiagnosticBorrowKind::Shared,
            target: Box::new(named("T")),
        };

        assert_eq!(format_condition(&condition(borrow)), "(&T)(app.Limit<u32>).fits(true)");
    }

    #[test]
    fn source_operands_are_shortened_without_limiting_the_condition() {
        let inline = "lambda(pos value: u32) -> u32\n{\n    return value;\n}";
        let long = "λ".repeat(100);

        let condition = DiagnosticCondition::Application {
            subject: None,
            path: vec![crate::test_support::name("requires_each_operand")],
            types: Vec::new(),
            arguments: vec![
                DiagnosticCondition::Source(crate::test_support::snippet(inline)),
                DiagnosticCondition::Source(crate::test_support::snippet(&long)),
                DiagnosticCondition::Literal(crate::test_support::snippet(&"1".repeat(100))),
                DiagnosticCondition::String(crate::test_support::snippet(&"s".repeat(100))),
                DiagnosticCondition::Boolean(true),
            ],
        };

        let rendered = format_condition(&condition);

        assert_eq!(
            rendered,
            format!(
                "requires_each_operand(lambda(pos value: u32) -> u32..., {}..., {}..., \"{}...\", true)",
                "λ".repeat(77),
                "1".repeat(77),
                "s".repeat(77)
            )
        );

        assert!(rendered.chars().count() > 160, "only code operands have a length limit");
    }
}
