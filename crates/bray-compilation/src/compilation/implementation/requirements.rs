use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, GenericSubstitutionId,
    ImplementationRequirementKey, SymbolQueryRequest,
};

use super::super::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the implementations that the constraints of a declaration need for some generic arguments.
    pub(in crate::compilation) fn constraint_requirements(
        &self,
        owner: GenericOwnerId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<ImplementationRequirementKey>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let constraints = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let context = CompilationCheckerContext::new(binding_context);
        let mut requirements = Vec::new();

        // The constraint of a built-in implementation for tuples asks one requirement of each pair of elements.
        for substitution in self.element_substitutions(owner.symbol(), substitution)? {
            for constraint in constraints.value().constraints() {
                let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
                    continue;
                };

                let subject = values
                    .substitute_type(subject, substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let application = values
                    .substitute_trait_application(application, substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let definition = values.trait_application_data(application).definition();

                if bray_checker::is_built_in_conversion(&context, subject, application)
                    || self.is_copyable_trait(definition)?
                {
                    continue;
                }

                requirements.push(ImplementationRequirementKey::new(subject, application));
            }
        }

        Ok(DiagnosticResult::new(requirements, constraints.diagnostics().clone()))
    }
}
