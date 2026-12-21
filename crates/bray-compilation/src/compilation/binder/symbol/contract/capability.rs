use std::collections::{BTreeMap, BTreeSet};

use bray_binder::bind_trusted_capability_clause;
use bray_diagnostics::{
    DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticResult,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableSymbolId, CallableTrust, TrustedCapabilityRequirement, TrustedCapabilitySymbolId,
};
use bray_syntax::{LambdaExpressionSyntax, UsesClauseSyntax, syntax_node_view};

use super::super::surface::{symbol_ordinal, with_declaration_root};
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, semantic_contract_binding_error as binding_contract,
};
use crate::compilation::diagnostics::source_diagnostic;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};

use super::predicate::{ContractClauseSyntax, direct_contract_clauses};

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
    trust: CallableTrust,
    declared: &[DeclaredTrustedCapability],
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    if trust == CallableTrust::Trusted || declared.is_empty() {
        return Ok(());
    }

    for (capability, origins) in by_capability(declared) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            &origins,
            DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
            capability,
        )?);
    }

    Ok(())
}

/// The trusted capabilities that the operations of a body may use.
#[derive(Default)]
pub(in crate::compilation) struct PermittedCapabilities {
    /// Whether the declaration is `trusted`, so that it can list capabilities.
    is_trusted: bool,
    listed: BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
    /// Whether the clause has errors of its own, so that what it lists is unknown.
    is_recovered: bool,
    reports_unused: bool,
}

impl PermittedCapabilities {
    /// Returns what the `uses(...)` of a declared callable permits.
    pub(in crate::compilation) fn of_callable(
        context: &CompilationBindingContext<'_>,
        callable: CallableSymbolId,
        trust: CallableTrust,
    ) -> BindingQueryResult<Self> {
        let clauses = with_declaration_root(context, callable.into_any(), |root| Ok(direct_contract_clauses(root)))?;

        Self::of_clauses(context, callable.into_any(), clauses, None, trust)
    }

    /// Returns what the `uses(...)` of a lambda permits.
    pub(in crate::compilation) fn of_lambda(
        context: &CompilationBindingContext<'_>,
        owner: AnySymbolId,
        syntax: &LambdaExpressionSyntax,
        trust: CallableTrust,
    ) -> BindingQueryResult<Self> {
        let parameters = syntax.parameter_list();

        Self::of_clauses(
            context,
            owner,
            direct_contract_clauses(syntax_node_view(syntax)),
            Some(&parameters),
            trust,
        )
    }

    fn of_clauses(
        context: &CompilationBindingContext<'_>,
        owner: AnySymbolId,
        clauses: Vec<ContractClauseSyntax>,
        parameters: Option<&bray_syntax::ParameterListSyntax>,
        trust: CallableTrust,
    ) -> BindingQueryResult<Self> {
        let uses = clauses.into_iter().filter_map(|clause| match clause {
            ContractClauseSyntax::Uses(clause) => Some(clause),
            ContractClauseSyntax::Requires(_) | ContractClauseSyntax::Ensures(_) | ContractClauseSyntax::With => None,
        });

        let declared = bind_trusted_capability_clauses(context, owner, uses, parameters)?;

        Ok(Self {
            is_trusted: trust == CallableTrust::Trusted,
            listed: by_capability(declared.value()),
            is_recovered: declared.diagnostics().has_errors(),
            reports_unused: trust == CallableTrust::Trusted,
        })
    }

    /// Returns the same capabilities for one of several bodies that share them, which doesn't have to use them all.
    pub(in crate::compilation) fn without_unused_errors(mut self) -> Self {
        self.reports_unused = false;

        self
    }

    /// Whether a capability is listed and not among the used ones.
    pub(in crate::compilation) fn has_unused(
        &self,
        used: &BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
    ) -> bool {
        self.listed.keys().any(|capability| !used.contains_key(capability))
    }
}

/// Returns the errors for the trusted capabilities that a body uses, each with where the body uses it, against the ones
/// it may use. A `trusted` declaration lists exactly what its body uses, and any other body uses none.
pub(in crate::compilation) fn trusted_capability_use_errors(
    context: &CompilationBindingContext<'_>,
    permitted: &PermittedCapabilities,
    used: &BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
) -> BindingQueryResult<DiagnosticBag> {
    let mut diagnostics = DiagnosticBag::new();

    // The contract reports a broken `uses(...)`.
    if permitted.is_recovered {
        return Ok(diagnostics);
    }

    let undeclared = if permitted.is_trusted {
        DiagnosticKind::CheckingUndeclaredTrustedCapability
    } else {
        DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable
    };

    for (capability, origins) in used.iter().filter(|(capability, _)| !permitted.listed.contains_key(capability)) {
        diagnostics.add(trusted_capability_diagnostic(context, origins, undeclared, *capability)?);
    }

    if permitted.reports_unused {
        for (capability, origins) in permitted.listed.iter().filter(|(capability, _)| !used.contains_key(capability)) {
            diagnostics.add(trusted_capability_diagnostic(
                context,
                origins,
                DiagnosticKind::CheckingUnusedTrustedCapability,
                *capability,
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

fn trusted_capability_diagnostic(
    context: &CompilationBindingContext<'_>,
    origins: &BTreeSet<bray_declarations::SyntaxAnchor>,
    kind: DiagnosticKind,
    capability: TrustedCapabilitySymbolId,
) -> BindingQueryResult<bray_diagnostics::Diagnostic> {
    let name = context.symbols.member_name(capability.into()).ok_or_else(|| {
        binding_contract(
            SemanticQueryContext::Symbol(capability.into()),
            SemanticQueryViolation::Missing(SemanticDataKind::MemberName),
        )
    })?;

    let anchor = *origins.first().expect("a reported capability is listed or used somewhere");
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

    for origin in origins.iter().skip(1) {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            SourceSpan::new(origin.source_id(), origin.range()),
        ));
    }

    Ok(diagnostic)
}
