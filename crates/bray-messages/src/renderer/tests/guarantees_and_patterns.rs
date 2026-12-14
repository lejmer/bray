use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

use crate::RenderedDiagnosticNoteKind;
use crate::renderer::DiagnosticRenderer;

#[test]
fn witness_transfer_failures_name_the_operation_and_owning_guarantee() {
    use bray_diagnostics::{DiagnosticCondition, DiagnosticWitnessTransfer, DiagnosticWitnessTransferKind};

    for (kind, expected) in [
        (
            DiagnosticWitnessTransferKind::Copy,
            "cannot copy `owner`: it carries trusted guarantee `app.live(owner.token)`",
        ),
        (
            DiagnosticWitnessTransferKind::Separation,
            "cannot separate this value from `owner`: the complete owner carries trusted guarantee `app.live(owner.token)`",
        ),
    ] {
        let failure = DiagnosticWitnessTransfer {
            kind,
            carrier: DiagnosticCondition::Source(crate::test_support::snippet("owner")),
            guarantee: DiagnosticCondition::Application {
                path: vec![
                    crate::test_support::name("app"),
                    crate::test_support::name("live"),
                ],
                types: vec![],
                arguments: vec![DiagnosticCondition::Source(crate::test_support::snippet(
                    "owner.token",
                ))],
            },
        };

        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::witness_transfer(failure));

        assert_eq!(DiagnosticRenderer::english().render(&diagnostic).message(), expected);
    }
}

#[test]
fn execution_proof_failures_identify_the_promised_behavior_and_cause() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    for (kind, name, expected) in [
        (
            DiagnosticKind::CheckingUnknownExecutionProperty,
            Some("constant"),
            "unknown execution property 'constant'",
        ),
        (
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
            Some("writes"),
            "'writes' is not supported here yet",
        ),
        (
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            Some("pure"),
            "this callable cannot establish its 'pure' execution guarantee",
        ),
        (
            DiagnosticKind::CheckingCircularExecutionGuarantee,
            None,
            "this callable's execution guarantee depends on a recursive call or cleanup cycle",
        ),
        (
            DiagnosticKind::CheckingPostconditionNotProven,
            None,
            "cannot verify this postcondition",
        ),
        (
            DiagnosticKind::CheckingCircularPostcondition,
            None,
            "this postcondition depends on its own unverified completion",
        ),
    ] {
        let mut diagnostic = Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::secondary(DiagnosticLabelKind::ExecutionGuaranteeFailure, span));

        if let Some(name) = name {
            diagnostic = diagnostic.with_arg(DiagnosticArg::referenced_name(crate::test_support::name(name)));
        }

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.message(), expected);

        assert_eq!(
            rendered.labels()[0].message(),
            "this operation or its cleanup cannot establish the required execution guarantee"
        );
    }
}

#[test]
fn proof_budget_failures_report_the_limit_and_observed_depth() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingExecutionProofDepthExceeded,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::execution_proof_failure(
        bray_diagnostics::DiagnosticExecutionProofFailure::DepthLimit { depth: 129, limit: 128 },
    ));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "cannot verify this contract: proof depth 129 exceeds the configured limit of 128"
    );
}

#[test]
fn execution_failure_labels_render_source_level_causes() {
    use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;

    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    for (cause, expected) in [
        (Cause::UnboundedLoop, "cannot prove this loop terminates"),
        (Cause::UnboundedRecursion, "cannot prove that this recursive call terminates"),
        (Cause::Recovery, "this source contains errors"),
        (Cause::DependencyErrors, "this called function has a source error"),
        (Cause::MissingEvidence, "this function does not provide the required guarantee"),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("total")))
        .with_label(
            DiagnosticLabel::secondary(DiagnosticLabelKind::ExecutionProofFailure, span)
                .with_arg(DiagnosticArg::execution_proof_failure(cause)),
        );

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.labels()[0].message(), expected);
    }
}

#[test]
fn pattern_conditions_binding_diagnostic_explains_the_available_forms() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(7),
        DiagnosticKind::CheckingBindingInPatternTest,
        SeverityKind::Error,
    )
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::PatternTestMustNotBind));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.message(), "a `matches` pattern cannot introduce a binding");

    let [note] = rendered.notes() else {
        panic!("expected binding help");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        note.message(),
        "replace the binding with `_`, or use `if let` or `while let` to use the matched value"
    );
}

#[test]
fn destructor_ownership_rejections_identify_the_operation_and_obligation() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let owner = bray_diagnostics::DiagnosticType::Named(bray_diagnostics::DiagnosticNamedType::new(
        [crate::test_support::name("Owner")],
        [],
    ));

    for (kind, expected) in [
        (
            DiagnosticKind::CheckingDestructorOwnershipIntroduction,
            "this operation may install a value of type Owner through the destructor receiver, introducing graceful cleanup after destruction has begun",
        ),
        (
            DiagnosticKind::CheckingUnprovedDestructorEffects,
            "this operation may change the destructor receiver or its dependencies without preserving terminal ownership on every outcome",
        ),
    ] {
        let diagnostic = Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::DestructorOwnershipOperation,
                span,
            ))
            .with_arg(DiagnosticArg::actual_type(owner.clone()));

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.message(), expected);
        assert_eq!(rendered.primary_span(), Some(span));

        assert_eq!(
            rendered.labels()[0].message(),
            "this operation must preserve or consume the dying owner's graceful obligations"
        );
    }
}

#[test]
fn constant_call_requirements_identify_the_call_and_required_correction() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingConstantCallRequirementNotProven,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_arg(DiagnosticArg::expression_category(
        bray_diagnostics::DiagnosticExpressionCategory::Call,
    ))
    .with_note(DiagnosticNote::new(
        DiagnosticNoteKind::ConstantCallArgumentsMustSatisfyRequirements,
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.primary_span(), Some(span));

    assert_eq!(
        rendered.message(),
        "this call has constant arguments that do not establish its requires clauses"
    );

    let [note] = rendered.notes() else {
        panic!("constant-call requirement retains its correction");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        note.message(),
        "supply constant arguments that satisfy the selected callable's requires(...) clauses"
    );
}

#[test]
fn an_asserted_postcondition_under_total_names_both_places() {
    let assertion = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::new(4)));
    let promise = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingContractAssertionUnderTotal,
        SeverityKind::Error,
    )
    .with_primary_span(assertion)
    .with_label(bray_diagnostics::DiagnosticLabel::primary(
        bray_diagnostics::DiagnosticLabelKind::NeedlessContractAssertion,
        assertion,
    ))
    .with_label(bray_diagnostics::DiagnosticLabel::secondary(
        bray_diagnostics::DiagnosticLabelKind::TotalPromise,
        promise,
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);
    let labels = rendered.labels().iter().map(|label| label.message()).collect::<Vec<_>>();

    assert_eq!(
        rendered.message(),
        "a declaration that always completes normally cannot assert a postcondition"
    );

    assert_eq!(
        labels,
        [
            "state the condition without assert, because the body has to establish it",
            "this promises that the declaration never panics",
        ]
    );
}

#[test]
fn an_exceeded_write_set_names_the_write_and_its_limit() {
    let write = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::new(4)));
    let limit = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingWriteSetExceeded,
        SeverityKind::Error,
    )
    .with_primary_span(write)
    .with_label(bray_diagnostics::DiagnosticLabel::primary(
        bray_diagnostics::DiagnosticLabelKind::WriteOutsideWriteSet,
        write,
    ))
    .with_label(bray_diagnostics::DiagnosticLabel::secondary(
        bray_diagnostics::DiagnosticLabelKind::WriteSetLimit,
        limit,
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);
    let labels = rendered.labels().iter().map(|label| label.message()).collect::<Vec<_>>();

    assert_eq!(rendered.message(), "this callable can change more than its declaration allows");

    assert_eq!(
        labels,
        [
            "this can change storage that the declaration doesn't name",
            "this limits what a call can change",
        ]
    );
}

#[test]
fn repeated_array_copy_failure_names_the_element_type_and_alternative() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let owner = bray_diagnostics::DiagnosticType::Named(bray_diagnostics::DiagnosticNamedType::new(
        [crate::test_support::name("Owner")],
        [],
    ));

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingRepeatedArrayElementNotCopyable,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_arg(DiagnosticArg::actual_type(owner))
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RepeatedArrayElement, span))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::ConstructArrayElementsIndividually));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(
        rendered.message(),
        "repeated-array syntax requires a copyable element type, but Owner has no copy contract"
    );

    assert_eq!(
        rendered.labels()[0].message(),
        "this repeated array requires a copy contract even for zero or one element"
    );

    assert_eq!(rendered.notes()[0].rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        rendered.notes()[0].message(),
        "use an element-list array or an array generator to construct each non-copyable element separately"
    );
}

#[test]
fn forbidden_predicate_blocks_name_the_syntax_and_const_helper_remedy() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    for (kind, expected) in [
        (
            bray_syntax::SyntaxKind::BlockExpression,
            "predicate expressions cannot contain a block expression",
        ),
        (
            bray_syntax::SyntaxKind::MatchExpression,
            "predicate expressions cannot contain a match expression",
        ),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingPredicateBlockNotAllowed,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_arg(DiagnosticArg::actual_syntax_kind(kind))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ForbiddenPredicateBlock, span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::PredicateControlFlowRequiresConstHelper));

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.message(), expected);

        assert_eq!(
            rendered.labels()[0].message(),
            "this expression introduces a block in a predicate context"
        );

        assert_eq!(
            rendered.notes()[0].message(),
            "move this control flow into a const function and call it from the predicate"
        );
    }
}

#[test]
fn uncheckable_contract_assertions_name_the_kind_of_condition() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    for (condition, message, label) in [
        (
            bray_diagnostics::DiagnosticUncheckableCondition::Trusted,
            "a runtime check cannot establish a trusted condition, so it cannot be asserted",
            "this is a trusted condition",
        ),
        (
            bray_diagnostics::DiagnosticUncheckableCondition::ExecutionRequirement,
            "a runtime check cannot establish an execution requirement, so it cannot be asserted",
            "this is an execution requirement",
        ),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingContractAssertionNotCheckable,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_arg(DiagnosticArg::uncheckable_condition(condition))
        .with_label(
            DiagnosticLabel::primary(DiagnosticLabelKind::UncheckableContractAssertion, span)
                .with_arg(DiagnosticArg::uncheckable_condition(condition)),
        );

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.message(), message);
        assert_eq!(rendered.labels()[0].message(), label);
    }
}

#[test]
fn changed_owned_inputs_name_the_parameter_and_how_the_body_leaves_it() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    for (change, expected) in [
        (
            bray_diagnostics::DiagnosticOwnedInputChange::Changed,
            "a postcondition cannot mention owned parameter 'n' because the body changes it",
        ),
        (
            bray_diagnostics::DiagnosticOwnedInputChange::Moved,
            "a postcondition cannot mention owned parameter 'n' because the body moves it",
        ),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingPostconditionChangedOwnedInput,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("n")))
        .with_arg(DiagnosticArg::owned_input_change(change))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ChangedOwnedInput, span));

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(rendered.message(), expected);

        assert_eq!(
            rendered.labels()[0].message(),
            "this parameter no longer holds its entry value when the body completes"
        );
    }
}

#[test]
fn unproven_contract_labels_name_the_actual_condition() {
    use bray_diagnostics::{
        DiagnosticCondition, DiagnosticConstantOperation, DiagnosticContractObligation,
        DiagnosticContractObligationKind,
    };

    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let obligation = DiagnosticContractObligation {
        kind: DiagnosticContractObligationKind::Postcondition,
        required: DiagnosticCondition::Result,
        actual: DiagnosticCondition::Operation {
            operation: DiagnosticConstantOperation::Greater,
            operands: vec![
                DiagnosticCondition::Source(crate::test_support::snippet("value")),
                DiagnosticCondition::Literal(crate::test_support::snippet("1")),
            ],
        },
    };

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingPostconditionNotProven,
        SeverityKind::Error,
    )
    .with_label(
        DiagnosticLabel::secondary(DiagnosticLabelKind::UnprovenContractCondition, span)
            .with_arg(DiagnosticArg::contract_obligation(obligation))
            .with_arg(DiagnosticArg::execution_proof_failure(
                bray_diagnostics::DiagnosticExecutionProofFailure::Unproven,
            )),
    );

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(
        rendered.labels()[0].message(),
        "this operation or its cleanup does not establish the required contract: postcondition `(value > 1)`"
    );
}
