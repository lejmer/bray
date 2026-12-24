use bray_bound_tree::BoundOperator;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticConstantOperation, DiagnosticKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind,
};
use bray_source::SourceSpan;
use bray_symbols::TypeId;

use super::literal::ConstantLiteralError;
use super::operation::ConstantOperationError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConstantDiagnostic {
    InvalidExpression(Option<bray_diagnostics::DiagnosticExpressionCategory>),
    NonMaterializable(TypeId),
    /// The evaluation gets to a panic or to an assertion that doesn't hold.
    Panic,
    /// The constant arguments of a call don't establish its requirement at position `index`.
    Precondition {
        index: usize,
    },
    Literal(ConstantLiteralError),
    Operation {
        operation: DiagnosticConstantOperation,
        error: ConstantOperationError,
    },
    Limit {
        resource: ConstantLimitKind,
        actual: u64,
        maximum: u64,
    },
    Cycle {
        definition: Option<SourceSpan>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConstantLimitKind {
    EvaluationSteps,
    AggregateElements,
    ExpandedElements,
    LiteralBytes,
}

impl ConstantDiagnostic {
    pub(super) const fn operation(operation: DiagnosticConstantOperation, error: ConstantOperationError) -> Self {
        Self::Operation { operation, error }
    }

    pub(super) const fn limit(resource: ConstantLimitKind, actual: u64, maximum: u64) -> Self {
        Self::Limit { resource, actual, maximum }
    }

    pub(super) const fn kind(self) -> DiagnosticKind {
        match self {
            Self::InvalidExpression(_) | Self::Literal(ConstantLiteralError::Invalid) => {
                DiagnosticKind::CheckingInvalidConstantExpression
            }
            Self::NonMaterializable(_) => DiagnosticKind::CheckingNonMaterializableConstant,
            Self::Panic => DiagnosticKind::CheckingConstantEvaluationPanics,
            Self::Literal(ConstantLiteralError::NotRepresentable) => {
                DiagnosticKind::CheckingConstantLiteralNotRepresentable
            }
            Self::Literal(ConstantLiteralError::SizeLimitExceeded { .. }) => {
                DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded
            }
            Self::Operation { error: ConstantOperationError::Invalid, .. } => {
                DiagnosticKind::CheckingInvalidConstantOperation
            }
            Self::Operation { error: ConstantOperationError::DivisionByZero, .. } => {
                DiagnosticKind::CheckingConstantDivisionByZero
            }
            Self::Operation {
                error: ConstantOperationError::NotRepresentable, ..
            } => DiagnosticKind::CheckingConstantValueNotRepresentable,
            Self::Operation {
                error: ConstantOperationError::ResourceLimitExceeded { .. },
                ..
            } => DiagnosticKind::CheckingConstantIntegerSizeLimitExceeded,
            Self::Limit { resource: ConstantLimitKind::EvaluationSteps, .. } => {
                DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded
            }
            Self::Limit { resource: ConstantLimitKind::AggregateElements, .. } => {
                DiagnosticKind::CheckingConstantAggregateLimitExceeded
            }
            Self::Limit { resource: ConstantLimitKind::ExpandedElements, .. } => {
                DiagnosticKind::CheckingConstantExpansionLimitExceeded
            }
            Self::Limit { resource: ConstantLimitKind::LiteralBytes, .. } => {
                DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded
            }
            Self::Cycle { .. } => DiagnosticKind::CheckingCyclicConstantDefinition,
            Self::Precondition { .. } => DiagnosticKind::CheckingConstantCallRequirementNotProven,
        }
    }

    pub(super) fn render<C: crate::CheckerRequestContext + ?Sized>(
        self,
        context: &C,
        span: Option<SourceSpan>,
        result_type: impl FnOnce() -> Result<bray_symbols::TypeId, crate::CheckerQueryError<C::UpstreamError>>,
    ) -> Result<Diagnostic, crate::CheckerQueryError<C::UpstreamError>> {
        use bray_diagnostics::{
            DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
        };

        if let Self::InvalidExpression(Some(category)) = self {
            return Ok(invalid_expression_diagnostic(
                span,
                category,
                bray_diagnostics::DiagnosticNoteKind::ConstantExpressionMustBeEvaluable,
            ));
        }

        let mut diagnostic = Diagnostic::new(self.kind(), SeverityKind::Error);

        // The caller anchors a contract failure at its call.
        let span = if matches!(self, Self::Precondition { .. }) {
            None
        } else {
            span
        };

        if let Some(span) = span {
            diagnostic = diagnostic
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidConstantExpression, span));
        }

        diagnostic = self.apply(diagnostic);

        let note = match self {
            Self::Precondition { .. } => {
                diagnostic = diagnostic.with_arg(DiagnosticArg::expression_category(
                    bray_diagnostics::DiagnosticExpressionCategory::Call,
                ));

                Some(DiagnosticNoteKind::ConstantCallArgumentsMustSatisfyRequirements)
            }
            Self::InvalidExpression(Some(_)) => {
                unreachable!("invalid expression diagnostics use the shared producer")
            }
            Self::NonMaterializable(ty) => {
                diagnostic =
                    diagnostic.with_arg(DiagnosticArg::actual_type(crate::diagnostic::diagnostic_type(context, ty)?));

                Some(DiagnosticNoteKind::KeepUniqueValueInStatic)
            }
            Self::InvalidExpression(None) | Self::Literal(ConstantLiteralError::Invalid) => {
                panic!("Constant-evaluation inputs do not describe the requested bound unit. in render");
            }
            Self::Literal(ConstantLiteralError::NotRepresentable)
            | Self::Operation {
                error: ConstantOperationError::NotRepresentable, ..
            } => {
                diagnostic = diagnostic.with_arg(DiagnosticArg::actual_type(crate::diagnostic::diagnostic_type(
                    context,
                    result_type()?,
                )?));

                None
            }
            Self::Operation { error: ConstantOperationError::Invalid, .. } => {
                Some(DiagnosticNoteKind::ConstantOperationNeedsAcceptedOperands)
            }
            Self::Literal(ConstantLiteralError::SizeLimitExceeded { .. })
            | Self::Operation {
                error: ConstantOperationError::ResourceLimitExceeded { .. },
                ..
            }
            | Self::Limit { .. } => Some(DiagnosticNoteKind::ConstantEvaluationMustFitLimits),
            Self::Cycle { .. } => Some(DiagnosticNoteKind::BreakConstantCycle),
            Self::Panic => Some(DiagnosticNoteKind::ConstantMustNotPanic),
            Self::Operation { error: ConstantOperationError::DivisionByZero, .. } => None,
        };

        if let Some(note) = note {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(note));
        }

        Ok(diagnostic)
    }

    pub(super) fn apply(self, diagnostic: Diagnostic) -> Diagnostic {
        match self {
            Self::Operation {
                operation,
                error: ConstantOperationError::ResourceLimitExceeded { actual, maximum },
            } => diagnostic
                .with_arg(DiagnosticArg::constant_operation(operation))
                .with_arg(DiagnosticArg::actual_count(actual))
                .with_arg(DiagnosticArg::maximum_count(maximum)),
            Self::Operation { operation, .. } => diagnostic.with_arg(DiagnosticArg::constant_operation(operation)),
            Self::Literal(ConstantLiteralError::SizeLimitExceeded { actual, maximum })
            | Self::Limit { actual, maximum, .. } => diagnostic
                .with_arg(DiagnosticArg::actual_count(actual))
                .with_arg(DiagnosticArg::maximum_count(maximum)),
            Self::Cycle { definition: Some(definition) } if diagnostic.primary_span() != Some(definition) => diagnostic
                .with_related_location(DiagnosticRelatedLocation::new(
                    DiagnosticRelatedLocationKind::FirstDeclaration,
                    definition,
                )),
            Self::Precondition { .. }
            | Self::InvalidExpression(_)
            | Self::NonMaterializable(_)
            | Self::Panic
            | Self::Literal(_)
            | Self::Cycle { .. } => diagnostic,
        }
    }
}

/// Shows the requirement `entry` that a constant call doesn't establish: where the source states it, and the
/// condition of an assertion without a message.
pub(super) fn with_requirement<C: crate::CheckerRequestContext + ?Sized>(
    context: &C,
    mut diagnostic: Diagnostic,
    entry: &super::ConstantContractEntry,
) -> Result<Diagnostic, crate::CheckerQueryError<C::UpstreamError>> {
    if let Some(span) = entry.origin {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            span,
        ));
    }

    if let Some(term) = entry.condition {
        let condition = crate::portable_condition(context, term, &entry.arguments)?;

        diagnostic = diagnostic.with_note(
            bray_diagnostics::DiagnosticNote::new(bray_diagnostics::DiagnosticNoteKind::FalseAssertedCondition)
                .with_arg(DiagnosticArg::asserted_condition(condition)),
        );
    }

    Ok(diagnostic)
}

pub(crate) const fn diagnostic_operation(operation: BoundOperator) -> DiagnosticConstantOperation {
    match operation {
        BoundOperator::LogicalOr => DiagnosticConstantOperation::LogicalOr,
        BoundOperator::LogicalAnd => DiagnosticConstantOperation::LogicalAnd,
        BoundOperator::Equal => DiagnosticConstantOperation::Equal,
        BoundOperator::NotEqual => DiagnosticConstantOperation::NotEqual,
        BoundOperator::Less => DiagnosticConstantOperation::Less,
        BoundOperator::LessEqual => DiagnosticConstantOperation::LessEqual,
        BoundOperator::Greater => DiagnosticConstantOperation::Greater,
        BoundOperator::GreaterEqual => DiagnosticConstantOperation::GreaterEqual,
        BoundOperator::BitwiseOr => DiagnosticConstantOperation::BitwiseOr,
        BoundOperator::BitwiseXor => DiagnosticConstantOperation::BitwiseXor,
        BoundOperator::BitwiseAnd => DiagnosticConstantOperation::BitwiseAnd,
        BoundOperator::ShiftLeft => DiagnosticConstantOperation::ShiftLeft,
        BoundOperator::ShiftRight => DiagnosticConstantOperation::ShiftRight,
        BoundOperator::Add => DiagnosticConstantOperation::Add,
        BoundOperator::Subtract => DiagnosticConstantOperation::Subtract,
        BoundOperator::Multiply => DiagnosticConstantOperation::Multiply,
        BoundOperator::Divide => DiagnosticConstantOperation::Divide,
        BoundOperator::Remainder => DiagnosticConstantOperation::Remainder,
        BoundOperator::MatrixMultiply => DiagnosticConstantOperation::MatrixMultiply,
        BoundOperator::Exponentiate => DiagnosticConstantOperation::Exponentiate,
        BoundOperator::BitwiseNot => DiagnosticConstantOperation::BitwiseNot,
        BoundOperator::LogicalNot => DiagnosticConstantOperation::LogicalNot,
    }
}

/// Reports a constant expression in a written type whose value depends on that same type.
pub fn constant_cycle_diagnostic(span: SourceSpan) -> Diagnostic {
    Diagnostic::new(
        DiagnosticKind::CheckingCyclicConstantDefinition,
        bray_diagnostics::SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(bray_diagnostics::DiagnosticLabel::primary(
        bray_diagnostics::DiagnosticLabelKind::InvalidConstantExpression,
        span,
    ))
    .with_note(bray_diagnostics::DiagnosticNote::new(
        bray_diagnostics::DiagnosticNoteKind::BreakConstantCycle,
    ))
}

fn invalid_expression_diagnostic(
    span: Option<SourceSpan>,
    category: bray_diagnostics::DiagnosticExpressionCategory,
    hint: bray_diagnostics::DiagnosticNoteKind,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(
        DiagnosticKind::CheckingInvalidConstantExpression,
        bray_diagnostics::SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::expression_category(category))
    .with_note(bray_diagnostics::DiagnosticNote::new(hint));

    if let Some(span) = span {
        diagnostic = diagnostic
            .with_primary_span(span)
            .with_label(bray_diagnostics::DiagnosticLabel::primary(
                bray_diagnostics::DiagnosticLabelKind::InvalidConstantExpression,
                span,
            ));
    }

    diagnostic
}

/// Reports a checked initializer's eligibility failure at its most specific source expression.
pub fn constant_eligibility_diagnostic(unit: &bray_bound_tree::BoundUnit, cause: SourceSpan) -> Diagnostic {
    use bray_bound_tree::{AnyBoundNodeId, BoundWalkControl, BoundWalkEvent};

    let mut expression = None;

    let _outcome = bray_bound_tree::walk_bound_unit_view(unit.view(), unit.root(), |event| {
        if let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(id)) = event {
            let value = unit.view().expression(id).expect("walked constant expression exists");

            let anchor = value.origin().source_anchor();

            if anchor.span().contains(cause)
                && expression
                    .as_ref()
                    .is_none_or(|(span, _): &(SourceSpan, _)| anchor.span() != *span && span.contains(anchor.span()))
            {
                expression = Some((anchor.span(), crate::diagnostic::expression_category(value)));
            }
        }

        BoundWalkControl::Continue
    });

    let root = unit.key().source();

    let (span, category) = expression.map_or(
        (root.span(), bray_diagnostics::DiagnosticExpressionCategory::Block),
        |(_, category)| (cause, category),
    );

    let hint = match unit.key().kind() {
        // A default can also be dropped, so that each call passes the value.
        bray_bound_tree::BoundUnitKind::RuntimeDefault => {
            bray_diagnostics::DiagnosticNoteKind::ConstantDefaultMustBeEvaluable
        }
        bray_bound_tree::BoundUnitKind::TargetGate => bray_diagnostics::DiagnosticNoteKind::UseTargetPropertiesInGate,
        _ => bray_diagnostics::DiagnosticNoteKind::ConstantExpressionMustBeEvaluable,
    };

    let mut diagnostic = invalid_expression_diagnostic(Some(span), category, hint);

    if span != cause {
        diagnostic = diagnostic.with_label(bray_diagnostics::DiagnosticLabel::secondary(
            bray_diagnostics::DiagnosticLabelKind::InvalidConstantExpression,
            cause,
        ));
    }

    diagnostic
}
