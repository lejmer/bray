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

/// Reports the capabilities that a declaration lists in `uses(...)` although it isn't `trusted`.
pub(in crate::compilation) fn validate_declared_trusted_capabilities(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    trust: CallableTrust,
    declared: &[DeclaredTrustedCapability],
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    if trust == CallableTrust::Trusted || declared.is_empty() {
        return Ok(());
    }

    let anchor = declaration_anchor(context, owner)?;

    for (capability, origins) in by_capability(declared) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            origins,
            anchor,
            DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
            capability,
        )?);
    }

    Ok(())
}

/// Returns the errors for the trusted capabilities that a callable's body uses, each with where the body uses it, against
/// the ones that its declaration lists in `uses(...)`. A `trusted` declaration lists exactly what its body uses, and any
/// other declaration uses none.
pub(in crate::compilation) fn trusted_capability_use_errors(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
    trust: CallableTrust,
    used: &BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
) -> BindingQueryResult<DiagnosticBag> {
    let mut diagnostics = DiagnosticBag::new();
    let declared = bind_declared_trusted_capabilities(context, owner)?;

    // The contract reports a broken `uses(...)`, and what it lists is unknown.
    if declared.diagnostics().has_errors() {
        return Ok(diagnostics);
    }

    let declared = by_capability(declared.value());

    if declared.is_empty() && used.is_empty() {
        return Ok(diagnostics);
    }

    let anchor = declaration_anchor(context, owner.into_any())?;

    let undeclared = if trust == CallableTrust::Trusted {
        DiagnosticKind::CheckingUndeclaredTrustedCapability
    } else {
        DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable
    };

    for (capability, origins) in used.iter().filter(|(capability, _)| !declared.contains_key(capability)) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            origins.iter().copied(),
            anchor,
            undeclared,
            *capability,
        )?);
    }

    if trust == CallableTrust::Trusted {
        for (capability, origins) in declared.into_iter().filter(|(capability, _)| !used.contains_key(capability)) {
            diagnostics.add(trusted_capability_diagnostic(
                context,
                origins,
                anchor,
                DiagnosticKind::CheckingUnusedTrustedCapability,
                capability,
            )?);
        }
    }

    Ok(diagnostics)
}

fn by_capability(
    declared: &[DeclaredTrustedCapability],
) -> BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>> {
    let mut by_capability = BTreeMap::<_, BTreeSet<_>>::new();

    for capability in declared {
        by_capability
            .entry(capability.capability())
            .or_default()
            .insert(capability.source());
    }

    by_capability
}

fn declaration_anchor(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
) -> BindingQueryResult<bray_declarations::SyntaxAnchor> {
    context.symbols.declaration_syntax_anchor(owner).ok_or_else(|| {
        query_contract(
            owner,
            CallableContractsQuery::KIND,
            SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
        )
    })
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
