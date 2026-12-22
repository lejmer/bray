use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticArtifactKind, DiagnosticCallableOverloadArm, DiagnosticCallableOverloadProblem,
    DiagnosticInterfaceDeclarationIdentity, DiagnosticInterfaceLimit, DiagnosticInterfaceSymbolIdentity,
    DiagnosticInterfaceSymbolKind, DiagnosticInterfaceSynthesizedIdentity, DiagnosticIoErrorKind,
    DiagnosticLinkInputKind, DiagnosticLinkRequirement, DiagnosticType,
};
use bray_source::{
    LineIndex, SourceId, SourceIdentity, SourceInputKind, SourceLocation, SourceOrigin, SourceSnapshot, SourceSpan,
    SourceVersion, TextRange, TextSize,
};
use bray_syntax::SyntaxKind;

use super::format_value;

#[test]
fn bitcode_labels_do_not_assume_a_backend() {
    for value in [
        DiagnosticArgValue::ArtifactKind(DiagnosticArtifactKind::BackendBitcode),
        DiagnosticArgValue::LinkInputKind(DiagnosticLinkInputKind::Bitcode),
        DiagnosticArgValue::LinkRequirement(DiagnosticLinkRequirement::InputBitcode),
    ] {
        assert_eq!(format_value(&value), "bitcode");
    }
}

#[test]
fn representative_values_render_in_english() {
    let span = SourceSpan::new(SourceId::new(2), TextRange::new(TextSize::new(3), TextSize::new(8)));

    for (value, expected) in [
        (DiagnosticArgValue::Byte(0xff), "0xFF"),
        (DiagnosticArgValue::Character('x'), "'x'"),
        (
            DiagnosticArgValue::IoErrorKind(DiagnosticIoErrorKind::PermissionDenied),
            "permission denied",
        ),
        (
            DiagnosticArgValue::SourceInputKind(SourceInputKind::GeneratedText),
            "generated text",
        ),
        (DiagnosticArgValue::SyntaxKind(SyntaxKind::FuncKeyword), "'func'"),
        (DiagnosticArgValue::SyntaxKind(SyntaxKind::EnterKeyword), "'enter'"),
        (
            DiagnosticArgValue::TokenText(crate::test_support::snippet("main\n")),
            "'main...'",
        ),
        (DiagnosticArgValue::SourceSpan(span), "source 2:3..8"),
        (DiagnosticArgValue::WorkerCount(4), "4"),
        (
            DiagnosticArgValue::InterfaceLimit(DiagnosticInterfaceLimit::ImplementationEntryCount),
            "implementation artifact entry count",
        ),
    ] {
        assert_eq!(format_value(&value), expected);
    }
}

#[test]
fn nested_interface_symbol_identities_render_as_one_semantic_path() {
    let identity = DiagnosticInterfaceSymbolIdentity::Synthesized {
        owner: Box::new(DiagnosticInterfaceSymbolIdentity::Declaration {
            owner: Box::new(DiagnosticInterfaceSymbolIdentity::Package(crate::test_support::name(
                "example.math",
            ))),
            kind: DiagnosticInterfaceSymbolKind::Function,
            identity: DiagnosticInterfaceDeclarationIdentity::Name(crate::test_support::name("sum")),
        }),
        identity: DiagnosticInterfaceSynthesizedIdentity::CallableParameter(2),
    };

    assert_eq!(
        format_value(&DiagnosticArgValue::InterfaceSymbolIdentity(identity),),
        "'example.math::function sum::callable parameter 2'"
    );
}

#[test]
fn callable_overload_problems_render_exact_arm_signatures() {
    let arm = DiagnosticCallableOverloadArm::new(
        DiagnosticInterfaceSymbolIdentity::Package(crate::test_support::name("example.first")),
        false,
        vec![DiagnosticType::Boolean],
        DiagnosticType::Unit,
    );

    let conflicting = DiagnosticCallableOverloadArm::new(
        DiagnosticInterfaceSymbolIdentity::Package(crate::test_support::name("example.second")),
        false,
        vec![DiagnosticType::Boolean],
        DiagnosticType::Unit,
    );

    assert_eq!(
        format_value(&DiagnosticArgValue::CallableOverloadProblem(
            DiagnosticCallableOverloadProblem::ConflictingSignatures { arm, conflicting },
        ),),
        "'example.first' with signature (bool) -> unit has the same call surface as 'example.second' with signature (bool) -> unit"
    );
}

#[test]
fn source_locations_format_as_line_column_ranges() {
    let snapshot = match SourceSnapshot::new(
        SourceId::new(0),
        SourceIdentity::new(0),
        SourceOrigin::file("main.bray"),
        SourceVersion::new(0),
        "ok\n$",
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => panic!("test source should fit in TextSize: {error:?}"),
    };

    let line_index = match LineIndex::new(snapshot.text()) {
        Ok(line_index) => line_index,
        Err(error) => panic!("test source should index: {error:?}"),
    };

    let span = SourceSpan::new(snapshot.source_id(), TextRange::new(TextSize::new(3), TextSize::new(4)));

    let location = match SourceLocation::resolve(&snapshot, &line_index, span) {
        Some(location) => location,
        None => panic!("test span should resolve"),
    };

    assert_eq!(super::format_source_location(location), "main.bray:2:1..2:1");
}
