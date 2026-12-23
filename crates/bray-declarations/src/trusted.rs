use std::collections::BTreeMap;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_syntax::SyntaxKind;

use crate::chunk::{DeclarationChunk, DiscoveredDeclaration, DiscoveredModulePart};
use crate::name::ModulePath;
use crate::record::DeclarationKind;
use crate::surface::{DeclarationSurface, SyntaxAnchor};

/// Reports each module whose headers and trusted code disagree about `trusted`.
///
/// `sources` are all sources of the product in source order, none with a syntax error, each with its trusted lambdas.
/// Only a contribution that `is_enabled` selects can need a trusted module, but the trusted code of any of them justifies
/// one. A test counts even where this product leaves it out.
pub fn trusted_module_diagnostics<'source>(
    sources: impl IntoIterator<Item = (&'source DeclarationChunk, &'source [SyntaxAnchor])>,
    is_enabled: impl Fn(&DiscoveredModulePart) -> bool,
) -> DiagnosticBag {
    let mut modules = BTreeMap::<&ModulePath, Vec<Contribution<'_>>>::new();

    for (chunk, lambdas) in sources {
        for part in chunk.module_parts() {
            modules.entry(part.path()).or_default().push(Contribution {
                part,
                is_enabled: is_enabled(part),
                trusted: first_trusted(part, lambdas),
            });
        }
    }

    let mut diagnostics = modules
        .into_iter()
        .filter_map(|(path, contributions)| trusted_module_diagnostic(path, &contributions))
        .collect::<Vec<_>>();

    diagnostics.sort_by_key(Diagnostic::primary_span);

    DiagnosticBag::from(diagnostics)
}

/// One contribution to a module, with the first trusted declaration or lambda in it.
struct Contribution<'source> {
    part: &'source DiscoveredModulePart,
    is_enabled: bool,
    trusted: Option<SyntaxAnchor>,
}

fn first_trusted(part: &DiscoveredModulePart, lambdas: &[SyntaxAnchor]) -> Option<SyntaxAnchor> {
    let declaration = first_where(part.declarations(), &|declaration| is_trusted(declaration.surface()))
        .map(DiscoveredDeclaration::syntax_anchor);

    let lambda = lambdas.iter().copied().find(|lambda| {
        part.declarations()
            .iter()
            .any(|declaration| declaration.syntax_anchor().full_range().contains_range(lambda.full_range()))
    });

    declaration
        .into_iter()
        .chain(lambda)
        .min_by_key(|anchor| anchor.range().start())
}

fn trusted_module_diagnostic(path: &ModulePath, contributions: &[Contribution<'_>]) -> Option<Diagnostic> {
    let enabled = || contributions.iter().filter(|contribution| contribution.is_enabled);

    let first = enabled().next()?.part;
    let trusted_module = is_trusted(first.surface());

    // Parts that disagree have an error of their own.
    if enabled().any(|contribution| is_trusted(contribution.part.surface()) != trusted_module) {
        return None;
    }

    if !trusted_module {
        let (part, trusted) = enabled().find_map(|contribution| Some((contribution.part, contribution.trusted?)))?;

        let diagnostic = diagnostic(
            path,
            trusted,
            DiagnosticKind::DeclarationTrustedOutsideTrustedModule,
            DiagnosticLabelKind::TrustedDeclaration,
            DiagnosticNoteKind::AddTrustedToModule,
        );

        return Some(diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::OrdinaryModule,
            part.span(),
        )));
    }

    // A declaration that has to be trusted and isn't has an error of its own.
    let is_justified = contributions.iter().any(|contribution| {
        contribution.trusted.is_some() || first_where(contribution.part.declarations(), &has_to_be_trusted).is_some()
    });

    (!is_justified).then(|| {
        diagnostic(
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

fn diagnostic(
    module: &ModulePath,
    anchor: SyntaxAnchor,
    kind: DiagnosticKind,
    label: DiagnosticLabelKind,
    note: DiagnosticNoteKind,
) -> Diagnostic {
    let span = anchor.span();

    Diagnostic::new(kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(module)))
        .with_label(DiagnosticLabel::primary(label, span))
        .with_note(DiagnosticNote::new(note))
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticNoteKind};
    use bray_source::SourceSpan;
    use bray_testing::{
        assert_goal_state_diagnostic_kind, test_source_at as source, test_source_store as source_store,
    };

    use crate::test_support::parse_source_unit_for_test;
    use crate::{
        DeclarationKind, DiscoveredModulePart, discover_source_unit_declarations, merge_selected_declaration_chunks,
        trusted_module_diagnostics,
    };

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

    #[test]
    fn trusted_code_in_a_disabled_part_counts_for_a_trusted_module() {
        for other in [
            "@test trusted module app { trusted func check() {} }",
            "@test module app { trusted func check() {} }",
        ] {
            assert_eq!(kinds_of(["trusted module app; func main() {}", other]), [], "{other}");
        }

        assert_eq!(
            kinds_of([
                "trusted module app; func main() {}",
                "@test trusted module app { func check() {} }"
            ]),
            [DiagnosticKind::DeclarationTrustedModuleWithoutTrusted]
        );

        // It needs no trusted module as long as nothing enables it.
        assert_eq!(
            kinds_of([
                "module app; func main() {}",
                "@test module app { trusted func check() {} }"
            ]),
            []
        );

        // A module that is left out completely has no error.
        assert_eq!(kinds_of(["@test trusted module app { func check() {} }"]), []);
    }

    fn kinds_of<const N: usize>(texts: [&str; N]) -> Vec<DiagnosticKind> {
        diagnostics_of(texts).iter().map(Diagnostic::kind).collect()
    }

    /// Checks the sources like a build that leaves out every function and every part with a directive.
    fn diagnostics_of<const N: usize>(texts: [&str; N]) -> DiagnosticBag {
        let sources = source_store(texts);

        let chunks = (0..N)
            .map(|index| {
                let index = u32::try_from(index).expect("a test has few sources");

                discover_source_unit_declarations(&parse_source_unit_for_test(source(&sources, index)))
            })
            .collect::<Vec<_>>();

        let is_enabled = |part: &DiscoveredModulePart| part.surface().directives().is_empty();

        let declarations = merge_selected_declaration_chunks(&chunks, is_enabled, |declaration| {
            declaration.kind() != DeclarationKind::Function || declaration.surface().directives().is_empty()
        });

        let trusted_modules =
            trusted_module_diagnostics(chunks.iter().map(|result| (result.chunk(), [].as_slice())), is_enabled);

        declarations.diagnostics().merged(&trusted_modules)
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
