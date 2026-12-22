use bray_diagnostics::{
    Diagnostic, DiagnosticAlignmentKind, DiagnosticArg, DiagnosticArrayGeneratorCardinalityProblem,
    DiagnosticArrayLength, DiagnosticCallbackStateProblem, DiagnosticConstructionInputRejection,
    DiagnosticExpressionCategory, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticLayoutOption, DiagnosticLayoutProblem, DiagnosticMemoryOperation, DiagnosticNamedType, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticPatternCoverage, DiagnosticPatternMissingCase, DiagnosticPropagationProblem,
    DiagnosticRejectedSelectionCandidate, DiagnosticSelectionCandidate, DiagnosticSelectionCandidateIdentity,
    DiagnosticSelectionCandidateSignature, DiagnosticSelectionCandidates, DiagnosticSelectionKind,
    DiagnosticSelectionRejectionReason, DiagnosticSelectionRejections, DiagnosticSourceInput,
    DiagnosticSourceInputOrigin, DiagnosticStorageAccess, DiagnosticStorageAccessPurpose, DiagnosticStorageProjection,
    DiagnosticStorageRoot, DiagnosticType, DiagnosticTypeArgument, DiagnosticUnionTagProblem, SeverityKind,
};
use bray_source::TextSize;

use crate::renderer::DiagnosticRenderer;
use crate::{DiagnosticLocale, RenderedDiagnosticNoteKind};

#[test]
fn layout_overflow_identifies_the_source_type_and_target() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingTypeLayoutOverflow,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_type(DiagnosticType::Array {
        element: Box::new(DiagnosticType::I32),
        length: Box::new(bray_diagnostics::DiagnosticCondition::Unknown),
    }))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "the storage size of [i32; unknown value] exceeds the addressable range of target 'x86_64-unknown-linux-gnu'"
    );
}

#[test]
fn types_are_spelled_as_in_source() {
    let name = crate::test_support::name;
    let named = |text| DiagnosticNamedType::new([name(text)], []);

    let borrow = |target| DiagnosticType::Borrow {
        kind: bray_diagnostics::DiagnosticBorrowKind::Shared,
        target: Box::new(target),
    };

    let boxed = |storage: Option<DiagnosticType>, target| DiagnosticType::OwnedIndirection {
        storage: storage.map(Box::new),
        target: Box::new(target),
    };

    let slice = || DiagnosticType::Slice(Box::new(DiagnosticType::U8));
    let view = || DiagnosticType::TraitView(named("Sink"));

    for (ty, expected) in [
        (DiagnosticType::TypeParameter(name("T")), "T"),
        (DiagnosticType::Tuple(vec![DiagnosticType::I32]), "(i32,)"),
        (DiagnosticType::Tuple(vec![DiagnosticType::I32, slice()]), "(i32, [u8])"),
        (DiagnosticType::FlexibleArray(Box::new(DiagnosticType::U8)), "[u8; ..]"),
        (DiagnosticType::Nullable(Box::new(DiagnosticType::U8)), "u8?"),
        (DiagnosticType::Nullable(Box::new(borrow(DiagnosticType::U8))), "(&u8)?"),
        (borrow(DiagnosticType::Nullable(Box::new(DiagnosticType::U8))), "&u8?"),
        (borrow(view()), "&view Sink"),
        (boxed(None, view()), "box view Sink"),
        (boxed(None, slice()), "box ([u8])"),
        (boxed(Some(DiagnosticType::Named(named("Pool"))), slice()), "box[Pool] [u8]"),
        (
            DiagnosticType::TypeValuedMember {
                subject: Box::new(borrow(DiagnosticType::TypeParameter(name("T")))),
                application: DiagnosticNamedType::new(
                    [name("Reads")],
                    [DiagnosticTypeArgument::Type(DiagnosticType::U8)],
                ),
                member: name("Item"),
            },
            "(&T)(Reads<u8>).Item",
        ),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingIncompatibleExpressionType,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::expected_type(ty))
        .with_arg(DiagnosticArg::actual_type(DiagnosticType::Unit));

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("expected {expected}, but found unit")
        );
    }
}

#[test]
fn endless_types_are_named_with_a_way_out() {
    let span = bray_source::SourceSpan::new(
        bray_source::SourceId::new(0),
        bray_source::TextRange::new(TextSize::new(4), TextSize::new(12)),
    );

    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::CheckingEndlessType, SeverityKind::Error)
        .with_arg(DiagnosticArg::actual_type(DiagnosticType::Unit))
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::EndlessType, span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ContainSameOrSmallerTypes));

    let rendered = DiagnosticRenderer::new(DiagnosticLocale::English).render(&diagnostic);

    assert_eq!(
        rendered.message(),
        "the parts of unit never end, because they contain ever larger versions of the same type"
    );

    assert_eq!(rendered.primary_span(), diagnostic.primary_span());

    assert_eq!(rendered.labels()[0].message(), "this code uses a value of the endless type");

    assert_eq!(rendered.notes()[0].rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        rendered.notes()[0].message(),
        "let the type contain itself only with the same or smaller type arguments"
    );
}

#[test]
fn inapplicable_members_are_named_with_their_type() {
    let span = bray_source::SourceSpan::new(
        bray_source::SourceId::new(0),
        bray_source::TextRange::new(TextSize::new(4), TextSize::new(12)),
    );

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingInapplicableMember,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("Cursor")))
    .with_arg(DiagnosticArg::actual_type(DiagnosticType::Unit))
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InapplicableMember, span))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::MeetMemberImplementation));

    let rendered = DiagnosticRenderer::new(DiagnosticLocale::English).render(&diagnostic);

    assert_eq!(rendered.message(), "member 'Cursor' isn't available for unit");
    assert_eq!(rendered.primary_span(), diagnostic.primary_span());

    assert_eq!(
        rendered.labels()[0].message(),
        "the implementation that declares this member doesn't apply to the type"
    );

    assert_eq!(rendered.notes()[0].rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        rendered.notes()[0].message(),
        "Use a type that matches the subject and the `with(...)` clause of the implementation that declares the member."
    );
}

#[test]
fn scoped_selection_failures_identify_enter_and_exit() {
    let renderer = DiagnosticRenderer::english();

    for (kind, expected) in [
        (DiagnosticSelectionKind::ScopeEnter, "no applicable scope enter candidate"),
        (DiagnosticSelectionKind::ScopeExit, "no applicable scope exit candidate"),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingNoApplicableCandidate,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::selection_kind(kind));

        let rendered = renderer.render(&diagnostic);

        assert_eq!(rendered.message(), expected);
    }
}

#[test]
fn renderer_localizes_checker_diagnostics() {
    let incompatible = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingIncompatibleExpressionType,
        SeverityKind::Error,
    )
    .with_arg(bray_diagnostics::DiagnosticArg::expected_type(
        bray_diagnostics::DiagnosticType::Boolean,
    ))
    .with_arg(bray_diagnostics::DiagnosticArg::actual_type(
        bray_diagnostics::DiagnosticType::Tuple(vec![
            bray_diagnostics::DiagnosticType::I32,
            bray_diagnostics::DiagnosticType::String,
        ]),
    ));

    let unresolved = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::CheckingCannotInferExpressionType,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::expression_category(DiagnosticExpressionCategory::NameReference));

    let ambiguous = Diagnostic::new(
        DiagnosticId::new(4),
        DiagnosticKind::CheckingAmbiguousCandidate,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::selection_kind(DiagnosticSelectionKind::Operator))
    .with_arg(DiagnosticArg::selection_candidates(DiagnosticSelectionCandidates::new([
        DiagnosticSelectionCandidate::new(
            DiagnosticSelectionCandidateIdentity::BuiltIn,
            DiagnosticSelectionCandidateSignature::Operation {
                operand_types: Box::new([DiagnosticType::I32, DiagnosticType::I32]),
                result_type: Some(DiagnosticType::I32),
            },
        ),
        DiagnosticSelectionCandidate::new(
            DiagnosticSelectionCandidateIdentity::ExpressionValue,
            DiagnosticSelectionCandidateSignature::Callable {
                parameter_types: Box::new([DiagnosticType::I32, DiagnosticType::I32]),
                result_type: DiagnosticType::I32,
            },
        ),
    ])));

    let incompatible_candidate = Diagnostic::new(
        DiagnosticId::new(10),
        DiagnosticKind::CheckingIncompatibleCandidate,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::selection_kind(DiagnosticSelectionKind::Construction))
    .with_arg(DiagnosticArg::selection_rejections(
        DiagnosticSelectionRejections::try_from_prefix(
            [DiagnosticRejectedSelectionCandidate::new(
                DiagnosticSelectionCandidate::new(
                    DiagnosticSelectionCandidateIdentity::BuiltIn,
                    DiagnosticSelectionCandidateSignature::Operation {
                        operand_types: Box::new([DiagnosticType::I32]),
                        result_type: Some(DiagnosticType::I32),
                    },
                ),
                DiagnosticSelectionRejectionReason::ConstructionInput(
                    DiagnosticConstructionInputRejection::UnknownName {
                        provided: crate::test_support::name("y"),
                        accepted: Box::new([crate::test_support::name("x")]),
                    },
                ),
            )],
            1,
        )
        .unwrap_or_else(|_| panic!("one rejection must fit the diagnostic bound")),
    ));

    let target_alignment = Diagnostic::new(
        DiagnosticId::new(5),
        DiagnosticKind::CheckingTargetAlignmentUnsupported,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::alignment_kind(DiagnosticAlignmentKind::Storage))
    .with_arg(DiagnosticArg::required_alignment(64))
    .with_arg(DiagnosticArg::maximum_alignment(16));

    let target_alignment = target_alignment.with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )));

    let incompatible_pattern = Diagnostic::new(
        DiagnosticId::new(6),
        DiagnosticKind::CheckingIncompatiblePattern,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_type(bray_diagnostics::DiagnosticType::Boolean));

    let non_exhaustive_match = Diagnostic::new(
        DiagnosticId::new(7),
        DiagnosticKind::CheckingNonExhaustiveMatch,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::pattern_coverage(DiagnosticPatternCoverage::new(
        DiagnosticType::Boolean,
        [DiagnosticPatternMissingCase::Boolean(false)],
        0,
    )));

    let named_type_mismatch = Diagnostic::new(
        DiagnosticId::new(8),
        DiagnosticKind::CheckingIncompatibleExpressionType,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::expected_type(DiagnosticType::Named(DiagnosticNamedType::new(
        [
            crate::test_support::name("collection"),
            crate::test_support::name("MoveCursor"),
        ],
        [DiagnosticTypeArgument::Type(DiagnosticType::I32)],
    ))))
    .with_arg(DiagnosticArg::actual_type(DiagnosticType::Named(DiagnosticNamedType::new(
        [
            crate::test_support::name("collection"),
            crate::test_support::name("ReadCursor"),
        ],
        [DiagnosticTypeArgument::Type(DiagnosticType::I32)],
    ))));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&incompatible).message(),
        "expected bool, but found (i32, string)"
    );

    assert_eq!(
        renderer.render(&named_type_mismatch).message(),
        "expected collection.MoveCursor<i32>, but found collection.ReadCursor<i32>"
    );

    assert_eq!(
        renderer.render(&unresolved).message(),
        "cannot infer the type of this name reference"
    );

    assert_eq!(
        renderer.render(&ambiguous).message(),
        concat!(
            "operator selection is ambiguous between built-in operation with signature ",
            "(i32, i32) -> i32 and callable expression value with signature ",
            "(i32, i32) -> i32"
        )
    );

    assert_eq!(
        renderer.render(&incompatible_candidate).message(),
        concat!(
            "construction operation candidates reject the supplied expressions: ",
            "built-in operation with signature (i32) -> i32: input name y is not accepted. ",
            "Candidate input names are x"
        )
    );

    assert_eq!(
        renderer.render(&target_alignment).message(),
        "required storage alignment 64 exceeds target 'x86_64-unknown-linux-gnu' maximum of 16"
    );

    assert_eq!(
        renderer.render(&incompatible_pattern).message(),
        "pattern is incompatible with bool"
    );

    assert_eq!(
        renderer.render(&non_exhaustive_match).message(),
        "match coverage is incomplete: bool is missing false"
    );
}

#[test]
fn renderer_localizes_type_representation_causes() {
    let invalid_layout = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingInvalidLayoutDirective,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::layout_problem(DiagnosticLayoutProblem::OptionNotPowerOfTwo {
        option: DiagnosticLayoutOption::Alignment,
        value: 6,
    }));

    let invalid_tag = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::CheckingInvalidUnionTag,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::union_tag_problem(
        DiagnosticUnionTagProblem::ValueOutsideSelectedType {
            signed: false,
            width_bits: 8,
            value_negative: false,
            value_bits: 9,
        },
    ));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&invalid_layout).message(),
        "the alignment value 6 is not a power of two"
    );

    assert_eq!(
        renderer.render(&invalid_tag).message(),
        "the nonnegative variant tag requires 9 magnitude bits, outside the selected unsigned 8-bit range 0 through 255"
    );
}

#[test]
fn type_representation_causes_quote_the_spelling_the_user_wrote() {
    let renderer = DiagnosticRenderer::english();

    let render = |kind, argument| {
        renderer
            .render(&Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error).with_arg(argument))
            .message()
            .to_owned()
    };

    assert_eq!(
        render(
            DiagnosticKind::CheckingInvalidLayoutDirective,
            DiagnosticArg::layout_problem(DiagnosticLayoutProblem::UnsupportedMode(crate::test_support::snippet(
                "packd"
            ))),
        ),
        "layout mode 'packd' is not supported"
    );

    assert_eq!(
        render(
            DiagnosticKind::CheckingInvalidLayoutDirective,
            DiagnosticArg::layout_problem(DiagnosticLayoutProblem::UnknownOption(crate::test_support::name(
                "alignmnt"
            ))),
        ),
        "layout option 'alignmnt' is not recognized"
    );

    assert_eq!(
        render(
            DiagnosticKind::CheckingInvalidUnionTag,
            DiagnosticArg::union_tag_problem(DiagnosticUnionTagProblem::UnsupportedType(crate::test_support::snippet(
                "U9"
            ))),
        ),
        "tag type 'U9' is not a supported integer type"
    );
}

#[test]
fn renderer_localizes_propagation_and_array_cardinality_causes() {
    let result = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::propagation_problem(
        DiagnosticPropagationProblem::ResultBoundaryUnavailable {
            source_error: DiagnosticType::I32,
            available_errors: vec![DiagnosticType::I64].into_boxed_slice(),
        },
    ));

    let nullable = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::propagation_problem(
        DiagnosticPropagationProblem::NullableBoundaryUnavailable {
            operand: DiagnosticType::Nullable(Box::new(DiagnosticType::U8)),
            available_boundaries: vec![DiagnosticType::I32].into_boxed_slice(),
        },
    ));

    let unavailable_count = Diagnostic::new(
        DiagnosticId::new(2),
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::array_generator_cardinality_problem(
        DiagnosticArrayGeneratorCardinalityProblem::SourceCountUnavailable {
            source: DiagnosticType::Named(DiagnosticNamedType::new(
                [
                    crate::test_support::name("app"),
                    crate::test_support::name("Items"),
                ],
                [],
            )),
            element: DiagnosticType::Boolean,
            required: DiagnosticArrayLength::Exact(2),
        },
    ));

    let divergent_yield = Diagnostic::new(
        DiagnosticId::new(3),
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::array_generator_cardinality_problem(
        DiagnosticArrayGeneratorCardinalityProblem::YieldCountNotExact {
            element: DiagnosticType::Boolean,
            required: DiagnosticArrayLength::Exact(2),
        },
    ));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&result).message(),
        "cannot propagate error type i32 because no enclosing result boundary accepts it. Available boundaries accept i64"
    );

    assert_eq!(
        renderer.render(&nullable).message(),
        "cannot propagate u8? because no enclosing boundary returns a nullable type. Available boundaries return i32"
    );

    assert_eq!(
        renderer.render(&unavailable_count).message(),
        "fixed-array generator of bool from app.Items requires 2 elements, but only a range, an array and a slice have a known number of elements"
    );

    assert_eq!(
        renderer.render(&divergent_yield).message(),
        "fixed-array generator of bool requires 2 elements, but this path through an iteration doesn't yield exactly one"
    );
}

#[test]
fn renderer_names_raw_buffer_prefix_operations() {
    for (operation, name) in [
        (DiagnosticMemoryOperation::RawBufferPush, "raw buffer push"),
        (DiagnosticMemoryOperation::RawBufferPop, "raw buffer pop"),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::CheckingTargetMemoryOperationUnavailable,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "wasm32-unknown-unknown",
        )))
        .with_arg(DiagnosticArg::memory_operation(operation));

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("target 'wasm32-unknown-unknown' does not provide the required {name}"),
        );
    }
}

#[test]
fn renderer_localizes_memory_operation_and_callback_causes() {
    let unavailable = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingTargetMemoryOperationUnavailable,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "wasm32-unknown-unknown",
    )))
    .with_arg(DiagnosticArg::memory_operation(DiagnosticMemoryOperation::PointerRead));

    let invalid = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::CheckingInvalidTargetControlContract,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_control_problem(
        bray_diagnostics::DiagnosticTargetControlProblem::RelaxedFence,
    ));

    let unsupported = Diagnostic::new(
        DiagnosticId::new(3),
        DiagnosticKind::CheckingTargetControlUnsupported,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "aarch64-unknown-linux-gnu",
    )))
    .with_arg(DiagnosticArg::target_control_requirement(
        bray_diagnostics::DiagnosticTargetControlRequirement::IntelDialect,
    ));

    let callback = Diagnostic::new(
        DiagnosticId::new(2),
        DiagnosticKind::CheckingInvalidCallbackStateContext,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::callback_state_problem(
        DiagnosticCallbackStateProblem::ContextParameterNotFirst { actual_ordinal: 2 },
    ))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::CallbackStateRequirements));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&unavailable).message(),
        "target 'wasm32-unknown-unknown' does not provide the required pointer read"
    );

    assert_eq!(
        renderer.render(&invalid).message(),
        "a fence cannot use the 'Relaxed' memory order"
    );

    assert_eq!(
        renderer.render(&unsupported).message(),
        "target 'aarch64-unknown-linux-gnu' does not provide the Intel assembly dialect"
    );

    let callback = renderer.render(&callback);

    assert_eq!(
        callback.message(),
        "callback state context references parameter 3, not the first parameter"
    );

    assert_eq!(
        callback.notes()[0].message(),
        "use the first context parameter of a trusted C or system ABI callable with a native symbol directive"
    );
}

#[test]
fn renderer_localizes_exact_storage_access_path() {
    let access = DiagnosticStorageAccess::new(
        DiagnosticStorageAccessPurpose::MutableBorrow,
        DiagnosticStorageRoot::Parameter,
        [
            DiagnosticStorageProjection::ProductField(crate::test_support::name("payload")),
            DiagnosticStorageProjection::TupleElement(1),
        ],
        DiagnosticType::I32,
    );

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingMissingMutationAuthority,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::storage_access(access));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "no mutable access: mutable borrow of parameter storage.payload.1 with type i32"
    );
}

#[test]
fn renderer_formats_typed_arguments_for_utf8_diagnostics() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(2), DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error)
        .with_arg(DiagnosticArg::source_input(DiagnosticSourceInput::new(
            0,
            bray_source::SourceInputKind::VirtualText,
            DiagnosticSourceInputOrigin::Name(crate::test_support::snippet("test source")),
        )))
        .with_arg(DiagnosticArg::text_offset(TextSize::new(4)))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::SourceMustBeUtf8));

    let rendered = DiagnosticRenderer::new(DiagnosticLocale::English).render(&diagnostic);

    assert_eq!(
        rendered.message(),
        "virtual text source input 0 named 'test source' contains invalid UTF-8 starting at byte offset 4"
    );

    let [note] = rendered.notes() else {
        panic!("expected one rendered note: {rendered:?}");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);
    assert_eq!(note.message(), "source inputs must be valid UTF-8");
}

#[test]
fn renderer_identifies_indirection_and_protected_payload_in_a_storage_path() {
    let access = DiagnosticStorageAccess::new(
        DiagnosticStorageAccessPurpose::MutableBorrow,
        DiagnosticStorageRoot::Parameter,
        [
            DiagnosticStorageProjection::ProductField(crate::test_support::name("value")),
            DiagnosticStorageProjection::AddressTarget,
            DiagnosticStorageProjection::UninitPayload,
        ],
        DiagnosticType::I32,
    );

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CheckingMissingMutationAuthority,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::storage_access(access));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "no mutable access: mutable borrow of parameter storage.value.pointed value.protected payload with type i32"
    );
}
