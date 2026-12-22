use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    ConstantTermData, ConstantValueKind, GenericArgument, GenericConstraintObligationKey,
    GenericConstraintSatisfactionQuery, GenericDeclarationTemplateQuery, ProofOutcome, SymbolQueryRequest,
};

use super::super::Compilation;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Returns whether every static constraint holds for one generic declaration instance.
    pub fn generic_constraint_satisfaction(
        &self,
        key: GenericConstraintObligationKey,
    ) -> Result<
        Arc<DiagnosticResult<<GenericConstraintSatisfactionQuery as bray_symbols::SemanticQueryContract>::Value>>,
        FactQueryError,
    > {
        self.generic_constraint_satisfaction_with_cancellation(key, &self.state.cancellation)
    }

    pub(in crate::compilation) fn generic_constraint_satisfaction_with_cancellation(
        &self,
        key: GenericConstraintObligationKey,
        cancellation: &CancellationToken,
    ) -> Result<
        Arc<DiagnosticResult<<GenericConstraintSatisfactionQuery as bray_symbols::SemanticQueryContract>::Value>>,
        FactQueryError,
    > {
        let key = self.valued_constraint_obligation(key, cancellation)?;
        let cell = self.state.generic_constraint_satisfaction.cell(key)?;

        let result = cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::GenericConstraintSatisfaction(key),
            cancellation,
            || self.compute_generic_constraint_satisfaction(key, cancellation).map(Arc::new),
        )?;

        Ok(Arc::clone(result))
    }

    /// Decides the constraint at `ordinal` of an obligation's declaration.
    pub(in crate::compilation) fn one_generic_constraint_satisfaction(
        &self,
        key: GenericConstraintObligationKey,
        ordinal: bray_symbols::SymbolOrdinal,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let key = self.valued_constraint_obligation(key, cancellation)?;

        let template = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(key.owner()))
            .map_err(super::super::binder::binding_query_error)?;

        // A constraint that only follows from the written ones has no template to evaluate.
        let Some(constraint) = template
            .value()
            .constraints()
            .iter()
            .find(|constraint| constraint.ordinal() == ordinal)
        else {
            return Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Unknown));
        };

        self.evaluate_constraint(key.owner(), constraint, key.substitution(), cancellation)
    }

    /// Gives the constant arguments of an obligation their values, which decide its constraints.
    fn valued_constraint_obligation(
        &self,
        key: GenericConstraintObligationKey,
        cancellation: &CancellationToken,
    ) -> Result<GenericConstraintObligationKey, FactQueryError> {
        let values = self.semantic_value_store()?;

        let has_unevaluated_constant =
            values
                .generic_substitution_data(key.substitution())
                .bindings()
                .iter()
                .any(|binding| {
                    matches!(binding.argument(), GenericArgument::Constant(term)
                    if !matches!(values.constant_term_data(term), ConstantTermData::Value(_))
                        && values.constant_term_is_closed(term))
                });

        if !has_unevaluated_constant {
            return Ok(key);
        }

        // An argument without a value has its own error where it is written.
        let substitution = bray_checker::TypeNormalizer::new(&self.checker_context(cancellation)?, None)
            .normalize_substitution(key.substitution())
            .map_err(FactQueryError::from)?;

        Ok(GenericConstraintObligationKey::new(key.owner(), substitution))
    }

    fn compute_generic_constraint_satisfaction(
        &self,
        key: GenericConstraintObligationKey,
        cancellation: &CancellationToken,
    ) -> Result<
        DiagnosticResult<<GenericConstraintSatisfactionQuery as bray_symbols::SemanticQueryContract>::Value>,
        FactQueryError,
    > {
        let values = self.semantic_value_store()?;

        let substitution = values.generic_substitution_data(key.substitution());

        if substitution.owner() != key.owner() {
            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(CompilationFactKey::GenericConstraintSatisfaction(key)),
                SemanticQueryViolation::Unsupported(SemanticDataKind::GenericSubstitution),
            )
            .into());
        }

        let has_error = |term| match values.constant_term_data(term) {
            ConstantTermData::Value(value) => {
                matches!(values.constant_value_data(*value).kind(), ConstantValueKind::Error)
            }
            _ => false,
        };

        // The expression that has no value is reported where it is written.
        if substitution
            .bindings()
            .iter()
            .any(|binding| matches!(binding.argument(), GenericArgument::Constant(term) if has_error(term)))
        {
            return Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Recovered));
        }

        let binding_context = self.binding_context(cancellation)?;

        let template = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(key.owner()))
            .map_err(super::super::binder::binding_query_error)?;

        let mut outcome = ProofOutcome::Proven;
        let mut diagnostics = template.diagnostics().clone();

        for constraint in template.value().constraints() {
            cancellation.check()?;

            let result = self.evaluate_constraint(key.owner(), constraint, key.substitution(), cancellation)?;

            diagnostics = diagnostics.merged(result.diagnostics());
            outcome = outcome.and(*result.value());

            if outcome == ProofOutcome::Disproven {
                break;
            }
        }

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }
}
