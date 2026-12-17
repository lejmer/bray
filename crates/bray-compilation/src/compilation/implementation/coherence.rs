use std::collections::{BTreeMap, BTreeSet};

use bray_binder::NameAccess;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticImplementationOverloadProblem, DiagnosticKind,
    DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticType, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, ImplementationCoherenceDomainKey, ImplementationParticipationKind, ImplementationSymbolId,
    ImportedSymbolSkeleton, MemberLookupResult, NamedTraitImplementationSymbolId, SymbolGraph, SymbolOrigin,
    diagnostic_symbol_kind,
};
use bray_syntax::{ImplementationOverloadDeclarationSyntax, PathSyntax};

use super::super::Compilation;
use super::ImplementationHeader;
use super::family::{FamilyHeaderProblem, ImplementationFamilyKey, ImplementationFamilySubject};
use super::participation::participant_source_anchor;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::diagnostics::{source_diagnostic, symbol_diagnostic_identity};
use crate::compilation::limits::try_count_comparison;
use crate::compilation::overlap::{HeaderOverlap, implementation_headers_overlap, implementation_subjects_overlap};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn implementation_coherence_diagnostics(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<&DiagnosticBag, FactQueryError> {
        self.query_with_cancellation(
            CompilationFactKey::ImplementationCoherence,
            &self.state.implementation_coherence,
            cancellation,
            |cancellation| self.compute_implementation_coherence(cancellation),
        )
    }

    fn compute_implementation_coherence(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        // The domain key independently retains the Arc-backed package identity.
        let domain = ImplementationCoherenceDomainKey::new(self.package_identity().clone());

        let participation = self.implementation_participation_with_cancellation(domain, cancellation)?;

        let index = self.implementation_header_index(cancellation)?;
        let values = self.semantic_value_store()?;
        let symbols = self.symbol_graph()?;
        let binding_context = self.binding_context(cancellation)?;

        let imported = binding_context.imported_symbols().map_err(binding_query_error)?;

        // The published coherence result owns its merged diagnostic bag.
        let mut diagnostics = participation.diagnostics().clone();

        let families = self.resolve_implementation_families(&binding_context, imported, index.value(), cancellation)?;

        diagnostics.add_range(families.diagnostics.iter().cloned());

        let headers = index.value().headers();

        let participants = participation
            .value()
            .implementations()
            .iter()
            .map(|participant| (participant.implementation(), participant))
            .collect::<BTreeMap<_, _>>();

        let mut requires_family = Vec::new();
        let mut by_trait = BTreeMap::new();

        let maximum_comparisons = self.semantic_pairwise_limit();

        let mut comparisons = 0;

        for header in &headers {
            let application = values.trait_application_data(header.trait_application());

            by_trait.entry(application.definition()).or_insert_with(Vec::new).push(*header);
        }

        for trait_headers in by_trait.values() {
            for (index, left) in trait_headers.iter().enumerate() {
                for right in &trait_headers[index + 1..] {
                    cancellation.check()?;

                    let left_participant = participants.get(&left.implementation()).copied();
                    let right_participant = participants.get(&right.implementation()).copied();

                    if [left_participant, right_participant].into_iter().all(|participant| {
                        participant.is_some_and(|participant| {
                            participant.evidence().kind() == ImplementationParticipationKind::CompilerKnown
                        })
                    }) {
                        continue;
                    }

                    if !try_count_comparison(&mut comparisons, maximum_comparisons) {
                        let attempted = comparisons.checked_add(1).ok_or_else(|| {
                            crate::compilation::SemanticQueryFailure::contract(
                                crate::compilation::SemanticQueryContext::Fact(
                                    CompilationFactKey::ImplementationCoherence,
                                ),
                                crate::compilation::SemanticQueryViolation::CountOverflow {
                                    data: crate::compilation::SemanticDataKind::ImplementationComparison,
                                    value: comparisons,
                                },
                            )
                        })?;

                        diagnostics.add(coherence_limit_diagnostic(
                            left_participant,
                            right_participant,
                            symbols,
                            attempted,
                            maximum_comparisons,
                        ));

                        return Ok(diagnostics);
                    }

                    let overlap = implementation_headers_overlap(left, right, values)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    if self.overlap_holds([left, right], overlap, cancellation)? {
                        let left_context =
                            self.implementation_diagnostic_context(left, symbols, imported, cancellation)?;

                        let right_context =
                            self.implementation_diagnostic_context(right, symbols, imported, cancellation)?;

                        // A source implementation with the key of a built-in one adds nothing.
                        let hint = |participant: Option<&bray_symbols::ParticipatingImplementation>| {
                            if participant.is_some_and(|participant| {
                                participant.evidence().kind() == ImplementationParticipationKind::CompilerKnown
                            }) {
                                DiagnosticNoteKind::UseBuiltInImplementation
                            } else {
                                DiagnosticNoteKind::SeparateOverlappingImplementations
                            }
                        };

                        add_participant_diagnostic(
                            &mut diagnostics,
                            left_participant,
                            symbols,
                            DiagnosticKind::CheckingOverlappingImplementation,
                            &left_context,
                            right_participant.and_then(|participant| participant_source_anchor(participant, symbols)),
                            hint(right_participant),
                        );

                        add_participant_diagnostic(
                            &mut diagnostics,
                            right_participant,
                            symbols,
                            DiagnosticKind::CheckingOverlappingImplementation,
                            &right_context,
                            left_participant.and_then(|participant| participant_source_anchor(participant, symbols)),
                            hint(left_participant),
                        );

                        continue;
                    }

                    let overlap = implementation_subjects_overlap(left, right, values)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    if self.overlap_holds([left, right], overlap, cancellation)? {
                        requires_family.push((*left, *right));
                    }
                }
            }
        }

        for (left, right) in requires_family {
            let left_participant = participants.get(&left.implementation()).copied();
            let right_participant = participants.get(&right.implementation()).copied();

            // The two subjects overlap, so both implementations belong to the family of the shared subject and trait.
            // A built-in implementation is always a member, and a declared one is a member once a family lists it.
            let member = |header: &ImplementationHeader,
                          participant: Option<&bray_symbols::ParticipatingImplementation>| {
                families.listed.contains(&header.implementation())
                    || participant.is_some_and(|participant| {
                        participant.evidence().kind() == ImplementationParticipationKind::CompilerKnown
                    })
            };

            if member(left, left_participant) && member(right, right_participant) {
                continue;
            }

            let left_context = self.implementation_diagnostic_context(left, symbols, imported, cancellation)?;

            let right_context = self.implementation_diagnostic_context(right, symbols, imported, cancellation)?;

            add_participant_diagnostic(
                &mut diagnostics,
                left_participant,
                symbols,
                DiagnosticKind::CheckingUngroupedImplementationOverloads,
                &left_context,
                right_participant.and_then(|participant| participant_source_anchor(participant, symbols)),
                DiagnosticNoteKind::GroupImplementationOverloads,
            );

            add_participant_diagnostic(
                &mut diagnostics,
                right_participant,
                symbols,
                DiagnosticKind::CheckingUngroupedImplementationOverloads,
                &right_context,
                left_participant.and_then(|participant| participant_source_anchor(participant, symbols)),
                DiagnosticNoteKind::GroupImplementationOverloads,
            );
        }

        Ok(diagnostics)
    }

    /// Returns whether two implementation headers overlap: they unify, and neither `with(...)` clause is disproven
    /// under the substitution that unifies them.
    fn overlap_holds(
        &self,
        headers: [&ImplementationHeader; 2],
        overlap: Option<HeaderOverlap>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let Some(substitutions) = overlap else {
            return Ok(false);
        };

        for (header, substitution) in headers.into_iter().zip(substitutions) {
            if self.generic_declaration_disproven(header.generic(), substitution, cancellation)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn implementation_diagnostic_context(
        &self,
        header: &super::index::ImplementationHeader,
        symbols: &SymbolGraph,
        imported: Option<&ImportedSymbolSkeleton>,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationDiagnosticContext, FactQueryError> {
        let checker = self.checker_context(cancellation)?;

        let subject = bray_checker::diagnostic_type(&checker, header.subject()).map_err(FactQueryError::from)?;

        let application = self.semantic_value_store()?.trait_application_data(header.trait_application());

        let trait_definition = symbol_diagnostic_identity(symbols, imported, application.definition().into())?;

        Ok(ImplementationDiagnosticContext { subject, trait_definition })
    }

    fn resolve_implementation_families(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        imported: Option<&ImportedSymbolSkeleton>,
        index: &super::index::ImplementationHeaderIndex,
        cancellation: &CancellationToken,
    ) -> Result<ResolvedImplementationFamilies, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let values = self.semantic_value_store()?;

        let headers = index
            .headers()
            .into_iter()
            .map(|header| (header.implementation(), header))
            .collect::<BTreeMap<_, _>>();

        let mut resolved = ResolvedImplementationFamilies::default();

        // Every declaration with the same subject and trait extends one family, so an arm may appear only once across
        // all of them.
        let mut seen = BTreeMap::<ImplementationSymbolId, Vec<SyntaxAnchor>>::new();

        if let Some(imported) = imported {
            for family in imported.implementation_overloads() {
                for arm in family.arms() {
                    if let AnySymbolId::NamedTraitImplementation(implementation) = arm {
                        let implementation = ImplementationSymbolId::from(*implementation);

                        resolved.listed.insert(implementation);
                        seen.entry(implementation).or_default();
                    }
                }
            }
        }

        for family in symbols
            .implementation_overloads()
            .iter()
            .filter(|family| family.origin() == SymbolOrigin::Source)
        {
            cancellation.check()?;

            let family_symbol = family.id().into();

            let family_anchor = family.syntax_anchor().ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(family_symbol),
                    crate::compilation::SemanticQueryViolation::Missing(
                        crate::compilation::SemanticDataKind::SourceAnchor,
                    ),
                )
            })?;

            let declaration = family_anchor
                .find_descendant::<ImplementationOverloadDeclarationSyntax>(self.syntax_tree())
                .ok_or_else(|| {
                    crate::compilation::SemanticQueryFailure::located_contract(
                        crate::compilation::SemanticQueryContext::Symbol(family_symbol),
                        crate::compilation::SemanticQueryViolation::Missing(
                            crate::compilation::SemanticDataKind::Syntax,
                        ),
                        SourceSpan::new(family_anchor.source_id(), family_anchor.range()),
                    )
                })?;

            let module = symbols.containing_module(family_symbol).ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(family_symbol),
                    crate::compilation::SemanticQueryViolation::Missing(
                        crate::compilation::SemanticDataKind::ContainingModule,
                    ),
                )
            })?;

            let expected = bind_family_header(
                binding_context,
                symbols,
                imported,
                module.id(),
                &declaration,
                &mut resolved.diagnostics,
            )?;

            for arm_anchor in family.arm_syntax() {
                let path = arm_anchor.find_descendant::<PathSyntax>(self.syntax_tree()).ok_or_else(|| {
                    crate::compilation::SemanticQueryFailure::located_contract(
                        crate::compilation::SemanticQueryContext::Symbol(family_symbol),
                        crate::compilation::SemanticQueryViolation::Missing(
                            crate::compilation::SemanticDataKind::Syntax,
                        ),
                        SourceSpan::new(arm_anchor.source_id(), arm_anchor.range()),
                    )
                })?;

                let Some(implementation) = bind_family_arm(
                    binding_context,
                    symbols,
                    imported,
                    module.id(),
                    &path,
                    &mut resolved.diagnostics,
                )?
                else {
                    continue;
                };

                let implementation = ImplementationSymbolId::from(implementation);

                resolved.listed.insert(implementation);

                let identity = symbol_diagnostic_identity(symbols, imported, implementation.into_any())?;

                if let Some(previous) = seen.get_mut(&implementation) {
                    resolved.diagnostics.add(implementation_overload_diagnostic(
                        *arm_anchor,
                        DiagnosticKind::CheckingDuplicateImplementationOverloadArm,
                        DiagnosticImplementationOverloadProblem::DuplicateArm { implementation: identity },
                        previous,
                    ));

                    previous.push(*arm_anchor);

                    continue;
                }

                seen.insert(implementation, vec![*arm_anchor]);

                let Some(expected) = &expected else {
                    continue;
                };

                let header = headers.get(&implementation).ok_or_else(|| {
                    crate::compilation::SemanticQueryFailure::located_contract(
                        crate::compilation::SemanticQueryContext::Symbol(implementation.into_any()),
                        crate::compilation::SemanticQueryViolation::Missing(
                            crate::compilation::SemanticDataKind::ImplementationCandidate,
                        ),
                        SourceSpan::new(arm_anchor.source_id(), arm_anchor.range()),
                    )
                })?;

                let actual = header.family_key(values);

                let Some(actual) = actual else {
                    resolved.diagnostics.add(implementation_overload_diagnostic(
                        *arm_anchor,
                        DiagnosticKind::CheckingInvalidImplementationOverloadArm,
                        DiagnosticImplementationOverloadProblem::ArmSubjectNotFamilyCompatible {
                            implementation: identity,
                        },
                        &[],
                    ));

                    continue;
                };

                if actual != *expected {
                    resolved.diagnostics.add(implementation_overload_diagnostic(
                        *arm_anchor,
                        DiagnosticKind::CheckingInvalidImplementationOverloadArm,
                        DiagnosticImplementationOverloadProblem::FamilyMismatch {
                            implementation: identity,
                            required: expected.diagnostic(symbols, imported)?,
                            provided: actual.diagnostic(symbols, imported)?,
                        },
                        &[],
                    ));
                }
            }
        }

        Ok(resolved)
    }
}

#[derive(Default)]
struct ResolvedImplementationFamilies {
    /// The implementations that an overload declaration lists.
    listed: BTreeSet<ImplementationSymbolId>,
    diagnostics: DiagnosticBag,
}

struct ImplementationDiagnosticContext {
    subject: DiagnosticType,
    trait_definition: bray_diagnostics::DiagnosticInterfaceSymbolIdentity,
}

fn bind_family_header(
    binding_context: &CompilationBindingContext<'_>,
    symbols: &SymbolGraph,
    imported: Option<&ImportedSymbolSkeleton>,
    module: bray_symbols::ModuleSymbolId,
    declaration: &ImplementationOverloadDeclarationSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<ImplementationFamilyKey>, FactQueryError> {
    let subject_syntax = declaration.implementation_overload_subject().type_expression();

    let subject = ImplementationFamilySubject::from_header_syntax(&subject_syntax, &mut |path| {
        bind_surface_path(binding_context, module, path, diagnostics)
    })?;

    let trait_definition = bind_surface_path(binding_context, module, &declaration.trait_path(), diagnostics)?;

    let subject = match subject {
        Ok(subject) => subject,
        Err(FamilyHeaderProblem::SubjectKind(path, symbol)) => {
            diagnostics.add(implementation_overload_diagnostic(
                SyntaxAnchor::from_node(&path),
                DiagnosticKind::CheckingInvalidImplementationOverloadHeader,
                DiagnosticImplementationOverloadProblem::HeaderSubjectKind {
                    subject: symbol_diagnostic_identity(symbols, imported, symbol)?,
                    actual: diagnostic_symbol_kind(symbol.kind()),
                },
                &[],
            ));

            return Ok(None);
        }
        Err(FamilyHeaderProblem::Form) => {
            diagnostics.add(implementation_overload_diagnostic(
                SyntaxAnchor::from_node(&subject_syntax),
                DiagnosticKind::CheckingInvalidImplementationOverloadHeader,
                DiagnosticImplementationOverloadProblem::HeaderSubjectForm,
                &[],
            ));

            return Ok(None);
        }
        Err(FamilyHeaderProblem::Unresolved) => return Ok(None),
    };

    let trait_definition = match trait_definition {
        Some(AnySymbolId::Trait(trait_definition)) => trait_definition,
        Some(symbol) => {
            diagnostics.add(implementation_overload_diagnostic(
                SyntaxAnchor::from_node(&declaration.trait_path()),
                DiagnosticKind::CheckingInvalidImplementationOverloadHeader,
                DiagnosticImplementationOverloadProblem::HeaderTraitKind {
                    trait_definition: symbol_diagnostic_identity(symbols, imported, symbol)?,
                    actual: diagnostic_symbol_kind(symbol.kind()),
                },
                &[],
            ));

            return Ok(None);
        }
        None => return Ok(None),
    };

    Ok(Some(ImplementationFamilyKey::new(subject, trait_definition)))
}

fn bind_family_arm(
    binding_context: &CompilationBindingContext<'_>,
    symbols: &SymbolGraph,
    imported: Option<&ImportedSymbolSkeleton>,
    module: bray_symbols::ModuleSymbolId,
    path: &PathSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<NamedTraitImplementationSymbolId>, FactQueryError> {
    let result = bind_surface_path(binding_context, module, path, diagnostics)?;

    let Some(result) = result else {
        return Ok(None);
    };

    let AnySymbolId::NamedTraitImplementation(implementation) = result else {
        diagnostics.add(implementation_overload_diagnostic(
            SyntaxAnchor::from_node(path),
            DiagnosticKind::CheckingInvalidImplementationOverloadArm,
            DiagnosticImplementationOverloadProblem::ArmSymbolKind {
                implementation: symbol_diagnostic_identity(symbols, imported, result)?,
                actual: diagnostic_symbol_kind(result.kind()),
            },
            &[],
        ));

        return Ok(None);
    };

    Ok(Some(implementation))
}

fn implementation_overload_diagnostic(
    anchor: SyntaxAnchor,
    kind: DiagnosticKind,
    problem: DiagnosticImplementationOverloadProblem,
    previous: &[SyntaxAnchor],
) -> Diagnostic {
    let span = SourceSpan::new(anchor.source_id(), anchor.range());

    let label = if kind == DiagnosticKind::CheckingDuplicateImplementationOverloadArm {
        DiagnosticLabelKind::DuplicateOverloadArm
    } else {
        DiagnosticLabelKind::InvalidOverload
    };

    let mut diagnostic = source_diagnostic(anchor, kind)
        .with_label(DiagnosticLabel::primary(label, span))
        .with_arg(DiagnosticArg::implementation_overload_problem(problem));

    if kind == DiagnosticKind::CheckingInvalidImplementationOverloadArm {
        diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ListMatchingImplementations));
    }

    previous.iter().copied().fold(diagnostic, |diagnostic, previous| {
        diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::FirstDeclaration,
            SourceSpan::new(previous.source_id(), previous.range()),
        ))
    })
}

fn bind_surface_path(
    binding_context: &CompilationBindingContext<'_>,
    module: bray_symbols::ModuleSymbolId,
    path: &bray_syntax::PathSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let result = binding_context
        .bind_surface_path(module, path, NameAccess::Local)
        .map_err(binding_query_error)?;

    diagnostics.add_range(result.diagnostics().iter().cloned());

    match result.value() {
        MemberLookupResult::Found(symbol) => Ok(Some(*symbol)),
        MemberLookupResult::NotFound
        | MemberLookupResult::UndeclaredDependency
        | MemberLookupResult::WrongKind(_)
        | MemberLookupResult::Ambiguous(_)
        | MemberLookupResult::Inaccessible(_)
        | MemberLookupResult::Malformed(_) => Ok(None),
    }
}

fn add_participant_diagnostic(
    diagnostics: &mut DiagnosticBag,
    participant: Option<&bray_symbols::ParticipatingImplementation>,
    symbols: &bray_symbols::SymbolGraph,
    kind: DiagnosticKind,
    context: &ImplementationDiagnosticContext,
    related: Option<SyntaxAnchor>,
    note: DiagnosticNoteKind,
) {
    let Some(participant) = participant else {
        return;
    };

    let participant_diagnostic =
        |anchor| participant_diagnostic(anchor, kind, context, related).with_note(DiagnosticNote::new(note));

    match participant.evidence().kind() {
        ImplementationParticipationKind::Declared => {
            if let Some(anchor) = symbols.declaration_syntax_anchor(participant.implementation().into_any()) {
                diagnostics.add(participant_diagnostic(anchor));
            }
        }
        ImplementationParticipationKind::ExplicitUsing => {
            diagnostics.add_range(
                participant
                    .evidence()
                    .using_declarations()
                    .iter()
                    .copied()
                    .map(participant_diagnostic),
            );
        }
        ImplementationParticipationKind::CompilerKnown => {}
    }
}

fn participant_diagnostic(
    anchor: SyntaxAnchor,
    kind: DiagnosticKind,
    context: &ImplementationDiagnosticContext,
    related: Option<SyntaxAnchor>,
) -> Diagnostic {
    let label = match kind {
        DiagnosticKind::CheckingOverlappingImplementation => DiagnosticLabelKind::OverlappingImplementation,
        DiagnosticKind::CheckingUngroupedImplementationOverloads => {
            DiagnosticLabelKind::UngroupedImplementationOverload
        }
        _ => unreachable!("participant diagnostics must describe implementation conflicts"),
    };

    let span = SourceSpan::new(anchor.source_id(), anchor.range());

    let diagnostic = source_diagnostic(anchor, kind)
        .with_label(DiagnosticLabel::primary(label, span))
        .with_arg(DiagnosticArg::actual_type(context.subject.clone()))
        .with_arg(DiagnosticArg::interface_symbol_identity(context.trait_definition.clone()));

    let Some(related) = related else {
        return diagnostic;
    };

    diagnostic.with_related_location(DiagnosticRelatedLocation::new(
        DiagnosticRelatedLocationKind::ConflictingDeclaration,
        SourceSpan::new(related.source_id(), related.range()),
    ))
}

fn coherence_limit_diagnostic(
    left: Option<&bray_symbols::ParticipatingImplementation>,
    right: Option<&bray_symbols::ParticipatingImplementation>,
    symbols: &bray_symbols::SymbolGraph,
    actual: u64,
    maximum: u64,
) -> Diagnostic {
    let kind = DiagnosticKind::CheckingImplementationCoherenceLimitExceeded;

    let diagnostic = [left, right]
        .into_iter()
        .flatten()
        .find_map(|participant| participant_source_anchor(participant, symbols))
        .map_or_else(
            || Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error),
            |anchor| {
                let span = SourceSpan::new(anchor.source_id(), anchor.range());

                source_diagnostic(anchor, kind).with_label(DiagnosticLabel::primary(
                    DiagnosticLabelKind::ImplementationCoherenceLimitExceeded,
                    span,
                ))
            },
        );

    diagnostic
        .with_arg(DiagnosticArg::actual_count(actual))
        .with_arg(DiagnosticArg::maximum_count(maximum))
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticBag, DiagnosticKind};

    use crate::fact::CompilationFactKey;
    use crate::test_support::{compilation, compilation_with_options, diagnostic_kinds};
    use crate::{Compilation, CompilationOptions, SelectedTarget, SemanticAnalysisLimits, WorkerBudget};

    const OVERLOAD_SURFACE: &str = r#"
    module app;

    trait Reader<Mode>
    {
    }

    struct Buffer<T>
    {
    }

    struct Pair<First, Second>
    {
    }

    struct Bytes
    {
    }

    struct Lines
    {
    }
    "#;

    /// Two implementations of `Reader<Bytes>` for the same exact `Buffer<Bytes>` type.
    const EXACT_DUPLICATE_IMPLEMENTATIONS: &str = r#"
    impl FirstReader = Buffer<Bytes>(Reader<Bytes>)
    {
    }

    impl SecondReader = Buffer<Bytes>(Reader<Bytes>)
    {
    }
    "#;

    #[test]
    fn disjoint_implementation_overload_arms_form_one_valid_family() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = Buffer<T>(Reader<Bytes>)
                {
                }

                impl LinesReader = Buffer<T>(Reader<Lines>)
                {
                }

                overload Buffer(Reader) =
                {
                    BytesReader,
                    LinesReader,
                }
            "#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        assert!(
            compilation
                .state
                .fact_runtime
                .dependencies(&CompilationFactKey::ImplementationCoherence)
                .is_ok_and(|dependencies| dependencies.is_some())
        );
    }

    #[test]
    fn exact_and_generic_implementation_overlap_is_reported_at_each_declaration() {
        let exact = compilation(&format!("{OVERLOAD_SURFACE}{}", EXACT_DUPLICATE_IMPLEMENTATIONS));

        assert_eq!(
            diagnostic_kinds(exact.semantic_diagnostics())
                .into_iter()
                .filter(|kind| *kind == DiagnosticKind::CheckingOverlappingImplementation)
                .count(),
            2
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            exact.semantic_diagnostics(),
            DiagnosticKind::CheckingOverlappingImplementation,
        );

        for diagnostic in exact
            .semantic_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingOverlappingImplementation)
        {
            bray_testing::assert_goal_state_diagnostic(diagnostic);
        }

        let generic = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl FirstReader = Buffer<T>(Reader<T>)
                {
                }

                impl SecondReader = Buffer<U>(Reader<U>)
                {
                }
            "#
        ));

        assert_eq!(
            diagnostic_kinds(generic.semantic_diagnostics())
                .into_iter()
                .filter(|kind| *kind == DiagnosticKind::CheckingOverlappingImplementation)
                .count(),
            2
        );

        for diagnostic in generic
            .semantic_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingOverlappingImplementation)
        {
            bray_testing::assert_goal_state_diagnostic(diagnostic);
        }
    }

    #[test]
    fn implementation_coherence_stops_at_the_comparison_limit() {
        let source = format!("{OVERLOAD_SURFACE}{}", EXACT_DUPLICATE_IMPLEMENTATIONS);

        let options = CompilationOptions::new(
            WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            SelectedTarget::baseline(),
        )
        .with_semantic_analysis_limits(SemanticAnalysisLimits::new(256, 0));

        let compilation = compilation_with_options(&source, options);

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingImplementationCoherenceLimitExceeded]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingImplementationCoherenceLimitExceeded,
        );
    }

    #[test]
    fn constraints_and_repeated_parameters_can_prove_implementations_disjoint() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl Repeated = Pair<T, T>(Reader<Bytes>)
                {
                }

                impl Different = Pair<Bytes, Lines>(Reader<Bytes>)
                {
                }

                impl Impossible = Buffer<T>(Reader<Bytes>)
                    with(false)
                {
                }

                impl Concrete = Buffer<Bytes>(Reader<Bytes>)
                {
                }
            "#
        ));

        let diagnostic_kinds = diagnostic_kinds(compilation.semantic_diagnostics());

        assert!(!diagnostic_kinds.contains(&DiagnosticKind::CheckingOverlappingImplementation));

        assert!(!diagnostic_kinds.contains(&DiagnosticKind::CheckingUngroupedImplementationOverloads));
    }

    #[test]
    fn a_constrained_implementation_overlaps_only_where_its_constraints_hold() {
        // `Buffer<T>` can be `Buffer<Bytes>` only, because only `Bytes` is `Marked`.
        let surface = format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                trait Marked
                {
                }

                impl BytesMarked = Bytes(Marked)
                {
                }

                impl MarkedReader = Buffer<T>(Reader<Lines>)
                    with(T: Marked)
                {
                }
            "#
        );

        for (implementation, overlaps) in [
            ("impl BytesReader = Buffer<Bytes>(Reader<Lines>) {}", true),
            ("impl LinesReader = Buffer<Lines>(Reader<Lines>) {}", false),
        ] {
            let compilation = compilation(&format!("{surface}{implementation}"));

            assert_eq!(
                diagnostic_kinds(compilation.semantic_diagnostics())
                    .contains(&DiagnosticKind::CheckingOverlappingImplementation),
                overlaps,
                "{implementation}"
            );
        }

        // Another application of the trait for a subject that the constraint rules out needs no overload family.
        let compilation = compilation(&format!(
            "{surface}{}",
            "impl LinesBytesReader = Buffer<Lines>(Reader<Bytes>) {}"
        ));

        assert!(diagnostic_kinds(compilation.semantic_diagnostics()).is_empty());
    }

    #[test]
    fn a_source_implementation_cannot_take_the_key_of_a_built_in_integer_conversion() {
        let conversion = |subject: &str, target: &str| {
            format!(
                r#"
                module app;

                struct Port
                {{
                    value: u16;
                }}

                impl Conversion = {subject}(CheckedConvertTo<{target}>)
                {{
                    type Error = ConversionError;

                    consume func convert_checked() -> Result<{target}, ConversionError>
                    {{
                        return Error(ConversionError.OutOfRange);
                    }}
                }}
                "#
            )
        };

        let duplicate = compilation(&conversion("i32", "u8"));

        assert!(
            diagnostic_kinds(coherence_diagnostics(&duplicate))
                .contains(&DiagnosticKind::CheckingOverlappingImplementation)
        );

        // A source type isn't an integer type, so its conversion is disjoint from the built-in ones.
        let distinct = compilation(&conversion("Port", "u8"));

        assert!(diagnostic_kinds(coherence_diagnostics(&distinct)).is_empty());
    }

    #[test]
    fn a_source_implementation_cannot_take_the_key_of_a_built_in_scalar_implementation() {
        let implementation = |subject: &str, header: &str, member: &str| {
            format!(
                r#"
                module app;

                struct Meters
                {{
                    value: u32;
                }}

                impl Source = {subject}({header})
                {{
                    {member}
                }}
                "#
            )
        };

        let addition = |subject: &str| {
            implementation(
                subject,
                &format!("Add<{subject}>"),
                &format!("type Output = {subject}; func add(pos rhs: &{subject}) -> {subject} {{ return *rhs; }}"),
            )
        };

        let equality = |subject: &str| {
            implementation(
                subject,
                &format!("Equatable<{subject}>"),
                &format!("func equals(pos rhs: &{subject}) -> bool {{ return true; }}"),
            )
        };

        // The built-in implementation already exists, so the diagnostic says to use it.
        for source in [
            addition("u32"),
            addition("r64"),
            addition("c64"),
            equality("bool"),
            equality("string"),
            equality("(u32, bool)"),
        ] {
            let duplicate = compilation(&source);

            let overlap = coherence_diagnostics(&duplicate)
                .iter()
                .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingOverlappingImplementation)
                .unwrap_or_else(|| panic!("the duplicate key is an overlap: {source}"));

            assert_eq!(
                overlap
                    .notes()
                    .iter()
                    .map(bray_diagnostics::DiagnosticNote::kind)
                    .collect::<Vec<_>>(),
                vec![bray_diagnostics::DiagnosticNoteKind::UseBuiltInImplementation]
            );
        }

        for source in [addition("Meters"), equality("Meters")] {
            assert!(
                diagnostic_kinds(coherence_diagnostics(&compilation(&source))).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn disjoint_subject_patterns_do_not_require_an_overload_family() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = Buffer<Bytes>(Reader<Bytes>)
                {
                }

                impl LinesReader = Buffer<Lines>(Reader<Lines>)
                {
                }
            "#
        ));

        let diagnostic_kinds = diagnostic_kinds(compilation.semantic_diagnostics());

        assert!(!diagnostic_kinds.contains(&DiagnosticKind::CheckingUngroupedImplementationOverloads));
    }

    #[test]
    fn disjoint_trait_applications_require_one_explicit_overload_family() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = Buffer<T>(Reader<Bytes>)
                {
                }

                impl LinesReader = Buffer<T>(Reader<Lines>)
                {
                }
            "#
        ));

        assert_eq!(
            diagnostic_kinds(compilation.semantic_diagnostics())
                .into_iter()
                .filter(|kind| { *kind == DiagnosticKind::CheckingUngroupedImplementationOverloads })
                .count(),
            2
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.semantic_diagnostics(),
            DiagnosticKind::CheckingUngroupedImplementationOverloads,
        );
    }

    #[test]
    fn implementation_overload_header_requires_a_structural_subject() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
overload Reader(Buffer) =
{
}
"#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingInvalidImplementationOverloadHeader]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingInvalidImplementationOverloadHeader,
        );
    }

    #[test]
    fn implementation_overload_arm_reports_the_exact_family_mismatch() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                trait Writer<Mode>
                {
                }

                impl BytesWriter = Buffer<T>(Writer<Bytes>)
                {
                }

                overload Buffer(Reader) =
                {
                    BytesWriter,
                }
            "#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingInvalidImplementationOverloadArm]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingInvalidImplementationOverloadArm,
        );
    }

    #[test]
    fn type_form_implementation_overload_families_group_type_form_arms() {
        let grouped = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = &Buffer<T>?(Reader<Bytes>)
                {
                }

                impl LinesReader = &Buffer<T>?(Reader<Lines>)
                {
                }

                impl PairBytesReader = (Buffer<T>, [Bytes])(Reader<Bytes>)
                {
                }

                impl PairLinesReader = (Buffer<T>, [Bytes])(Reader<Lines>)
                {
                }

                overload (&Buffer?)(Reader) =
                {
                    BytesReader,
                    LinesReader,
                }

                overload ((Buffer, [Bytes]))(Reader) =
                {
                    PairBytesReader,
                    PairLinesReader,
                }
            "#
        ));

        let diagnostics = coherence_diagnostics(&grouped);

        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let ungrouped = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = &Buffer<T>?(Reader<Bytes>)
                {
                }

                impl LinesReader = &Buffer<T>?(Reader<Lines>)
                {
                }
            "#
        ));

        assert_eq!(
            diagnostic_kinds(coherence_diagnostics(&ungrouped)),
            [
                DiagnosticKind::CheckingUngroupedImplementationOverloads,
                DiagnosticKind::CheckingUngroupedImplementationOverloads,
            ]
        );
    }

    #[test]
    fn implementation_overload_header_rejects_subjects_without_a_family_form() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
overload (Buffer<Bytes>?)(Reader) =
{
}
"#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingInvalidImplementationOverloadHeader]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingInvalidImplementationOverloadHeader,
        );
    }

    #[test]
    fn implementation_overload_arm_reports_a_type_form_family_mismatch() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = Buffer<T>(Reader<Bytes>)
                {
                }

                overload (Buffer?)(Reader) =
                {
                    BytesReader,
                }
            "#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingInvalidImplementationOverloadArm]
        );
    }

    #[test]
    fn implementation_overload_repeated_arm_retains_every_prior_origin() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
                impl BytesReader = Buffer<T>(Reader<Bytes>)
                {
                }

                overload Buffer(Reader) =
                {
                    BytesReader,
                    BytesReader,
                    BytesReader,
                }
            "#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        let duplicates = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingDuplicateImplementationOverloadArm)
            .collect::<Vec<_>>();

        assert_eq!(duplicates.len(), 2);
        assert_eq!(duplicates[0].related_locations().len(), 1);
        assert_eq!(duplicates[1].related_locations().len(), 2);

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingDuplicateImplementationOverloadArm,
        );
    }

    #[test]
    fn overload_declarations_with_one_subject_and_trait_extend_one_family() {
        let implementations = r#"
            impl BytesReader = Buffer<T>(Reader<Bytes>)
            {
            }

            impl LinesReader = Buffer<T>(Reader<Lines>)
            {
            }

            overload Buffer(Reader) =
            {
                BytesReader,
            }
        "#;

        let extended = compilation(&format!(
            "{OVERLOAD_SURFACE}{implementations}{}",
            "overload Buffer(Reader) = { LinesReader, }"
        ));

        assert!(diagnostic_kinds(coherence_diagnostics(&extended)).is_empty());

        // An arm that the family already lists isn't added again.
        let repeated = compilation(&format!(
            "{OVERLOAD_SURFACE}{implementations}{}",
            "overload Buffer(Reader) = { LinesReader, BytesReader, }"
        ));

        assert_eq!(
            diagnostic_kinds(coherence_diagnostics(&repeated)),
            [DiagnosticKind::CheckingDuplicateImplementationOverloadArm]
        );
    }

    #[test]
    fn a_built_in_implementation_belongs_to_the_family_of_its_subject_and_trait() {
        let conversion = |family: &str| {
            format!(
                r#"
                module app;

                struct Port
                {{
                    value: u16;
                }}

                impl PortConversion = u16(CheckedConvertTo<Port>)
                {{
                    type Error = ConversionError;

                    consume func convert_checked() -> Result<Port, ConversionError>
                    {{
                        return Error(ConversionError.OutOfRange);
                    }}
                }}
                {family}
                "#
            )
        };

        let ungrouped = compilation(&conversion(""));

        assert!(
            diagnostic_kinds(coherence_diagnostics(&ungrouped))
                .contains(&DiagnosticKind::CheckingUngroupedImplementationOverloads)
        );

        let grouped = compilation(&conversion("overload u16(CheckedConvertTo) = { PortConversion, }"));

        assert!(diagnostic_kinds(coherence_diagnostics(&grouped)).is_empty());
    }

    #[test]
    fn implementation_overload_arm_requires_a_named_trait_implementation() {
        let compilation = compilation(&format!(
            "{OVERLOAD_SURFACE}{}",
            r#"
overload Buffer(Reader) =
{
    Bytes,
}
"#
        ));

        let diagnostics = coherence_diagnostics(&compilation);

        assert_eq!(
            diagnostic_kinds(diagnostics),
            [DiagnosticKind::CheckingInvalidImplementationOverloadArm]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingInvalidImplementationOverloadArm,
        );
    }

    /// Returns the implementation coherence diagnostics of a completed validation.
    fn coherence_diagnostics(compilation: &Compilation) -> &DiagnosticBag {
        compilation
            .implementation_coherence_diagnostics(&compilation.state.cancellation)
            .unwrap_or_else(|error| panic!("coherence validation must complete: {error:?}"))
    }
}
