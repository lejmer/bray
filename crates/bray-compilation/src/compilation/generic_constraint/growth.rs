//! Searches for an implementation that need the same implementation again for ever larger types.
//!
//! An implementation whose `with(...)` clause needs its own trait for a larger type than its own, such as
//! `impl Wrap<T>(Show) with(Wrap<Wrap<T>>: Show)`, makes every step of the search ask a new question, so nothing
//! repeats and the search never ends. A search stops where it needs an implementation for generic arguments that
//! contain the arguments it already needs that implementation for. Arguments that only differ in constants contain
//! nothing, so a search also stops where it needs the same implementation more often than the semantic recursion limit.

use std::collections::HashSet;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind,
    SeverityKind,
};
use bray_symbols::{
    GenericArgument, GenericSubstitutionId, ImplementationRequirementKey, ImplementationSymbolId, SemanticReference,
    SemanticValueStore, TypeId,
};

use super::super::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::diagnostics::{labeled_source_diagnostic, symbol_diagnostic_identity};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Whether the facts being evaluated already check the constraints of the implementation that `substitution`
    /// applies, for generic arguments that `substitution` grows from.
    pub(in crate::compilation) fn implementation_search_grows(
        &self,
        substitution: GenericSubstitutionId,
    ) -> Result<bool, FactQueryError> {
        let owner = self.semantic_value_store()?.generic_substitution_data(substitution).owner();

        let earlier = self.state.fact_runtime.active_facts(|fact| match fact {
            CompilationFactKey::GenericConstraintSatisfaction(obligation) if obligation.owner() == owner => {
                Some(obligation.substitution())
            }
            _ => None,
        })?;

        self.grows_from_any(substitution, &earlier)
    }

    /// Whether `substitution` grows from one of the `earlier` substitutions of the same implementation, or the search
    /// already needs that implementation as often as the semantic recursion limit allows.
    pub(super) fn grows_from_any(
        &self,
        substitution: GenericSubstitutionId,
        earlier: &[GenericSubstitutionId],
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let owner = values.generic_substitution_data(substitution).owner();

        let same: Vec<_> = earlier
            .iter()
            .copied()
            .filter(|earlier| values.generic_substitution_data(*earlier).owner() == owner)
            .collect();

        if same.is_empty() {
            return Ok(false);
        }

        Ok(same.len() >= self.semantic_recursion_limit()
            || same.iter().any(|earlier| grows_from(values, *earlier, substitution)))
    }

    /// Reports that showing that `requirement` holds through `implementation` needs that implementation for ever larger
    /// types.
    pub(in crate::compilation) fn growing_implementation_diagnostic(
        &self,
        requirement: ImplementationRequirementKey,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Diagnostic, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let binding_context = self.binding_context(cancellation)?;
        let imported = binding_context.imported_symbols().map_err(binding_query_error)?;
        let checker = self.checker_context(cancellation)?;

        let subject = bray_checker::diagnostic_type(&checker, requirement.subject()).map_err(FactQueryError::from)?;

        let application = self
            .semantic_value_store()?
            .trait_application_data(requirement.trait_application());

        let trait_definition = symbol_diagnostic_identity(symbols, imported, application.definition().into())?;

        let kind = DiagnosticKind::CheckingGrowingImplementationSearch;

        // An implementation from another package has no source here.
        let diagnostic = symbols.declaration_syntax_anchor(implementation.into_any()).map_or_else(
            || Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error),
            |anchor| labeled_source_diagnostic(anchor, kind, DiagnosticLabelKind::GrowingImplementationSearch),
        );

        Ok(diagnostic
            .with_arg(DiagnosticArg::actual_type(subject))
            .with_arg(DiagnosticArg::interface_symbol_identity(trait_definition))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::NeedTraitForSmallerTypes)))
    }
}

/// Whether every generic argument of `later` contains the argument of `earlier` at its place, and one of them is larger.
fn grows_from(values: &SemanticValueStore, earlier: GenericSubstitutionId, later: GenericSubstitutionId) -> bool {
    let earlier = values.generic_substitution_data(earlier).bindings();
    let later = values.generic_substitution_data(later).bindings();

    let pairs = || {
        earlier
            .iter()
            .zip(later)
            .map(|(earlier, later)| (earlier.argument(), later.argument()))
    };

    earlier.len() == later.len()
        && pairs().any(|(earlier, later)| earlier != later)
        && pairs().all(|(earlier, later)| match (earlier, later) {
            (GenericArgument::Type(earlier), GenericArgument::Type(later)) => contains_type(values, later, earlier),
            (earlier, later) => earlier == later,
        })
}

/// Whether `outer` is `inner` or is written with it.
fn contains_type(values: &SemanticValueStore, outer: TypeId, inner: TypeId) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![SemanticReference::Type(outer)];

    while let Some(reference) = pending.pop() {
        if reference == SemanticReference::Type(inner) {
            return true;
        }

        if seen.insert(reference.clone()) {
            values.written_references(reference, |part| pending.push(part));
        }
    }

    false
}
