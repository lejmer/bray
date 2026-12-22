//! Whether the cursors of `Iterable` implementations give the elements that the implementations declare.

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::TypeNormalizer;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    CheckedConstraint, CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, ImplementationInstanceData,
    ImplementationRequirementKey, ImplementationSelection, SymbolKey, SymbolQueryRequest, TraitSymbolId, TypeData,
};

use super::super::binder::{binding_query_error, visible_generic_parameters};
use super::super::checker::CompilationCheckerContext;
use super::super::iteration::cursor_guarantee;
use super::super::substitution::identity_substitution;
use super::super::{Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use super::ImplementationHeader;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the errors for the implementations of `Iterable` in this package whose cursors don't implement `Iterator`
    /// for the same elements.
    pub(in crate::compilation) fn iterable_cursor_errors(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let iterable = self.iteration_protocol()?.iterable_trait();
        let mut errors = DiagnosticBag::new();

        for (header, span) in self.declared_implementations(iterable, cancellation)? {
            if let Some(error) = self.iterable_cursor_error(&header, span, errors.len(), cancellation)? {
                errors.add(error);
            }
        }

        Ok(errors)
    }

    fn iterable_cursor_error(
        &self,
        header: &ImplementationHeader,
        span: SourceSpan,
        index: usize,
        cancellation: &CancellationToken,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = context.semantic_values();

        let guarantee = cursor_guarantee(&context, header.subject(), header.trait_application())?
            .expect("the implementation provides `Iterable`");

        let constraints = self.implementation_constraints(header, cancellation)?;
        let symbol = header.implementation().into_any();
        let owner = GenericOwnerId::try_new(symbol).expect("an implementation can have generic parameters");
        let parameters = visible_generic_parameters(context.symbols(), symbol);

        let implementation = values.intern_implementation_instance(ImplementationInstanceData::new(
            header.implementation(),
            identity_substitution(values, owner, &parameters)?,
        ))?;

        let checker = CompilationCheckerContext::new(context)
            .with_implementation_witnesses([implementation])
            .with_type_constraints(&constraints);

        let mut normalizer = TypeNormalizer::new(&checker, None);

        let (cursor, iterator) = guarantee.iterator;

        let cursor = normalizer.normalize_type(cursor)?;

        // A missing or invalid `Cursor` has an error of its own.
        if matches!(values.type_data(cursor), TypeData::Error) || cursor == guarantee.iterator.0 {
            return Ok(None);
        }

        let evidence = constraints
            .iter()
            .map(|constraint| Ok(normalizer.normalize_constraint(*constraint)?.kind()))
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        let selection = self.implementation_selection_with_constraint_evidence(
            ImplementationRequirementKey::new(cursor, iterator),
            &evidence,
            cancellation,
        )?;

        let witness = match selection.value() {
            ImplementationSelection::Selected(witness) => Some(*witness),
            _ => None,
        };

        let is_iterator = witness.is_some()
            || evidence.contains(&CheckedConstraintKind::TraitSatisfaction { subject: cursor, application: iterator });

        let error = |kind, label| {
            Diagnostic::new(DiagnosticId::from_index(index), kind, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(label, span))
        };

        if !is_iterator {
            let cursor = bray_checker::diagnostic_type(&checker, cursor)?;

            return Ok(Some(
                error(
                    DiagnosticKind::CheckingIterableCursorNotIterator,
                    DiagnosticLabelKind::IterableCursorNotIterator,
                )
                .with_arg(DiagnosticArg::actual_type(cursor)),
            ));
        }

        let checker = CompilationCheckerContext::new(context)
            .with_implementation_witnesses([implementation].into_iter().chain(witness))
            .with_type_constraints(&constraints);

        let mut normalizer = TypeNormalizer::new(&checker, None);
        let given = normalizer.normalize_type(guarantee.elements.0)?;
        let declared = normalizer.normalize_type(guarantee.elements.1)?;

        if given == declared
            || [given, declared]
                .iter()
                .any(|ty| matches!(values.type_data(*ty), TypeData::Error))
        {
            return Ok(None);
        }

        let given = bray_checker::diagnostic_type(&checker, given)?;
        let declared = bray_checker::diagnostic_type(&checker, declared)?;

        Ok(Some(
            error(
                DiagnosticKind::CheckingIterableElementMismatch,
                DiagnosticLabelKind::IterableElementMismatch,
            )
            .with_arg(DiagnosticArg::expected_type(declared))
            .with_arg(DiagnosticArg::actual_type(given)),
        ))
    }

    /// Returns the implementations of a trait in this package, with their places in the source. The built-in
    /// implementations and those of other packages are checked where they are declared.
    pub(in crate::compilation) fn declared_implementations(
        &self,
        definition: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(ImplementationHeader, SourceSpan)>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let headers = self.implementation_header_index(cancellation)?;
        let mut declared = Vec::new();

        for header in headers.value().headers() {
            if values.trait_application_data(header.trait_application()).definition() == definition
                && let Some(span) = self.implementation_span(header)?
            {
                declared.push((header.clone(), span));
            }
        }

        Ok(declared)
    }

    /// Returns the constraints of an implementation.
    pub(in crate::compilation) fn implementation_constraints(
        &self,
        header: &ImplementationHeader,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CheckedConstraint>, FactQueryError> {
        let owner = GenericOwnerId::try_new(header.implementation().into_any())
            .expect("an implementation can have generic constraints");

        let constraints = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        Ok(constraints.value().constraints().to_vec())
    }

    fn implementation_span(&self, header: &ImplementationHeader) -> Result<Option<SourceSpan>, FactQueryError> {
        let Some(declaration) = self
            .symbol_graph()?
            .symbol_key(header.implementation().into_any())
            .and_then(SymbolKey::source_declaration_id)
        else {
            return Ok(None);
        };

        let source_graph = self.product_source_graph()?;

        let record = source_graph.declarations().declaration(declaration).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(header.implementation().into_any()),
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
            )
        })?;

        let anchor = record.syntax_anchor();

        Ok(Some(SourceSpan::new(anchor.source_id(), anchor.range())))
    }
}
