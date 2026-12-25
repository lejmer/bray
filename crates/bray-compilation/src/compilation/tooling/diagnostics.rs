use bray_diagnostics::DiagnosticBag;
use bray_source::SourceId;

use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

impl Compilation {
    /// Returns source-load, syntax, and declaration diagnostics for one source.
    pub fn diagnostics_for_source(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<DiagnosticBag, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            // The scoped result owns diagnostics independently of the compilation cache.
            let source_diagnostics = self
                .source_diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.primary_span().is_some_and(|span| span.source_id() == source_id))
                .cloned()
                .collect::<DiagnosticBag>();

            let syntax = self.source_unit_syntax(source_id);
            let declarations = self.declaration_chunk(source_id);
            let mut bags = vec![&source_diagnostics];

            if let Some(syntax) = syntax {
                bags.push(syntax.diagnostics());
            }

            if let Some(declarations) = declarations {
                bags.push(declarations.diagnostics());
            }

            Ok(DiagnosticBag::merged_all(bags))
        })
    }

    /// Returns the semantic diagnostics of every bound unit rooted in one source.
    pub fn semantic_diagnostics_for_source(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<DiagnosticBag, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            if !self.admits_semantic_analysis() {
                return Ok(DiagnosticBag::new());
            }

            // The definitions of other sources can wait until something asks for them.
            let declarations = self.product_source_graph()?.declarations().source_declarations(source_id);

            self.evaluate_definitions_in_order(declarations, cancellation)?;

            let units = self.bound_units_for_source(source_id, cancellation, priority)?;

            let diagnostics = self.check_each(&units, cancellation, |unit| {
                // Each check owns the shared identity of its unit.
                self.semantic_unit_diagnostics_with_cancellation(unit.value().key().clone(), cancellation)
            })?;

            let diagnostics = DiagnosticBag::merged_all(&diagnostics);

            let is_complete = self
                .source_unit_syntax(source_id)
                .is_some_and(|syntax| !syntax.diagnostics().has_errors());

            // A name that isn't found can be the missing use of a variable.
            if !is_complete || diagnostics.has_errors() {
                return Ok(diagnostics);
            }

            Ok(diagnostics.merged(&self.unread_variable_diagnostics(source_id, cancellation)?))
        })
    }

    /// Returns diagnostics for a complete package check.
    pub fn diagnostics_for_package(
        &self,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<DiagnosticBag, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            // The returned bag remains owned after the package query cache is released.
            let diagnostics = self.check_diagnostics_with_cancellation(cancellation)?.clone();

            Ok(diagnostics)
        })
    }
}
