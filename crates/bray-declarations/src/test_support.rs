use bray_source::SourceSnapshot;
use bray_syntax::SourceUnitSyntax;

pub(crate) fn parse_valid_source_unit_for_test(source: &SourceSnapshot) -> SourceUnitSyntax {
    let result = bray_parser::parse_source_unit(source);

    assert!(
        result.diagnostics().is_empty(),
        "source should parse without diagnostics: {:?}",
        result.diagnostics()
    );

    let (_source_id, source_unit, _diagnostics) = result.into_parts();

    assert!(!source_unit.is_recovered());

    source_unit
}

pub(crate) fn parse_recovered_source_unit_for_test(source: &SourceSnapshot) -> SourceUnitSyntax {
    let result = bray_parser::parse_source_unit(source);

    assert!(!result.diagnostics().is_empty(), "recovered source should produce diagnostics");

    let (_source_id, source_unit, _diagnostics) = result.into_parts();

    source_unit
}

/// Parses a source that can be valid or not.
pub(crate) fn parse_source_unit_for_test(source: &SourceSnapshot) -> SourceUnitSyntax {
    let (_source_id, source_unit, _diagnostics) = bray_parser::parse_source_unit(source).into_parts();

    source_unit
}
