use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, BoundReferenceTarget, BoundSourceAnchor,
    BoundStructuredExpressionKind, CheckedSemanticSelections, IndexTarget, SelectedOperation, SemanticSelection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticBag, DiagnosticCondition,
    DiagnosticContractObligation, DiagnosticContractObligationKind, DiagnosticExecutionProofFailure,
    DiagnosticExpressionCategory, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticOwnedInputChange, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticType, DiagnosticWitnessTransfer, SeverityKind,
};
use bray_ir::MirRequiredProof;
use bray_source::{SourceSpan, TextRange, TextSize};
use bray_symbols::{AnySymbolId, CallableInstanceData, ConstantTermId, PredicateDomain, TypeId};
use bray_syntax::SyntaxKind;

use super::obligations::{
    MissingProof, Postcondition, TransferredWitness, UnprovenPostcondition, UnprovenRequirement, UnprovenValue,
};
use crate::diagnostic::{expression_category, expression_snippet, expression_span};
use crate::portable_condition::{body_condition, condition_over, portable_condition};
use crate::type_check::{array_generator_diagnostic, iteration_problem, source_length_problem};
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

/// Returns the requirement of the call at `source` as the callee states it, and the part `missing` of it that the call
/// lacks, or all of it, as the body passes it. `callable` states the requirement of a memory operation that the source doesn't
/// write as a call, such as access to a raw place.
pub fn call_obligation<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    source: BoundSourceAnchor,
    callable: Option<CallableInstanceData>,
    kind: DiagnosticContractObligationKind,
    condition: Option<ConstantTermId>,
    missing: Option<ConstantTermId>,
) -> CheckerQueryResult<DiagnosticContractObligation, C::UpstreamError> {
    let (required, actual) = match (invocation(request, selections, source), callable) {
        (Some((_, selection)), _) => inputs(request, selection)?,
        (None, Some(callable)) => raw_place_inputs(request, selections, source, callable)?,
        (None, None) => (Vec::new(), Vec::new()),
    };

    let described = |condition: Option<ConstantTermId>, inputs: &[DiagnosticCondition]| match condition {
        Some(condition) => condition_over(request.context(), condition, inputs),
        None => Ok(DiagnosticCondition::Unknown),
    };

    Ok(DiagnosticContractObligation {
        kind,
        required: described(condition, &required)?,
        actual: described(missing.or(condition), &actual)?,
    })
}

/// Creates the errors for the requirements of calls that a body doesn't establish. `compile_time` says whether the body
/// is evaluated at compile time, where no requirement can be checked instead.
pub fn unproven_requirement_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    unproven: &[UnprovenRequirement],
    compile_time: bool,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for requirement in unproven {
        let source = requirement
            .source
            .unwrap_or_else(|| panic!("{:?} calls from a body that has source", requirement.operation));

        let span = request.source(source).span();
        let invocation = invocation(request, selections, source);

        let kind = if requirement.cleanup {
            DiagnosticContractObligationKind::CleanupRequirement
        } else {
            DiagnosticContractObligationKind::CallRequirement
        };

        let obligation = call_obligation(
            request,
            selections,
            source,
            requirement.callable.filter(|_| requirement.memory),
            kind,
            requirement.condition,
            requirement.missing,
        )?;

        let category = invocation.map_or(DiagnosticExpressionCategory::ControlFlow, |(expression, _)| {
            expression_category(
                request
                    .view()
                    .expression(expression)
                    .expect("a selected call belongs to its body"),
            )
        });

        let trusted = requirement.domain == PredicateDomain::Trusted;

        let note = if trusted {
            DiagnosticNoteKind::TrustedObligationEvidenceRequired
        } else if requirement.domain == PredicateDomain::Execution {
            DiagnosticNoteKind::ExecutionRequirementEvidenceRequired
        } else if compile_time {
            DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired
        } else {
            DiagnosticNoteKind::RequirementEvidenceRequired
        };

        let mut diagnostic = Diagnostic::new(
            DiagnosticId::from_index(diagnostics.len()),
            match requirement.domain {
                PredicateDomain::Value => DiagnosticKind::CheckingRequirementNotProven,
                PredicateDomain::Trusted => DiagnosticKind::CheckingTrustedObligationNotProven,
                PredicateDomain::Execution => DiagnosticKind::CheckingExecutionRequirementNotProven,
            },
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_arg(DiagnosticArg::expression_category(category))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
        .with_note(DiagnosticNote::new(note))
        .with_arg(DiagnosticArg::contract_obligation(obligation))
        .with_arg(DiagnosticArg::execution_proof_failure(
            DiagnosticExecutionProofFailure::Unproven,
        ));

        if let Some(callable) = requirement.callable {
            let callable = callable.definition().symbol();

            let callable_label = if trusted {
                DiagnosticLabelKind::TrustedCallable
            } else {
                DiagnosticLabelKind::RequiringCallable
            };

            if let Some(name) = request.member_name(callable)? {
                diagnostic = diagnostic.with_label(
                    DiagnosticLabel::secondary(callable_label, span)
                        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&name))),
                );
            }

            if let Some(anchor) = request.symbols().declaration_syntax_anchor(callable) {
                diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                    DiagnosticRelatedLocationKind::RequirementOrigin,
                    request.source_syntax(anchor).span(),
                ));
            }
        }

        diagnostics.add(with_evidence_ends(request, diagnostic, &requirement.evidence_ends));
    }

    Ok(diagnostics)
}

/// Creates the errors for what a body has to prove at the end of some blocks and doesn't: that a conditional or a loop
/// that gives a value needs no else body, that the end of a body that has to return a result is never reached, and that
/// an array generator fills its array. `result` is the body's result type.
pub fn missing_proof_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    missing: &[MissingProof],
    result: Option<TypeId>,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for MissingProof { source, required, elements } in missing {
        let span = request.source(*source).span();
        let id = DiagnosticId::from_index(diagnostics.len());

        let diagnostic = match required {
            MirRequiredProof::NoElseBody => {
                Diagnostic::new(id, DiagnosticKind::CheckingElseBodyRequired, SeverityKind::Error)
                    .with_primary_span(span)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ConditionCanFail, span))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::AddElseBody))
            }
            MirRequiredProof::NoResult => {
                // A result type that is already wrong has its own error.
                let result = result.expect("a body that has to return a result has a result type");

                let expected = match crate::diagnostic::diagnostic_type(request.context(), result)? {
                    DiagnosticType::Error => continue,
                    expected => expected,
                };

                let anchor = request.unit().key().source().syntax();
                let span = SourceSpan::new(anchor.source_id(), anchor.range());

                let name = request
                    .containing_callable()
                    .and_then(|callable| request.symbols().member_name(callable.into_any()))
                    .map_or_else(
                        || {
                            DiagnosticArg::new(
                                DiagnosticArgName::DeclarationName,
                                DiagnosticArgValue::SyntaxKind(anchor.syntax_kind()),
                            )
                        },
                        |name| DiagnosticArg::declaration_name(DiagnosticName::of(&name)),
                    );

                Diagnostic::new(id, DiagnosticKind::CheckingCallableResultRequired, SeverityKind::Error)
                    .with_primary_span(span)
                    .with_arg(name)
                    .with_arg(DiagnosticArg::expected_type(expected))
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::CallableResultRequired, span))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::ReturnRequiredResult))
            }
            MirRequiredProof::RangeFillsArray { array, .. } | MirRequiredProof::ElementsFillArray { array, .. } => {
                let problem = source_length_problem(request, *array, *elements)?;
                let span = expression_span(request, iterated_expression(request, *source));

                array_generator_diagnostic(id, span, problem, DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength)
            }
            MirRequiredProof::OneYield { array, .. } => array_generator_diagnostic(
                id,
                span,
                iteration_problem(request, *array, false)?,
                DiagnosticNoteKind::ArrayGeneratorMustYieldOncePerElement,
            ),
            MirRequiredProof::NoBreak { array } => array_generator_diagnostic(
                id,
                span,
                iteration_problem(request, *array, true)?,
                DiagnosticNoteKind::ArrayGeneratorMustNotBreak,
            ),
        };

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}

/// Creates the errors for what the types of values require and the body that creates or changes them doesn't establish.
pub fn unproven_value_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unproven: &[UnprovenValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();
    let value = [Some(DiagnosticName::keyword(SyntaxKind::SelfValueKeyword))];

    for UnprovenValue { source, declaration, condition, trusted } in unproven {
        let source = source.expect("only a body that has source creates or changes values");
        let span = request.source(source).span();

        let condition = condition
            .map(|condition| portable_condition(request.context(), condition, &value))
            .transpose()?
            .unwrap_or(DiagnosticCondition::Unknown);

        let obligation = DiagnosticContractObligation {
            kind: DiagnosticContractObligationKind::TypeRequirement,
            required: condition.clone(),
            actual: condition,
        };

        let (kind, note) = if *trusted {
            (
                DiagnosticKind::CheckingTrustedObligationNotProven,
                DiagnosticNoteKind::TrustedObligationEvidenceRequired,
            )
        } else {
            (
                DiagnosticKind::CheckingRequirementNotProven,
                DiagnosticNoteKind::RequirementEvidenceRequired,
            )
        };

        let mut diagnostic = Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
            .with_note(DiagnosticNote::new(note))
            .with_arg(DiagnosticArg::contract_obligation(obligation))
            .with_arg(DiagnosticArg::execution_proof_failure(
                DiagnosticExecutionProofFailure::Unproven,
            ));

        if let Some(anchor) = request.symbols().declaration_syntax_anchor(*declaration) {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementOrigin,
                request.source_syntax(anchor).span(),
            ));
        }

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}

/// Creates the errors for copies and partial moves of values that carry trusted guarantees.
pub fn witness_transfer_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    transferred: &[TransferredWitness],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for TransferredWitness { kind, source, guarantee } in transferred {
        let source = request.source(source.expect("only a body that has source copies or moves values"));

        let transfer = DiagnosticArg::witness_transfer(DiagnosticWitnessTransfer {
            kind: *kind,
            carrier: DiagnosticCondition::Source(source.snippet()),
            guarantee: body_condition(request.context(), guarantee)?,
        });

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
                SeverityKind::Error,
            )
            .with_primary_span(source.span())
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::UnestablishedCondition,
                source.span(),
            ))
            .with_note(
                DiagnosticNote::new(DiagnosticNoteKind::TrustedWitnessTransferRequired).with_arg(transfer.clone()),
            )
            .with_arg(transfer),
        );
    }

    Ok(diagnostics)
}

/// Creates the errors for the requirements of a type's own finalizer or destructor that don't follow from what the type
/// requires of every value. `declaration` is the type's, `unfollowed` has each requirement with the place that states it,
/// and `inputs` names the inputs of the body.
pub fn unfollowed_requirement_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    declaration: AnySymbolId,
    unfollowed: &[(ConstantTermId, SourceSpan)],
    inputs: &[Option<DiagnosticName>],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for (condition, span) in unfollowed {
        let condition = portable_condition(request.context(), *condition, inputs)?;

        let obligation = DiagnosticContractObligation {
            kind: DiagnosticContractObligationKind::CleanupRequirement,
            required: condition.clone(),
            actual: condition,
        };

        let mut diagnostic = Diagnostic::new(
            DiagnosticId::from_index(diagnostics.len()),
            DiagnosticKind::CheckingRequirementNotProven,
            SeverityKind::Error,
        )
        .with_primary_span(*span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, *span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::LifecycleRequirementFromType))
        .with_arg(DiagnosticArg::contract_obligation(obligation))
        .with_arg(DiagnosticArg::execution_proof_failure(
            DiagnosticExecutionProofFailure::Unproven,
        ));

        if let Some(anchor) = request.symbols().declaration_syntax_anchor(declaration) {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementOrigin,
                request.source_syntax(anchor).span(),
            ));
        }

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}

/// Creates the errors for what the declaration of a body promises and the body doesn't establish. `inputs` names the
/// inputs of the body, and `clauses` has each promise with the place that states it.
pub fn unproven_postcondition_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unproven: &[UnprovenPostcondition],
    inputs: &[Option<DiagnosticName>],
    clauses: &[(Postcondition, SourceSpan)],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut lacking = BTreeMap::<_, (BTreeSet<_>, BTreeSet<_>)>::new();

    for postcondition in unproven {
        let source = postcondition
            .source
            .expect("only a body that has source declares postconditions");

        let (completions, ends) = lacking.entry(postcondition.clause).or_default();

        completions.insert(completion_span(request, source));
        ends.extend(postcondition.evidence_ends.iter().copied());
    }

    let mut diagnostics = DiagnosticBag::new();

    for (clause, (completions, ends)) in lacking {
        let (promise, span) = clauses[clause];

        let condition = promise
            .condition
            .map(|condition| portable_condition(request.context(), condition, inputs))
            .transpose()?
            .unwrap_or(DiagnosticCondition::Unknown);

        let obligation = DiagnosticArg::contract_obligation(DiagnosticContractObligation {
            kind: DiagnosticContractObligationKind::Postcondition,
            required: condition.clone(),
            actual: condition,
        });

        let cause = DiagnosticArg::execution_proof_failure(DiagnosticExecutionProofFailure::Unproven);

        let (kind, hint) = if promise.trusted {
            (
                DiagnosticKind::CheckingTrustedObligationNotProven,
                DiagnosticNoteKind::TrustedObligationEvidenceRequired,
            )
        } else {
            (
                DiagnosticKind::CheckingPostconditionNotProven,
                DiagnosticNoteKind::EstablishPostcondition,
            )
        };

        let diagnostic = Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_arg(cause.clone())
            .with_arg(obligation.clone())
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ContractNotVerified, span))
            .with_note(DiagnosticNote::new(hint));

        let diagnostic = with_evidence_ends(request, diagnostic, &ends);

        diagnostics.add(completions.into_iter().fold(diagnostic, |diagnostic, completion| {
            diagnostic.with_label(
                DiagnosticLabel::secondary(DiagnosticLabelKind::UnprovenContractCondition, completion)
                    .with_arg(obligation.clone())
                    .with_arg(cause.clone()),
            )
        }));
    }

    Ok(diagnostics)
}

/// Points at the operations that ended the evidence for a trusted condition.
fn with_evidence_ends<'a, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    diagnostic: Diagnostic,
    ends: impl IntoIterator<Item = &'a BoundSourceAnchor>,
) -> Diagnostic {
    ends.into_iter().fold(diagnostic, |diagnostic, end| {
        diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::TrustedEvidenceEnd,
            request.source(*end).span(),
        ))
    })
}

/// Returns the source of a completion. A body that runs off its end completes at its closing brace.
fn completion_span<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    source: BoundSourceAnchor,
) -> SourceSpan {
    let span = request.source(source).span();

    if !matches!(
        source.syntax().syntax_kind(),
        SyntaxKind::CallableBodyBlockExpression | SyntaxKind::BlockExpression
    ) {
        return span;
    }

    let end = span.range().end();

    let brace = end
        .checked_sub(TextSize::new(1))
        .expect("the block of a checked body ends with a brace");

    SourceSpan::new(span.source_id(), TextRange::new(brace, end))
}

/// Creates the error for a postcondition that mentions an input of its body, although the body changes or moves it.
pub fn changed_input_diagnostic(
    id: DiagnosticId,
    mention: SourceSpan,
    input: DiagnosticName,
    change: DiagnosticOwnedInputChange,
) -> Diagnostic {
    Diagnostic::new(id, DiagnosticKind::CheckingPostconditionChangedOwnedInput, SeverityKind::Error)
        .with_primary_span(mention)
        .with_arg(DiagnosticArg::referenced_name(input))
        .with_arg(DiagnosticArg::owned_input_change(change))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ChangedOwnedInput, mention))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::BorrowMentionedInput))
}

/// Returns what the generator iteration at a source iterates over.
fn iterated_expression<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    source: BoundSourceAnchor,
) -> BoundExpressionId {
    let iterated = request
        .unit()
        .tree()
        .expressions()
        .find_map(|(_, expression)| match expression {
            BoundExpression::Generator(iteration) if iteration.origin().source_anchor() == source => {
                Some(iteration.source())
            }
            _ => None,
        });

    iterated.expect("only a generator iteration requires its range to fill an array")
}

/// Returns the expression that makes a call, and what it selected.
fn invocation<'a, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &'a CheckedSemanticSelections,
    source: BoundSourceAnchor,
) -> Option<(BoundExpressionId, &'a SemanticSelection)> {
    request
        .unit()
        .tree()
        .expressions()
        .filter(|(_, expression)| expression.origin().source_anchor() == source)
        .find_map(|(id, _)| Some((id, selections.expression(id)?)))
        .filter(|(_, selection)| raw_index(selection).is_none())
}

/// Returns the raw place target of an index selection, as in `p[i]` or `p[a..b]`.
const fn raw_index(selection: &SemanticSelection) -> Option<IndexTarget> {
    match selection {
        SemanticSelection::Operation(SelectedOperation::Index {
            target: target @ (IndexTarget::RawElement | IndexTarget::RawRange),
            ..
        }) => Some(*target),
        _ => None,
    }
}

type Inputs = Vec<DiagnosticCondition>;

/// Returns the place that an expression borrows, or the expression itself when it isn't a borrow, without any `trusted`
/// around either.
fn borrowed_place<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> BoundExpressionId {
    match request.view().expression(expression) {
        Some(BoundExpression::Structured(borrow)) if borrow.kind() == BoundStructuredExpressionKind::Borrow => {
            let [place] = borrow.operands() else {
                panic!("borrow {expression:?} has one operand");
            };

            *place
        }
        Some(BoundExpression::Structured(boundary))
            if boundary.kind() == BoundStructuredExpressionKind::TrustBoundary =>
        {
            let [trusted] = boundary.operands() else {
                panic!("trust boundary {expression:?} has one operand");
            };

            borrowed_place(request, *trusted)
        }
        _ => expression,
    }
}

/// Returns how the inputs of a call are shown as the callee declares them and as the caller supplies them.
fn inputs<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selection: &SemanticSelection,
) -> CheckerQueryResult<(Inputs, Inputs), C::UpstreamError> {
    let mut inputs = Vec::new();

    for input in selection.inputs() {
        let Some(ordinal) = selection.input_ordinal(input.root()) else {
            continue;
        };

        let declared = match input.reference() {
            Some(BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(_))) => {
                Some(DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword))
            }
            Some(BoundReferenceTarget::Surface(symbol)) => {
                request.member_name(symbol)?.as_ref().map(DiagnosticName::of)
            }
            _ => None,
        };

        let declared = declared.map_or(DiagnosticCondition::Argument(ordinal.raw()), |name| {
            DiagnosticCondition::Named(vec![name])
        });

        // The callee evaluates a default itself, so only its name is known. A borrowed argument is named by its place.
        let supplied = match input.expression() {
            Some(expression) => {
                DiagnosticCondition::Source(expression_snippet(request, borrowed_place(request, expression)))
            }
            None => declared.clone(),
        };

        inputs.push((ordinal, declared, supplied));
    }

    inputs.sort_unstable_by_key(|(ordinal, _, _)| *ordinal);

    Ok(inputs.into_iter().map(|(_, declared, supplied)| (declared, supplied)).unzip())
}

/// Returns how the inputs of the declaration whose contract an access to a raw place keeps are shown: by their declared
/// names, and as the pointer that the source dereferences. The declaration's inputs are the pointer and borrows of it.
fn raw_place_inputs<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    source: BoundSourceAnchor,
    callable: CallableInstanceData,
) -> CheckerQueryResult<(Inputs, Inputs), C::UpstreamError> {
    let (parameters, receiver) = request
        .symbols()
        .callable_parameters_and_receiver(callable.definition().callable_symbol())
        .expect("a raw place contract comes from a declared callable");

    assert!(receiver.is_none(), "a raw place contract has no receiver: {callable:?}");

    let place = request
        .unit()
        .tree()
        .expressions()
        .filter(|(_, expression)| expression.origin().source_anchor() == source)
        .find_map(|(id, _)| raw_place(request, selections, id))
        .unwrap_or_else(|| panic!("a raw place access at {source:?} dereferences a pointer"));

    let mut declared = Vec::with_capacity(parameters.len());

    for parameter in parameters {
        let name = request
            .member_name(AnySymbolId::CallableParameter(*parameter))?
            .expect("a raw place contract names its parameters");

        declared.push(DiagnosticCondition::Named(vec![DiagnosticName::of(name)]));
    }

    // An element is shown as the pointer offset to it. A range also supplies its bounds, after the owner and the
    // pointer.
    let pointer = value_condition(request, place.pointer)?;

    let supplied = match place.selector {
        RawSelector::Target => vec![pointer; declared.len()],
        RawSelector::Element(index) => vec![offset_condition(request, pointer, index)?; declared.len()],
        RawSelector::Range(start, end) => {
            assert_eq!(
                declared.len(),
                4,
                "a raw range contract takes an owner, a pointer and two bounds"
            );

            let element = offset_condition(request, pointer, start)?;

            vec![
                element.clone(),
                element,
                value_condition(request, start)?,
                value_condition(request, end)?,
            ]
        }
    };

    Ok((declared, supplied))
}

/// Shows a value by the name it declares, or else by its source.
fn value_condition<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    value: BoundExpressionId,
) -> CheckerQueryResult<DiagnosticCondition, C::UpstreamError> {
    // A name can share its source with a whole raw place access, so it is shown by the name it declares.
    Ok(match request.view().expression(value) {
        Some(BoundExpression::Name(name)) if let BoundReferenceTarget::Surface(symbol) = name.target() => {
            let name = request.member_name(symbol)?.expect("a named value has a name");

            DiagnosticCondition::Named(vec![DiagnosticName::of(name)])
        }
        Some(BoundExpression::Name(name))
            if let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) = name.target() =>
        {
            let binding = request
                .unit()
                .local_symbols()
                .binding(binding)
                .expect("a named binding belongs to its unit");

            DiagnosticCondition::Named(vec![DiagnosticName::of(binding.name())])
        }
        _ => DiagnosticCondition::Source(expression_snippet(request, value)),
    })
}

/// Shows the pointer `index` elements after `pointer`, as `core.memory.offset` forms it.
fn offset_condition<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    pointer: DiagnosticCondition,
    index: BoundExpressionId,
) -> CheckerQueryResult<DiagnosticCondition, C::UpstreamError> {
    let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("RawPointerOffset")
        .expect("the raw pointer offset key is well formed");

    let offset = request
        .context()
        .available_compiler_known_symbols()
        .declaration_symbol::<bray_symbols::FunctionSymbolId>(&key)
        .expect("a raw place access has raw memory, which declares the pointer offset");

    Ok(DiagnosticCondition::Application {
        path: crate::diagnostic::declaration_path(request.context(), offset.into())?,
        types: Vec::new(),
        arguments: vec![pointer, value_condition(request, index)?],
    })
}

/// The raw place that an expression names or borrows.
struct RawPlace {
    /// The raw data pointer.
    pointer: BoundExpressionId,
    selector: RawSelector,
}

enum RawSelector {
    /// The target, as in `p.*`.
    Target,
    /// An element, as in `p[i]`.
    Element(BoundExpressionId),
    /// A range of elements, as in `p[a..b]`.
    Range(BoundExpressionId, BoundExpressionId),
}

/// Returns the outermost raw place in the place that an expression names or borrows.
fn raw_place<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    expression: BoundExpressionId,
) -> Option<RawPlace> {
    let mut current = borrowed_place(request, expression);

    loop {
        match request.view().expression(current)? {
            BoundExpression::MemberAccess(member) => {
                if member.selector() == Some(&BoundMemberSelector::Target) {
                    return Some(RawPlace {
                        pointer: member.receiver(),
                        selector: RawSelector::Target,
                    });
                }

                current = member.receiver();
            }
            BoundExpression::Structured(index)
                if matches!(
                    index.kind(),
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                ) =>
            {
                let pointer = *index.operands().first()?;

                match selections.expression(current).and_then(raw_index) {
                    Some(IndexTarget::RawElement) => {
                        let selector = RawSelector::Element(*index.operands().get(1)?);

                        return Some(RawPlace { pointer, selector });
                    }
                    Some(_) => {
                        let bounds = index.slice_bounds()?;
                        let selector = RawSelector::Range(bounds.lower()?, bounds.upper()?);

                        return Some(RawPlace { pointer, selector });
                    }
                    None => current = pointer,
                }
            }
            _ => return None,
        }
    }
}
