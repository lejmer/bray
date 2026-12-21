use bray_diagnostics::{
    DiagnosticCondition, DiagnosticConditionProjection, DiagnosticConstantOperation, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticName, DiagnosticTypeArgument, bounded_snippet,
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
        DiagnosticContractObligationKind::Postcondition => "postcondition",
        DiagnosticContractObligationKind::TypeRequirement => "type requirement",
        DiagnosticContractObligationKind::ExecutionRequirement => "execution-context requirement",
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
        DiagnosticCondition::Source(value) | DiagnosticCondition::Literal(value) => value.to_string(),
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
        DiagnosticCondition::Application { path, types, arguments } => {
            let mut name = format_path(path);

            if !types.is_empty() {
                let types = types
                    .iter()
                    .map(|argument| match argument {
                        DiagnosticTypeArgument::Type(ty) => super::source::format_english_type(ty),
                        DiagnosticTypeArgument::Constant => "...".to_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");

                name.push_str(&format!("<{types}>"));
            }

            format!(
                "{name}({})",
                arguments.iter().map(format_condition).collect::<Vec<_>>().join(", ")
            )
        }
        DiagnosticCondition::Operation { operation, operands } => {
            let operands = operands.iter().map(format_condition).collect::<Vec<_>>();
            let operator = operation_token(*operation);

            match operands.as_slice() {
                [value] => format!("{operator}({value})"),
                [left, right] => format!("({left} {operator} {right})"),
                operands => format!("{operator}({})", operands.join(", ")),
            }
        }
        DiagnosticCondition::Projection { value, projection } => {
            let value = format_condition(value);

            match projection {
                DiagnosticConditionProjection::Field(field) => format!("{value}.{}", bounded_snippet(field.as_str())),
                DiagnosticConditionProjection::TupleElement(index) => format!("{value}.{index}"),
                DiagnosticConditionProjection::Element(index) => {
                    let text = format_condition(index);

                    // The brackets already group an operation such as `(index + 1)`.
                    let text = match index.as_ref() {
                        DiagnosticCondition::Operation { operands, .. } if operands.len() == 2 => {
                            &text[1..text.len() - 1]
                        }
                        _ => &text,
                    };

                    format!("{value}[{text}]")
                }
                DiagnosticConditionProjection::NullableValue => format!("present_value({value})"),
            }
        }
        DiagnosticCondition::Present(value) => format!("?{}", format_condition(value)),
        DiagnosticCondition::VariantTest { value, variant } => {
            format!("{} matches {}", format_condition(value), bounded_snippet(variant.as_str()))
        }
        DiagnosticCondition::StaticAddress(path) => format!("address_of({})", format_path(path)),
        DiagnosticCondition::Unknown => "unknown value".to_owned(),
        DiagnosticCondition::Elided => "...".to_owned(),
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
    use bray_diagnostics::{DiagnosticCondition, DiagnosticConditionProjection, DiagnosticConstantOperation};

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
            format_condition(&component(DiagnosticConditionProjection::Element(Box::new(next)))),
            "packet[index + 1]"
        );
    }

    #[test]
    fn source_operands_are_shortened_without_limiting_the_condition() {
        let inline = "lambda(pos value: u32) -> u32\n{\n    return value;\n}";
        let long = "λ".repeat(100);

        let condition = DiagnosticCondition::Application {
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
