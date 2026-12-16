use bray_checker::{ExecutionObligation, ExecutionVerificationFailure};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticExecutionProofFailure as FailureCause, DiagnosticId, DiagnosticKind,
    DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{ExecutionProofFailure, check_execution_proof_dependencies};

use super::imported::{ExecutionProofGraph, ExecutionProofOwner};

pub(super) fn execution_proof_failure(
    graph: &ExecutionProofGraph,
    owner: ExecutionProofOwner,
    source: Option<SyntaxAnchor>,
    obligation: ExecutionObligation,
    mut failure: Option<ExecutionVerificationFailure<Option<SourceSpan>>>,
) -> Option<ExecutionVerificationFailure<Option<SourceSpan>>> {
    let root_key = (owner, obligation);

    if let Some(reason) = check_execution_proof_dependencies(graph).get(&root_key) {
        failure = Some(match reason {
            ExecutionProofFailure::CircularCompletion(owner) => ExecutionVerificationFailure {
                condition: None,
                source: proof_owner_span(*owner, source),
                cause: FailureCause::Circular,
            },
            ExecutionProofFailure::MissingCandidate(missing) => failure.unwrap_or_else(|| {
                panic!("execution proof for {root_key:?} omits dependency {missing:?} without a recorded failure")
            }),
        });
    }

    if !graph.contains_key(&root_key) {
        assert!(
            failure.is_some(),
            "execution proof omits root {root_key:?} without a recorded failure"
        );
    }

    failure
}

/// Returns the error for an execution promise or a postcondition that a body doesn't keep, with the help note for
/// the cause of the failure.
pub(in crate::compilation) fn guarantee_diagnostic(
    obligation: ExecutionObligation,
    source: SourceSpan,
    failure: ExecutionVerificationFailure<SourceSpan>,
) -> Diagnostic {
    let hint = guarantee_hint(obligation, failure.cause);

    hinted_guarantee_diagnostic(obligation, source, failure, hint)
}

/// Returns what the user can change when a body doesn't keep `obligation` because of `cause`.
fn guarantee_hint(obligation: ExecutionObligation, cause: FailureCause) -> Option<DiagnosticNoteKind> {
    match cause {
        // The source errors behind these causes have their own diagnostics.
        FailureCause::Recovery
        | FailureCause::DependencyErrors
        | FailureCause::Circular
        | FailureCause::DepthLimit { .. } => None,
        _ if matches!(obligation, ExecutionObligation::Postcondition(_)) => {
            Some(DiagnosticNoteKind::EstablishPostcondition)
        }
        FailureCause::UnboundedRecursion => Some(DiagnosticNoteKind::ShrinkRecursiveArgument),
        FailureCause::UnboundedLoop => Some(DiagnosticNoteKind::BoundLoopCounter),
        FailureCause::Panic => Some(DiagnosticNoteKind::CheckBeforePanickingOperation),
        FailureCause::Cancellation | FailureCause::NonReturningPath => Some(DiagnosticNoteKind::ReturnOnPromisedPaths),
        FailureCause::InputMutation => Some(DiagnosticNoteKind::ChangeLocalCopy),
        FailureCause::Unproven | FailureCause::MissingEvidence | FailureCause::ContractMismatch => {
            Some(DiagnosticNoteKind::CallPromisingDeclaration)
        }
    }
}

/// Returns the error for an execution promise or a postcondition that a body doesn't keep, with `hint` as its help
/// note.
pub(in crate::compilation) fn hinted_guarantee_diagnostic(
    obligation: ExecutionObligation,
    source: SourceSpan,
    failure: ExecutionVerificationFailure<SourceSpan>,
    hint: Option<DiagnosticNoteKind>,
) -> Diagnostic {
    let kind = if matches!(obligation, ExecutionObligation::Postcondition(_)) {
        DiagnosticKind::CheckingPostconditionNotProven
    } else {
        DiagnosticKind::CheckingExecutionGuaranteeNotProven
    };

    let cause = DiagnosticArg::execution_proof_failure(failure.cause);

    let mut diagnostic = Diagnostic::new(DiagnosticId::new(source.start().bytes()), kind, SeverityKind::Error)
        .with_primary_span(source)
        .with_arg(cause.clone())
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ContractNotVerified, source));

    if let Some(condition) = failure.condition {
        let condition = DiagnosticArg::contract_obligation((*condition).clone());

        diagnostic = diagnostic.with_arg(condition.clone()).with_label(
            DiagnosticLabel::secondary(DiagnosticLabelKind::UnprovenContractCondition, failure.source)
                .with_arg(condition)
                .with_arg(cause),
        );
    } else {
        diagnostic = diagnostic.with_label(
            DiagnosticLabel::secondary(DiagnosticLabelKind::ExecutionProofFailure, failure.source).with_arg(cause),
        );
    }

    let property = (kind == DiagnosticKind::CheckingExecutionGuaranteeNotProven).then(|| {
        DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(
            &obligation
                .property()
                .expect("only a source execution property uses its property diagnostic"),
        ))
    });

    if let Some(hint) = hint {
        let mut note = DiagnosticNote::new(hint);

        // The note names the promise that a called function has to make.
        if hint == DiagnosticNoteKind::CallPromisingDeclaration {
            note = note.with_arg(property.clone().expect("only an execution property names a promise to call"));
        }

        diagnostic = diagnostic.with_note(note);
    }

    diagnostic.with_optional_arg(property)
}

pub(super) fn dependency_verification_failure(
    diagnostic: &Diagnostic,
    fallback: SourceSpan,
) -> ExecutionVerificationFailure<Option<SourceSpan>> {
    let cause = diagnostic
        .args()
        .iter()
        .find_map(|argument| match argument.value() {
            bray_diagnostics::DiagnosticArgValue::ExecutionProofFailure(cause) => Some(*cause),
            _ => None,
        })
        .unwrap_or(FailureCause::DependencyErrors);

    let condition = diagnostic.args().iter().find_map(|argument| match argument.value() {
        bray_diagnostics::DiagnosticArgValue::ContractObligation(condition) => {
            Some(std::sync::Arc::new(condition.clone()))
        }
        _ => None,
    });

    let source = diagnostic
        .labels()
        .iter()
        .find(|label| {
            matches!(
                label.kind(),
                DiagnosticLabelKind::UnprovenContractCondition | DiagnosticLabelKind::ExecutionProofFailure
            )
        })
        .map(DiagnosticLabel::span)
        .or(diagnostic.primary_span())
        .unwrap_or(fallback);

    ExecutionVerificationFailure { condition, source: Some(source), cause }
}

pub(super) fn unrepresentable_condition_diagnostic(source: SourceSpan) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(source.start().bytes()),
        DiagnosticKind::CheckingContractConditionNotPortable,
        SeverityKind::Error,
    )
    .with_primary_span(source)
    .with_label(DiagnosticLabel::primary(
        DiagnosticLabelKind::ContractConditionNotPortable,
        source,
    ))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::StatePortableCondition))
}

pub(super) fn source_span(anchor: SyntaxAnchor) -> SourceSpan {
    SourceSpan::new(anchor.source_id(), anchor.range())
}

pub(super) fn execution_site_span(
    bound: &bray_bound_tree::BoundUnit,
    key: &bray_bound_tree::BoundUnitKey,
    site: bray_bound_tree::BoundExecutionSite,
) -> SourceSpan {
    let anchor = site
        .expression()
        .and_then(|expression| bound.view().expression(expression))
        .map_or(key.source().syntax(), |expression| expression.origin().source_anchor().syntax());

    source_span(anchor)
}

pub(super) fn proof_owner_span(owner: ExecutionProofOwner, source: Option<SyntaxAnchor>) -> Option<SourceSpan> {
    match owner {
        ExecutionProofOwner::Source(anchor, _) => Some(source_span(anchor)),
        ExecutionProofOwner::Imported(_) | ExecutionProofOwner::Premise(..) | ExecutionProofOwner::Indirect(_) => {
            source.map(source_span)
        }
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::{ExecutionVerificationFailure, FailureCause, guarantee_diagnostic};
    use bray_checker::ExecutionObligation;
    use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

    fn span(start: u32) -> SourceSpan {
        SourceSpan::new(SourceId::new(0), TextRange::new(TextSize::new(start), TextSize::new(start + 1)))
    }

    fn proof_owners() -> [super::ExecutionProofOwner; 2] {
        let checked = crate::test_support::compilation(
            r#"
            module app;

            func first()
            {
            }

            func second()
            {
            }
        "#,
        );

        ["first", "second"].map(|name| {
            super::ExecutionProofOwner::Source(
                crate::test_support::source_function_body_key(&checked, name).source().syntax(),
                None,
            )
        })
    }

    #[test]
    fn postcondition_certification_is_not_an_execution_property_failure() {
        let declaration = span(1);
        let dependency = span(3);

        let diagnostic = guarantee_diagnostic(
            ExecutionObligation::Postcondition(declaration.into()),
            declaration,
            ExecutionVerificationFailure {
                condition: None,
                source: dependency,
                cause: FailureCause::Unproven,
            },
        );

        assert_eq!(diagnostic.kind().as_str(), "checking_postcondition_not_proven");
        assert_eq!(diagnostic.primary_span(), Some(declaration));
        assert!(diagnostic.labels().iter().any(|label| label.span() == dependency));
    }

    /// Each cause of a broken promise has its own hint, and the hint that calls a promising function names the
    /// promise.
    #[test]
    fn each_cause_of_a_broken_promise_has_its_hint() {
        use bray_diagnostics::DiagnosticNoteKind as Hint;

        let total = ExecutionObligation::Property(bray_checker::ExecutionProperty::Total, None);

        for (obligation, cause, expected) in [
            (total, FailureCause::UnboundedRecursion, Some(Hint::ShrinkRecursiveArgument)),
            (total, FailureCause::UnboundedLoop, Some(Hint::BoundLoopCounter)),
            (total, FailureCause::Panic, Some(Hint::CheckBeforePanickingOperation)),
            (total, FailureCause::Cancellation, Some(Hint::ReturnOnPromisedPaths)),
            (total, FailureCause::NonReturningPath, Some(Hint::ReturnOnPromisedPaths)),
            (total, FailureCause::MissingEvidence, Some(Hint::CallPromisingDeclaration)),
            (total, FailureCause::ContractMismatch, Some(Hint::CallPromisingDeclaration)),
            (total, FailureCause::Unproven, Some(Hint::CallPromisingDeclaration)),
            (total, FailureCause::DependencyErrors, None),
            (total, FailureCause::Circular, None),
            (
                ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None),
                FailureCause::InputMutation,
                Some(Hint::ChangeLocalCopy),
            ),
            (
                ExecutionObligation::Postcondition(span(1).into()),
                FailureCause::Unproven,
                Some(Hint::EstablishPostcondition),
            ),
        ] {
            let diagnostic = guarantee_diagnostic(
                obligation,
                span(1),
                ExecutionVerificationFailure { condition: None, source: span(3), cause },
            );

            let notes = diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>();

            assert_eq!(notes, Vec::from_iter(expected), "{cause:?}");

            if expected == Some(Hint::CallPromisingDeclaration) {
                assert!(diagnostic.notes()[0].args().iter().any(|argument| matches!(
                    argument.value(),
                    bray_diagnostics::DiagnosticArgValue::ReferencedName(_)
                )));
            }

            bray_testing::assert_goal_state_diagnostic(&diagnostic);
        }
    }

    #[test]
    fn failed_postconditions_retain_the_required_and_actual_condition() {
        let checked = crate::test_support::compilation(
            r#"
            module app;

            func select(pos value: u32) -> u32
                ensures(result > 1)
            {
                return value;
            }

            func forward(pos value: u32) -> u32
                ensures(result > 1)
            {
                return select(value);
            }
        "#,
        );

        let diagnostics = checked.check_diagnostics();

        let failures = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven)
            .collect::<Vec<_>>();

        assert!(!failures.is_empty(), "{diagnostics:#?}");

        for failure in failures {
            assert!(
                failure.args().iter().any(|argument| matches!(argument.value(),
                bray_diagnostics::DiagnosticArgValue::ContractObligation(obligation)
                    if obligation.kind == bray_diagnostics::DiagnosticContractObligationKind::Postcondition
                        && matches!(obligation.required, bray_diagnostics::DiagnosticCondition::Operation { .. })
                        && matches!(obligation.actual, bray_diagnostics::DiagnosticCondition::Operation { .. }))),
                "{failure:#?}"
            );

            let propagated = super::dependency_verification_failure(failure, span(1));

            let condition = failure
                .args()
                .iter()
                .find_map(|argument| match argument.value() {
                    bray_diagnostics::DiagnosticArgValue::ContractObligation(condition) => Some(condition),
                    _ => None,
                })
                .expect("failure carries a contract obligation argument");

            assert_eq!(propagated.condition.as_deref(), Some(condition));
            assert_eq!(propagated.cause, FailureCause::Unproven);

            assert!(failure.labels().iter().any(|label| Some(label.span()) == propagated.source
                && label.kind() == bray_diagnostics::DiagnosticLabelKind::UnprovenContractCondition));
        }
    }

    #[test]
    fn invalid_dependencies_keep_their_specific_cause() {
        let [owner, _] = proof_owners();

        let obligation = ExecutionObligation::Property(bray_checker::ExecutionProperty::Total, None);

        let failure = super::execution_proof_failure(
            &Default::default(),
            owner,
            None,
            obligation,
            Some(ExecutionVerificationFailure {
                condition: None,
                source: Some(span(3)),
                cause: FailureCause::DependencyErrors,
            }),
        )
        .expect("a rejected source dependency retains its failure");

        assert_eq!(failure.source, Some(span(3)));
        assert_eq!(failure.cause, FailureCause::DependencyErrors);

        let diagnostic = guarantee_diagnostic(
            ExecutionObligation::Property(bray_checker::ExecutionProperty::Total, None),
            span(1),
            ExecutionVerificationFailure {
                condition: None,
                source: span(3),
                cause: FailureCause::DependencyErrors,
            },
        );

        assert!(diagnostic.args().iter().any(|argument| matches!(
            argument.value(),
            bray_diagnostics::DiagnosticArgValue::ExecutionProofFailure(FailureCause::DependencyErrors)
        )));

        let propagated = super::dependency_verification_failure(&diagnostic, span(1));

        assert_eq!(propagated.cause, FailureCause::DependencyErrors);
        assert_eq!(propagated.source, Some(span(3)));
    }

    #[test]
    fn incomplete_execution_graphs_without_a_failure_panic() {
        let [owner, missing] = proof_owners();

        let obligation = ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None);

        for graph in [
            Default::default(),
            [((owner, obligation), [(missing, obligation)].into())].into(),
        ] {
            let panic =
                std::panic::catch_unwind(|| super::execution_proof_failure(&graph, owner, None, obligation, None))
                    .expect_err("an incomplete graph needs a recorded source failure");

            let message = panic
                .downcast_ref::<String>()
                .expect("the invariant panic includes its owner context");

            assert!(message.contains("without a recorded failure"), "{message}");
            assert!(message.contains("Source"), "{message}");
        }
    }

    #[test]
    fn unrepresentable_conditions_are_not_reported_as_failed_promises() {
        let diagnostic = super::unrepresentable_condition_diagnostic(span(1));

        bray_testing::assert_goal_state_diagnostic_kind(
            &bray_diagnostics::DiagnosticBag::single(diagnostic),
            bray_diagnostics::DiagnosticKind::CheckingContractConditionNotPortable,
        );
    }

    #[test]
    fn failing_call_preconditions_retain_the_condition_in_total_execution_diagnostics() {
        let checked = crate::test_support::compilation(
            r#"
            module app;

            func checked(pos value: u32)
                requires(assert(value > 3))
                executes(total)
            {
            }

            func forward(pos value: u32)
                executes(total)
            {
                checked(value);
            }
        "#,
        );

        let diagnostics = checked.check_diagnostics();

        let failure = diagnostics
            .iter()
            .find(|diagnostic| {
                diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven
            })
            .unwrap_or_else(|| panic!("{diagnostics:#?}"));

        assert!(
            failure.args().iter().any(|argument| matches!(argument.value(),
            bray_diagnostics::DiagnosticArgValue::ContractObligation(obligation)
                if obligation.kind == bray_diagnostics::DiagnosticContractObligationKind::CallRequirement
                    && matches!(obligation.required, bray_diagnostics::DiagnosticCondition::Operation { .. })
                    && matches!(obligation.actual, bray_diagnostics::DiagnosticCondition::Operation { .. }))),
            "{failure:#?}"
        );
    }

    /// Code after a caught panic runs, so it must meet the same guarantees as other paths.
    #[test]
    fn code_after_a_caught_panic_keeps_its_guarantees() {
        use bray_diagnostics::DiagnosticKind;

        for (result, steps, expected) in [
            ("0", "", None),
            ("0", "count();", None),
            ("42", "", Some(DiagnosticKind::CheckingPostconditionNotProven)),
            ("0", "loop { }", Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven)),
            (
                "0",
                "loop_after_failure();",
                Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            ),
        ] {
            let source = format!(
                r#"
                module app;

                func fail() {{ panic("failed"); }}

                func loop_after_failure()
                {{
                    _ = catch {{ fail(); return; }};

                    loop {{ }}
                }}

                func stop(pos code: u32, pos at: u32) {{ if code == at {{ panic("stopped"); }} }}

                func pick(pos code: u32) -> u32
                    when(code == 3) {{ ensures(result == 1) }}
                {{
                    if code == 3 {{ return 1; }}

                    return 40;
                }}

                func count()
                {{
                    let mut index: u32 = 0;

                    while index < 10
                    {{
                        _ = catch stop(index, 3);
                        index += 1;
                    }}
                }}

                func first(pos code: u32, pos other: u32) -> u32
                    ensures(result < 10)
                {{
                    let found = pick(code);

                    _ = catch
                    {{
                        if other == 0 {{ panic("failed"); }}
                        if other == 1 {{ panic("failed"); }}
                        if other == 2 {{ panic("failed"); }}
                        if other == 3 {{ panic("failed"); }}
                    }};

                    if code == 3 {{ return found; }}

                    return 0;
                }}

                func last_digit(pos value: u32) -> u32
                    ensures(result < 10)
                {{
                    let mut index: u32 = 0;

                    while index < 3 {{ index += 1; }}

                    let caught = catch value % 10;

                    match consume caught
                    {{
                        case Ok(digit) {{ return digit; }}
                        case Error(_) {{ return 0; }}
                    }}
                }}

                func zero(pos code: u32) -> u32
                    ensures(result < 1)
                {{
                    let caught = catch
                    {{
                        stop(code, 1); stop(code, 2); stop(code, 3); stop(code, 4); stop(code, 5);
                        stop(code, 6); stop(code, 7); stop(code, 8); stop(code, 9); stop(code, 10);
                        yield code * 0;
                    }};

                    match consume caught
                    {{
                        case Ok(value) {{ return value; }}
                        case Error(_) {{ return 0; }}
                    }}
                }}

                func small() -> u32
                    ensures(result < 1)
                {{
                    _ = catch fail();

                    return {result};
                }}

                struct Countdown {{ mut left: u32; }}

                impl CountdownIterator = Countdown(Iterator)
                {{
                    type Element = u32;

                    mut func next() -> u32?
                    {{
                        if self.left == 0 {{ return none; }}

                        self.left = self.left - 1;

                        _ = catch fail();
                        {steps}

                        return self.left;
                    }}
                }}

                struct Countdowns {{ left: u32; }}

                impl CountdownsIterable = Countdowns(Iterable)
                {{
                    type Element = u32;
                    type Cursor = Countdown;

                    consume func iterate() -> Countdown {{ return {{ left = self.left }}; }}
                }}

                func drain(pos values: Countdowns)
                    executes(total)
                {{
                    for value in move values {{ _ = value; }}
                }}
            "#
            );

            let application = crate::test_support::compilation(&source);
            let diagnostics = application.check_diagnostics();

            let kinds = diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>();

            assert_eq!(kinds, Vec::from_iter(expected), "{source}: {diagnostics:#?}");
        }
    }

    #[test]
    fn failing_call_preconditions_name_the_passed_copy() {
        let checked = crate::test_support::compilation(
            r#"
            module app;

            func checked(pos value: u32)
                requires(value > 3)
                executes(total)
            {
            }

            func forward(flag: bool, a: u32, b: u32)
                executes(total)
            {
                let mut x: u32 = 0;
                let mut y: u32 = 0;

                if flag { x = a; y = a; } else { x = b; y = b; }

                checked(y);
            }
        "#,
        );

        let diagnostics = checked.check_diagnostics();

        let operands = diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.args())
            .find_map(|argument| match argument.value() {
                bray_diagnostics::DiagnosticArgValue::ContractObligation(obligation) => match &obligation.actual {
                    bray_diagnostics::DiagnosticCondition::Operation { operands, .. } => Some(operands),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_else(|| panic!("{diagnostics:#?}"));

        let bray_diagnostics::DiagnosticCondition::Source(passed) = &operands[0] else {
            panic!("the requirement names the passed copy: {operands:#?}");
        };

        assert_eq!(passed.bounded(), "y");
    }

    #[test]
    fn execution_failures_identify_the_operation_and_preserve_its_cause() {
        for (body, expected) in [
            (
                r#"while forever
                    {
                    }"#,
                FailureCause::UnboundedLoop,
            ),
            (
                r#"while forever
                    {
                        continue;
                    }"#,
                FailureCause::UnboundedLoop,
            ),
            (
                r#"loop
                    {
                    }"#,
                FailureCause::UnboundedLoop,
            ),
            (r#"panic("failure");"#, FailureCause::Panic),
        ] {
            let source = format!(
                r#"
                module app;

                func probe(pos forever: bool)
                    executes(total)
                {{
                    {body}
                }}
            "#
            );

            let application = crate::test_support::compilation(&source);
            let diagnostics = application.check_diagnostics();

            let failure = diagnostics
                .iter()
                .find(|diagnostic| {
                    diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven
                })
                .unwrap_or_else(|| panic!("{diagnostics:#?}"));

            let cause = failure
                .args()
                .iter()
                .find_map(|argument| match argument.value() {
                    bray_diagnostics::DiagnosticArgValue::ExecutionProofFailure(cause) => Some(*cause),
                    _ => None,
                })
                .expect("execution failure retains its typed cause");

            assert_eq!(cause, expected, "{body}: the operation retains its specific cause");

            let location = failure
                .labels()
                .iter()
                .find(|label| label.kind() == bray_diagnostics::DiagnosticLabelKind::ExecutionProofFailure)
                .expect("failure labels its owning operation")
                .span();

            let input = application.source(location.source_id()).expect("loop source");
            let start = usize::try_from(location.start().bytes()).expect("source offset fits");
            let end = usize::try_from(location.end().bytes()).expect("source offset fits");

            assert_eq!(input.text()[start..end].trim(), body.trim_end_matches(';'));
        }
    }
}
