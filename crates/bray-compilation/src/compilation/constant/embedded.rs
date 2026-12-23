use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_checker::{
    CheckedConstantTerms, EvaluatedConstantCall, TemplateSource, evaluate_constant_expression_template,
    evaluate_constant_term,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    ConstantExpressionExpectedType, ConstantExpressionOccurrence, ConstantExpressionOccurrenceKey, ConstantTermData,
    ConstantTermId, TypeData, TypeExpressionTemplate,
};

use super::super::Compilation;
use super::super::checker::checker_result;

use super::CompilationConstantTemplateResolver;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{
    CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult, SynchronizationComponent,
};

/// Reports a constant expression whose type or value needs the type that it stands in.
fn cyclic_constant_diagnostics(occurrence: ConstantExpressionOccurrence) -> DiagnosticBag {
    let syntax = occurrence.key().syntax();
    let mut diagnostics = DiagnosticBag::new();

    diagnostics.add(bray_checker::constant_cycle_diagnostic(SourceSpan::new(
        syntax.source_id(),
        syntax.range(),
    )));

    diagnostics
}

impl Compilation {
    pub(in crate::compilation) fn embedded_constant_key(
        &self,
        occurrence: ConstantExpressionOccurrence,
    ) -> Result<BoundUnitKey, FactQueryError> {
        let mut expectations = self
            .state
            .embedded_constant_expectations
            .lock()
            .unwrap_or_else(|_| embedded_constant_expectations_poisoned());

        match expectations.entry(occurrence.key()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(occurrence.expected_type());
            }
            std::collections::btree_map::Entry::Occupied(entry) if *entry.get() != occurrence.expected_type() => {
                let syntax = occurrence.key().syntax();

                return Err(SemanticQueryFailure::located_contract(
                    SemanticQueryContext::Symbol(occurrence.key().owner()),
                    SemanticQueryViolation::ConstantExpectationMismatch {
                        expected: *entry.get(),
                        actual: occurrence.expected_type(),
                    },
                    SourceSpan::new(syntax.source_id(), syntax.range()),
                )
                .into());
            }
            std::collections::btree_map::Entry::Occupied(_) => {}
        }

        drop(expectations);

        let owner = self.symbol_graph()?.symbol_key(occurrence.key().owner()).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(occurrence.key().owner()),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        let syntax = occurrence.key().syntax();

        let source = self.syntax_source(syntax.source_id()).ok_or_else(|| {
            SemanticQueryFailure::located_contract(
                SemanticQueryContext::Symbol(occurrence.key().owner()),
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
                SourceSpan::new(syntax.source_id(), syntax.range()),
            )
        })?;

        // Stable symbol keys are Arc-backed identities retained by the bound unit key.
        BoundUnitKey::embedded_constant(owner.clone(), BoundSourceAnchor::new(syntax, source.version())).ok_or_else(
            || {
                SemanticQueryFailure::located_contract(
                    SemanticQueryContext::Symbol(occurrence.key().owner()),
                    SemanticQueryViolation::Missing(SemanticDataKind::BoundUnit),
                    SourceSpan::new(syntax.source_id(), syntax.range()),
                )
                .into()
            },
        )
    }

    pub(in crate::compilation) fn embedded_constant_expected_type(
        &self,
        occurrence: ConstantExpressionOccurrenceKey,
    ) -> Result<ConstantExpressionExpectedType, FactQueryError> {
        self.state
            .embedded_constant_expectations
            .lock()
            .unwrap_or_else(|_| embedded_constant_expectations_poisoned())
            .get(&occurrence)
            .copied()
            .ok_or_else(|| {
                SemanticQueryFailure::located_contract(
                    SemanticQueryContext::Symbol(occurrence.owner()),
                    SemanticQueryViolation::Missing(SemanticDataKind::Type),
                    SourceSpan::new(occurrence.syntax().source_id(), occurrence.syntax().range()),
                )
                .into()
            })
    }

    /// Returns the checked symbolic term for one source constant expression embedded in a type.
    pub fn embedded_constant_term(
        &self,
        occurrence: ConstantExpressionOccurrence,
    ) -> Result<Arc<DiagnosticResult<ConstantTermId>>, FactQueryError> {
        self.embedded_constant_term_with_cancellation(occurrence, &self.state.cancellation)
    }

    pub(in crate::compilation) fn embedded_constant_term_with_cancellation(
        &self,
        occurrence: ConstantExpressionOccurrence,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<ConstantTermId>>, FactQueryError> {
        let key = self.embedded_constant_key(occurrence)?;

        match self.embedded_unit_term(key, cancellation) {
            Ok(term) => Ok(Arc::new(term)),
            Err(FactQueryError::Cycle(_)) => self
                .failed_embedded_constant(occurrence, cyclic_constant_diagnostics(occurrence))
                .map(Arc::new),
            Err(error) => Err(error),
        }
    }

    /// Returns the term of a constant expression in a type or a block. The value stands in for a term that can't express
    /// it.
    pub(in crate::compilation) fn embedded_unit_term(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ConstantTermId>, FactQueryError> {
        // Published query keys share the Arc-backed unit identity.
        let published = self.symbolic_constant_term_with_cancellation(key.clone(), cancellation)?;

        if let Some(term) = *published.result().value() {
            return Ok(DiagnosticResult::new(term, published.result().diagnostics().clone()));
        }

        let evaluated = self.embedded_constant_evaluation(key, cancellation)?;

        let term = self
            .semantic_value_store()?
            .intern_constant_term(ConstantTermData::Value(evaluated.result().value().value()))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(DiagnosticResult::new(term, evaluated.result().diagnostics().clone()))
    }

    /// Returns the result of a constant expression that has no value. Its term is an error value, so that nothing that
    /// uses the type around it evaluates the expression again.
    fn failed_embedded_constant(
        &self,
        occurrence: ConstantExpressionOccurrence,
        diagnostics: DiagnosticBag,
    ) -> Result<DiagnosticResult<ConstantTermId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let ty = match occurrence.expected_type() {
            ConstantExpressionExpectedType::Resolved(ty) => ty,
            ConstantExpressionExpectedType::GenericParameter(_) => values
                .intern_type(TypeData::Error)
                .map_err(FactQueryError::SemanticValueStore)?,
        };

        let term = values
            .intern_constant_term(ConstantTermData::Value(self.error_constant(ty)?.value()))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(DiagnosticResult::new(term, diagnostics))
    }

    /// Returns the checked term of a constant expression in a written type, with the errors of evaluating it.
    pub(in crate::compilation) fn valued_embedded_constant_term(
        &self,
        occurrence: ConstantExpressionOccurrence,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ConstantTermId>, FactQueryError> {
        let term = self.embedded_constant_term_with_cancellation(occurrence, cancellation)?;

        let key = self.embedded_constant_key(occurrence)?;

        let diagnostics = match self.embedded_constant_value_diagnostics(key, cancellation) {
            Ok(diagnostics) => diagnostics,
            // The term exists, so the cycle runs through the value.
            Err(FactQueryError::Cycle(_)) => term.diagnostics().merged(&cyclic_constant_diagnostics(occurrence)),
            Err(error) => return Err(error),
        };

        if diagnostics.has_errors() {
            return self.failed_embedded_constant(occurrence, diagnostics);
        }

        Ok(DiagnosticResult::new(*term.value(), diagnostics))
    }

    /// Returns the value of one constant expression that depends on no generic parameter.
    pub(in crate::compilation) fn embedded_constant_evaluation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<EvaluatedConstantCall>>, FactQueryError> {
        // Independently cached results retain the same Arc-backed unit identity.
        self.unit_query(
            &self.state.embedded_constant_values,
            CompilationFactKey::EmbeddedConstantValue(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| Ok((self.evaluate_embedded_constant(&key, cancellation)?, Box::new([]))),
        )
    }

    fn evaluate_embedded_constant(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<EvaluatedConstantCall>, FactQueryError> {
        let term = self.symbolic_constant_term_with_cancellation(key.clone(), cancellation)?;
        let ty = self.initializer_type(key, cancellation)?;

        if term.result().diagnostics().has_errors() {
            return Ok(DiagnosticResult::new(
                self.error_constant(ty)?,
                term.result().diagnostics().clone(),
            ));
        }

        let context = self.checker_context_for(key, cancellation)?;
        let resolver = CompilationConstantTemplateResolver::new(self, cancellation);
        let syntax = key.source().syntax();

        let span = SourceSpan::new(syntax.source_id(), syntax.range());

        let mut evaluated = match *term.result().value() {
            Some(term) => checker_result(evaluate_constant_term(&context, term, ty, &resolver, Some(span)))?,
            None => DiagnosticResult::without_diagnostics(None),
        };

        // A term doesn't know which code it comes from, so the template also finds the code that fails.
        if evaluated.value().is_none() {
            let template = self.constant_body_template(key.clone(), cancellation)?;
            let diagnostics = template.result().diagnostics();

            evaluated = match template.result().value() {
                Some(built) => {
                    let (value, evaluated) = checker_result(evaluate_constant_expression_template(
                        &context,
                        &built.template,
                        ty,
                        &resolver,
                        TemplateSource::new(span, &built.sources),
                    ))?
                    .into_parts();

                    DiagnosticResult::new(value, diagnostics.merged(&evaluated))
                }
                None => DiagnosticResult::new(None, diagnostics.clone()),
            };
        }

        let (value, diagnostics) = evaluated.into_parts();

        let diagnostics = self.evaluation_errors(key, diagnostics, cancellation)?;

        let value = match value {
            Some(value) => value,
            None => self.error_constant(ty)?,
        };

        Ok(DiagnosticResult::new(value, term.result().diagnostics().merged(&diagnostics)))
    }

    /// Returns the errors of evaluating a constant expression, or none while it depends on a generic parameter.
    pub(in crate::compilation) fn embedded_constant_value_diagnostics(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let term = self.embedded_unit_term(key.clone(), cancellation)?;
        let values = self.semantic_value_store()?;

        if !term.diagnostics().has_errors()
            && !values.constant_term_is_closed(*term.value())
            && matches!(values.constant_term_data(*term.value()), ConstantTermData::Code(_))
        {
            // The code runs once the generic arguments are known, but its own errors don't depend on them.
            let template = self.constant_body_template(key, cancellation)?;

            return Ok(term.diagnostics().merged(template.result().diagnostics()));
        }

        if term.diagnostics().has_errors()
            || matches!(
                values.constant_term_data(*term.value()),
                ConstantTermData::IntegerLiteral { .. }
            )
            || !values.constant_term_is_closed(*term.value())
        {
            return Ok(term.diagnostics().clone());
        }

        Ok(self
            .embedded_constant_evaluation(key, cancellation)?
            .result()
            .diagnostics()
            .clone())
    }

    /// Reports the constant expressions in written types that have no value.
    pub(in crate::compilation) fn report_constant_values(
        &self,
        occurrences: impl IntoIterator<Item = ConstantExpressionOccurrence>,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        for occurrence in occurrences.into_iter().collect::<BTreeSet<_>>() {
            let term = self.valued_embedded_constant_term(occurrence, cancellation)?;

            diagnostics.extend(term.diagnostics().iter().cloned());
        }

        Ok(())
    }

    /// Returns checked symbolic terms for all constants embedded in one type template.
    pub fn checked_constant_terms(
        &self,
        template: &TypeExpressionTemplate,
    ) -> Result<DiagnosticResult<CheckedConstantTerms>, FactQueryError> {
        self.checked_constant_terms_for_templates_with_cancellation([template], &self.state.cancellation)
    }

    pub(in crate::compilation) fn checked_constant_terms_for_templates_with_cancellation<'template>(
        &self,
        templates: impl IntoIterator<Item = &'template TypeExpressionTemplate>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<CheckedConstantTerms>, FactQueryError> {
        self.checked_constant_terms_for_occurrences(
            templates.into_iter().flat_map(TypeExpressionTemplate::constant_expressions),
            cancellation,
        )
    }

    pub(in crate::compilation) fn checked_constant_terms_for_occurrences(
        &self,
        occurrences: impl IntoIterator<Item = ConstantExpressionOccurrence>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<CheckedConstantTerms>, FactQueryError> {
        let mut terms = BTreeMap::new();
        let mut diagnostics = DiagnosticBag::new();

        for occurrence in occurrences {
            let result = self.embedded_constant_term_with_cancellation(occurrence, cancellation)?;

            diagnostics.extend(result.diagnostics().iter().cloned());
            terms.insert(occurrence.key(), *result.value());
        }

        let checked = CheckedConstantTerms::try_from_terms(terms)
            .unwrap_or_else(|cause| panic!("semantic CheckedConstantTerms construction failed: cause={:?}", cause));

        Ok(DiagnosticResult::new(checked, diagnostics))
    }
}

fn embedded_constant_expectations_poisoned() -> ! {
    panic!(
        "query runtime SynchronizationPoisoned contract failed: component={:?}",
        SynchronizationComponent::EmbeddedConstantExpectations
    )
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use bray_declarations::SyntaxAnchor;
    use bray_parser::parse_source_unit;
    use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion};
    use bray_symbols::{
        AnySymbolId, ConstantExpressionExpectedType, ConstantExpressionOccurrence, ConstantExpressionOccurrenceKey,
        ConstantSymbolId, GenericConstParameterSymbolId, SymbolId,
    };
    use bray_syntax::LiteralExpressionSyntax;

    use super::Compilation;
    use crate::fact::{CancellationToken, FactQueryError};
    use crate::request::CompilationRequest;
    use crate::test_support::package_identity;

    #[test]
    fn poisoned_embedded_constant_expectation_write_reports_runtime_component() {
        let compilation = compilation();
        let occurrence = occurrence();

        poison_embedded_constant_expectations(&compilation);

        let panic =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compilation.embedded_constant_key(occurrence)))
                .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("EmbeddedConstantExpectations"));
    }

    #[test]
    fn poisoned_embedded_constant_expectation_read_stays_distinct_from_cancellation() {
        let compilation = compilation();
        let occurrence = occurrence();

        poison_embedded_constant_expectations(&compilation);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            compilation.embedded_constant_expected_type(occurrence.key())
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("EmbeddedConstantExpectations"));

        let cancellation = CancellationToken::new();

        cancellation.cancel();
        assert_eq!(cancellation.check(), Err(FactQueryError::Cancelled));
    }

    #[test]
    fn conflicting_embedded_constant_expectations_retain_both_types_and_source() {
        let compilation = compilation();
        let expected = occurrence();

        let actual = ConstantExpressionOccurrence::new(
            expected.key(),
            ConstantExpressionExpectedType::GenericParameter(GenericConstParameterSymbolId::from_symbol_id(
                SymbolId::new(3),
            )),
        );

        compilation
            .state
            .embedded_constant_expectations
            .lock()
            .expect("fixture mutex must not be poisoned")
            .insert(expected.key(), expected.expected_type());

        let panic =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compilation.embedded_constant_key(actual)))
                .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("ConstantExpectationMismatch"));
        assert!(message.contains("expected"));
        assert!(message.contains("actual"));
        assert!(message.contains("SourceSpan"));
    }

    fn compilation() -> Compilation {
        match Compilation::load(CompilationRequest::new(package_identity(), Vec::new())) {
            Ok(compilation) => compilation,
            Err(error) => panic!("test compilation must load: {error:?}"),
        }
    }

    fn occurrence() -> ConstantExpressionOccurrence {
        let source = SourceSnapshot::new(
            SourceId::new(0),
            SourceIdentity::new(0),
            SourceOrigin::virtual_source("embedded-constant-poison-test"),
            SourceVersion::new(1),
            "module example;\nconst value: u8 = 4;\n",
        );

        let source = match source {
            Ok(source) => source,
            Err(error) => panic!("test source must fit: {error:?}"),
        };

        let parsed = parse_source_unit(&source);

        let literals = bray_testing::syntax_descendants::<LiteralExpressionSyntax>(parsed.source_unit());

        let [literal] = literals.as_slice() else {
            panic!("test source must contain one literal");
        };

        ConstantExpressionOccurrence::new(
            ConstantExpressionOccurrenceKey::new(
                AnySymbolId::from(ConstantSymbolId::from_symbol_id(SymbolId::new(1))),
                SyntaxAnchor::from_node(literal),
            ),
            ConstantExpressionExpectedType::GenericParameter(GenericConstParameterSymbolId::from_symbol_id(
                SymbolId::new(2),
            )),
        )
    }

    fn poison_embedded_constant_expectations(compilation: &Compilation) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _expectations = compilation
                .state
                .embedded_constant_expectations
                .lock()
                .unwrap_or_else(|_| panic!("expectation state must begin available"));

            panic!("poison embedded constant expectations");
        }));
    }
}
