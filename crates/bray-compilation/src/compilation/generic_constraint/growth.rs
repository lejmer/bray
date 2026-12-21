//! Searches for an implementation that need the same implementation again for ever larger types.
//!
//! An implementation whose `with(...)` clause needs its own trait for a larger type than its own, such as
//! `impl Wrap<T>(Show) with(Wrap<Wrap<T>>: Show)`, makes every step of the search ask a new question, so nothing
//! repeats and the search never ends. A search stops where it needs an implementation for generic arguments that
//! contain the arguments it already needs that implementation for. Arguments that only differ in constants contain
//! nothing, so a search also stops where it needs the same implementation many times without reaching a smaller type.

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind,
    SeverityKind,
};
use bray_symbols::{GenericSubstitutionId, ImplementationRequirementKey, ImplementationSymbolId};

use super::super::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::diagnostics::{labeled_source_diagnostic, symbol_diagnostic_identity};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

/// How often a search may need the same implementation without reaching a smaller type.
const ENDLESS_REPETITIONS: usize = 256;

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
    /// needs that implementation again and again without reaching a smaller type.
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

        if same.iter().any(|earlier| values.grows_from(*earlier, substitution)) {
            return Ok(true);
        }

        Ok(same.len() >= ENDLESS_REPETITIONS
            && same
                .iter()
                .filter(|earlier| !values.grows_from(substitution, **earlier))
                .count()
                >= ENDLESS_REPETITIONS)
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
