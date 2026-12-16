use std::collections::{BTreeMap, BTreeSet};

use bray_binder::bind_trusted_capability_clause;
use bray_diagnostics::{
    DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticResult,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableContractsQuery, CallableSymbolId, CallableTrust, SymbolQueryContract,
    TrustedCapabilityRequirement, TrustedCapabilitySymbolId,
};
use bray_syntax::UsesClauseSyntax;

use super::super::surface::{symbol_ordinal, with_declaration_root};
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, semantic_contract_binding_error as binding_contract,
    symbol_query_contract_binding_error as query_contract,
};
use crate::compilation::diagnostics::source_diagnostic;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};

use super::predicate::{ContractClauseSyntax, direct_contract_clauses};

pub(in crate::compilation) fn bind_declared_trusted_capabilities(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<Vec<DeclaredTrustedCapability>>> {
    let clauses = with_declaration_root(context, owner.into_any(), |root| Ok(direct_contract_clauses(root)))?;

    bind_trusted_capability_clauses(
        context,
        owner.into_any(),
        clauses.into_iter().filter_map(|clause| match clause {
            ContractClauseSyntax::Uses(clause) => Some(clause),
            ContractClauseSyntax::Requires(_) | ContractClauseSyntax::Ensures(_) | ContractClauseSyntax::With => None,
        }),
        None,
    )
}

pub(in crate::compilation) fn bind_trusted_capability_clauses(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    clauses: impl IntoIterator<Item = UsesClauseSyntax>,
    parameters: Option<&bray_syntax::ParameterListSyntax>,
) -> BindingQueryResult<DiagnosticResult<Vec<DeclaredTrustedCapability>>> {
    let mut capabilities = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        let result = bind_trusted_capability_clause(context, owner, &clause, parameters)?;

        let (symbols, clause_diagnostics) = result.into_parts();

        diagnostics = diagnostics.merged(&clause_diagnostics);

        for capability in symbols {
            let ordinal = symbol_ordinal(capabilities.len())?;

            capabilities.push(DeclaredTrustedCapability::new(
                TrustedCapabilityRequirement::new(ordinal, capability.symbol()),
                capability.source(),
            ));
        }
    }

    Ok(DiagnosticResult::new(capabilities, diagnostics))
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::compilation) struct DeclaredTrustedCapability {
    requirement: TrustedCapabilityRequirement,
    source: bray_declarations::SyntaxAnchor,
}

impl DeclaredTrustedCapability {
    const fn new(requirement: TrustedCapabilityRequirement, source: bray_declarations::SyntaxAnchor) -> Self {
        Self { requirement, source }
    }

    pub(in crate::compilation) const fn requirement(self) -> TrustedCapabilityRequirement {
        self.requirement
    }

    const fn capability(self) -> TrustedCapabilitySymbolId {
        *self.requirement.capability()
    }

    const fn source(self) -> bray_declarations::SyntaxAnchor {
        self.source
    }
}

pub(in crate::compilation) fn validate_trusted_capabilities(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    trust: CallableTrust,
    declared: &[DeclaredTrustedCapability],
    used: Option<&[bray_bound_tree::TrustedCapabilityUse]>,
    is_recovered: bool,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    let has_body = used.is_some();
    let mut declared_by_capability = BTreeMap::<_, BTreeSet<_>>::new();

    for capability in declared {
        declared_by_capability
            .entry(capability.capability())
            .or_default()
            .insert(capability.source());
    }

    let used_by_capability = used
        .unwrap_or_default()
        .iter()
        .map(|use_| (use_.capability(), use_))
        .collect::<BTreeMap<_, _>>();

    let declared = declared_by_capability.keys().copied().collect::<BTreeSet<_>>();

    let used = used_by_capability.keys().copied().collect::<BTreeSet<_>>();

    if declared.is_empty() && used.is_empty() {
        return Ok(());
    }

    if trust != CallableTrust::Trusted {
        let anchor = context.symbols.declaration_syntax_anchor(owner).ok_or_else(|| {
            query_contract(
                owner,
                CallableContractsQuery::KIND,
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
            )
        })?;

        for capability in declared.union(&used) {
            diagnostics.add(trusted_capability_diagnostic(
                context,
                trusted_capability_origins(*capability, &declared_by_capability, &used_by_capability),
                anchor,
                DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
                *capability,
            )?);
        }

        return Ok(());
    }

    if !has_body {
        return Ok(());
    }

    let anchor = context.symbols.declaration_syntax_anchor(owner).ok_or_else(|| {
        query_contract(
            owner,
            CallableContractsQuery::KIND,
            SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
        )
    })?;

    for capability in used.difference(&declared) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            used_by_capability
                .get(capability)
                .into_iter()
                .flat_map(|use_| use_.sources().iter().map(|source| source.syntax())),
            anchor,
            DiagnosticKind::CheckingUndeclaredTrustedCapability,
            *capability,
        )?);
    }

    if is_recovered {
        return Ok(());
    }

    for capability in declared.difference(&used) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            declared_by_capability
                .get(capability)
                .into_iter()
                .flat_map(|origins| origins.iter().copied()),
            anchor,
            DiagnosticKind::CheckingUnusedTrustedCapability,
            *capability,
        )?);
    }

    Ok(())
}

fn trusted_capability_diagnostic(
    context: &CompilationBindingContext<'_>,
    origins: impl IntoIterator<Item = bray_declarations::SyntaxAnchor>,
    fallback: bray_declarations::SyntaxAnchor,
    kind: DiagnosticKind,
    capability: TrustedCapabilitySymbolId,
) -> BindingQueryResult<bray_diagnostics::Diagnostic> {
    let name = context.symbols.member_name(capability.into()).ok_or_else(|| {
        binding_contract(
            SemanticQueryContext::Symbol(capability.into()),
            SemanticQueryViolation::Missing(SemanticDataKind::MemberName),
        )
    })?;

    let origins = origins.into_iter().collect::<BTreeSet<_>>();
    let anchor = origins.first().copied().unwrap_or(fallback);
    let span = SourceSpan::new(anchor.source_id(), anchor.range());

    let name = DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(&name));

    let mut diagnostic = source_diagnostic(anchor, kind)
        .with_arg(name.clone())
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::InvalidTrustedCapabilityRequirement,
            span,
        ));

    if kind == DiagnosticKind::CheckingUndeclaredTrustedCapability {
        diagnostic = diagnostic.with_note(
            bray_diagnostics::DiagnosticNote::new(bray_diagnostics::DiagnosticNoteKind::DeclareTrustedCapability)
                .with_arg(name),
        );
    }

    for origin in origins.into_iter().skip(1) {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            SourceSpan::new(origin.source_id(), origin.range()),
        ));
    }

    Ok(diagnostic)
}

fn trusted_capability_origins<'a>(
    capability: TrustedCapabilitySymbolId,
    declared: &'a BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
    used: &'a BTreeMap<TrustedCapabilitySymbolId, &bray_bound_tree::TrustedCapabilityUse>,
) -> impl Iterator<Item = bray_declarations::SyntaxAnchor> + 'a {
    declared
        .get(&capability)
        .into_iter()
        .flat_map(|origins| origins.iter().copied())
        .chain(
            used.get(&capability)
                .into_iter()
                .flat_map(|use_| use_.sources().iter().map(|source| source.syntax())),
        )
}
