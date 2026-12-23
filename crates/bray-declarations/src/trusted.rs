use std::collections::BTreeMap;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_syntax::SyntaxKind;

use crate::chunk::{DiscoveredDeclaration, DiscoveredModulePart};
use crate::diagnostic::{DirectiveDiagnostics, PendingDiagnostic};
use crate::name::ModulePath;
use crate::record::DeclarationKind;
use crate::surface::{DeclarationSurface, SyntaxAnchor};

/// Reports each module whose header and declarations disagree about `trusted`.
///
/// `parts` are the enabled contributions to all modules in source order, from sources without a syntax error. A test in
/// one of them counts even where this product leaves it out.
pub(crate) fn trusted_module_diagnostics(
    parts: &[&DiscoveredModulePart],
    directives: DirectiveDiagnostics,
) -> Vec<PendingDiagnostic> {
    let mut modules = BTreeMap::<&ModulePath, Vec<&DiscoveredModulePart>>::new();

    for part in parts {
        modules.entry(part.path()).or_default().push(part);
    }

    modules
        .into_iter()
        .filter_map(|(path, parts)| trusted_module_diagnostic(path, &parts, directives))
        .collect()
}

fn trusted_module_diagnostic(
    path: &ModulePath,
    parts: &[&DiscoveredModulePart],
    directives: DirectiveDiagnostics,
) -> Option<PendingDiagnostic> {
    let first = parts.first()?;
    let trusted_module = is_trusted(first.surface());

    // Parts that disagree have an error of their own.
    let is_undecided = parts.iter().any(|part| {
        (!directives.validates() && !part.surface().directives().is_empty())
            || is_trusted(part.surface()) != trusted_module
    });

    if is_undecided {
        return None;
    }

    let trusted = parts.iter().find_map(|part| {
        Some((
            part,
            first_where(part.declarations(), &|declaration| is_trusted(declaration.surface()))?,
        ))
    });

    if let Some((part, declaration)) = trusted {
        if trusted_module {
            return None;
        }

        let pending = pending_diagnostic(
            path,
            declaration.syntax_anchor(),
            DiagnosticKind::DeclarationTrustedOutsideTrustedModule,
            DiagnosticLabelKind::TrustedDeclaration,
            DiagnosticNoteKind::AddTrustedToModule,
        );

        return Some(pending.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::OrdinaryModule,
            anchor_span(part.syntax_anchor()),
        )));
    }

    // A declaration that has to be trusted and isn't has an error of its own.
    let lacks_trusted = parts
        .iter()
        .any(|part| first_where(part.declarations(), &has_to_be_trusted).is_some());

    (trusted_module && !lacks_trusted).then(|| {
        pending_diagnostic(
            path,
            first.syntax_anchor(),
            DiagnosticKind::DeclarationTrustedModuleWithoutTrusted,
            DiagnosticLabelKind::ModuleWithoutTrustedDeclaration,
            DiagnosticNoteKind::RemoveTrustedFromModule,
        )
    })
}

fn first_where<'part>(
    declarations: &'part [DiscoveredDeclaration],
    applies: &impl Fn(&DiscoveredDeclaration) -> bool,
) -> Option<&'part DiscoveredDeclaration> {
    declarations.iter().find_map(|declaration| {
        if applies(declaration) {
            Some(declaration)
        } else {
            first_where(declaration.children(), applies)
        }
    })
}

/// Whether a declaration is an external static or a function with a foreign ABI.
fn has_to_be_trusted(declaration: &DiscoveredDeclaration) -> bool {
    let surface = declaration.surface();

    surface.modifiers().contains(&SyntaxKind::ExternKeyword)
        && (declaration.kind() == DeclarationKind::Static
            || surface
                .directives()
                .iter()
                .any(|directive| directive.syntax_kind() == SyntaxKind::AbiDirective))
}

fn is_trusted(surface: &DeclarationSurface) -> bool {
    surface.modifiers().contains(&SyntaxKind::TrustedKeyword)
}

fn anchor_span(anchor: SyntaxAnchor) -> SourceSpan {
    SourceSpan::new(anchor.source_id(), anchor.range())
}

fn pending_diagnostic(
    module: &ModulePath,
    anchor: SyntaxAnchor,
    kind: DiagnosticKind,
    label: DiagnosticLabelKind,
    note: DiagnosticNoteKind,
) -> PendingDiagnostic {
    let span = anchor_span(anchor);

    let diagnostic = Diagnostic::new(kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(module)))
        .with_label(DiagnosticLabel::primary(label, span))
        .with_note(DiagnosticNote::new(note));

    PendingDiagnostic::new(span, diagnostic)
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticNoteKind};
    use bray_source::SourceSpan;
    use bray_testing::{
        assert_goal_state_diagnostic_kind, test_source_at as source, test_source_store as source_store,
    };

    use crate::test_support::parse_source_unit_for_test;
    use crate::{DeclarationKind, discover_source_unit_declarations, merge_selected_declaration_chunks};

    #[test]
    fn a_trusted_declaration_needs_a_trusted_module() {
        for declarations in [
            "trusted func hello() {}",
            "trusted predicate valid(value: Int);",
            "struct Point {} impl Point { func ordinary() {} trusted func read() {} }",
            "struct Point { trusted destruct() {} }",
            "trait Read { trusted func read(); }",
        ] {
            let text = format!("module app; func first() {{}} {declarations}");
            let diagnostics = diagnostics_of([text.as_str()]);

            assert!(diagnostics.has_errors(), "{text}");

            assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::DeclarationTrustedOutsideTrustedModule);

            let [diagnostic] = diagnostics.iter().collect::<Vec<_>>()[..] else {
                panic!("one header needs one error: {diagnostics:?}");
            };

            assert!(primary_text(&text, diagnostic).starts_with("trusted "), "{text}");
            assert_eq!(related_texts(&text, diagnostic), ["module app;"]);
            assert_eq!(note_kinds(diagnostic), [DiagnosticNoteKind::AddTrustedToModule]);

            assert_eq!(kinds_of([format!("trusted {text}").as_str()]), []);
        }
    }

    #[test]
    fn a_trusted_module_needs_a_trusted_declaration() {
        for text in ["trusted module app; func main() {}", "trusted module app;"] {
            let diagnostics = diagnostics_of([text]);

            assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::DeclarationTrustedModuleWithoutTrusted);

            let [diagnostic] = diagnostics.iter().collect::<Vec<_>>()[..] else {
                panic!("one header needs one error: {diagnostics:?}");
            };

            assert_eq!(primary_text(text, diagnostic), "trusted module app;");
            assert_eq!(note_kinds(diagnostic), [DiagnosticNoteKind::RemoveTrustedFromModule]);
        }
    }

    #[test]
    fn all_parts_of_a_module_count_together() {
        assert_eq!(
            kinds_of([
                "trusted module app; func main() {}",
                "trusted module app { trusted func hello() {} } trusted module app { func other() {} }",
            ]),
            []
        );

        assert_eq!(
            kinds_of([
                "module app; func main() {}",
                "module app { trusted func hello() {} } module app { trusted func other() {} }",
            ]),
            [DiagnosticKind::DeclarationTrustedOutsideTrustedModule]
        );

        assert_eq!(
            kinds_of([
                "trusted module app; func main() {}",
                "trusted module app { func other() {} }"
            ]),
            [DiagnosticKind::DeclarationTrustedModuleWithoutTrusted]
        );

        // A nested path names another module.
        assert_eq!(
            kinds_of([
                "trusted module app; func main() {}",
                "trusted module app.raw; trusted func hello() {}"
            ]),
            [DiagnosticKind::DeclarationTrustedModuleWithoutTrusted]
        );
    }

    #[test]
    fn parts_that_disagree_give_only_their_own_error() {
        for other in [
            "module app { trusted func hello() {} }",
            "module app { func hello() {} }",
        ] {
            assert_eq!(
                kinds_of(["trusted module app; func main() {}", other]),
                [DiagnosticKind::DeclarationConflictingModuleTrust]
            );
        }
    }

    #[test]
    fn a_syntax_error_can_hide_the_trusted_declaration() {
        for text in [
            "trusted module app; trusted func hello( {}",
            "trusted module app; trusted hello() {}",
            "trusted module app { trusted func }",
        ] {
            assert_eq!(kinds_of([text]), [], "{text}");
        }

        // The broken header gives the second source another module name.
        assert_eq!(
            kinds_of([
                "trusted module app; func main() {}",
                "trusted modul app; trusted func hello() {}"
            ]),
            []
        );
    }

    #[test]
    fn a_foreign_declaration_without_trusted_gives_no_second_error() {
        for declaration in [
            "@abi(c) extern func read() -> Int;",
            "extern static COUNT: Int;",
        ] {
            assert_eq!(kinds_of([format!("trusted module app; {declaration}").as_str()]), []);
        }

        // Only a foreign function has to be trusted.
        assert_eq!(
            kinds_of(["trusted module app; extern func read() -> Int;"]),
            [DiagnosticKind::DeclarationTrustedModuleWithoutTrusted]
        );
    }

    #[test]
    fn a_test_that_is_left_out_still_counts() {
        assert_eq!(kinds_of(["trusted module app; @test trusted func check() {}"]), []);

        assert_eq!(
            kinds_of(["module app; @test trusted func check() {}"]),
            [DiagnosticKind::DeclarationTrustedOutsideTrustedModule]
        );
    }

    fn kinds_of<const N: usize>(texts: [&str; N]) -> Vec<DiagnosticKind> {
        diagnostics_of(texts).iter().map(Diagnostic::kind).collect()
    }

    /// Merges the sources like a build that leaves out every function with a directive.
    fn diagnostics_of<const N: usize>(texts: [&str; N]) -> DiagnosticBag {
        let sources = source_store(texts);

        let chunks = (0..N)
            .map(|index| {
                let index = u32::try_from(index).expect("a test has few sources");

                discover_source_unit_declarations(&parse_source_unit_for_test(source(&sources, index)))
            })
            .collect::<Vec<_>>();

        let result = merge_selected_declaration_chunks(
            &chunks,
            |_| true,
            |declaration| {
                declaration.kind() != DeclarationKind::Function || declaration.surface().directives().is_empty()
            },
        );

        result.diagnostics().clone()
    }

    fn primary_text<'text>(text: &'text str, diagnostic: &Diagnostic) -> &'text str {
        text_at(text, diagnostic.primary_span().expect("the error has a place"))
    }

    fn related_texts<'text>(text: &'text str, diagnostic: &Diagnostic) -> Vec<&'text str> {
        diagnostic
            .related_locations()
            .iter()
            .map(|related| text_at(text, related.span()))
            .collect()
    }

    fn note_kinds(diagnostic: &Diagnostic) -> Vec<DiagnosticNoteKind> {
        diagnostic.notes().iter().map(|note| note.kind()).collect()
    }

    fn text_at(text: &str, span: SourceSpan) -> &str {
        let sources = source_store([text]);
        let source = source(&sources, 0);

        // A source knows its places once it is parsed.
        parse_source_unit_for_test(source);

        span.resolve(source)
            .range()
            .slice_str(text)
            .expect("the error lies in the source")
    }
}
