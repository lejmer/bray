use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, GenericSubstitutionId,
    ImplementationRequirementKey, ImplementationSymbolId, SymbolQueryRequest,
};

use super::super::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::generic_constraint::implementation_header_constraints;
use crate::compilation::trait_refinement::applied_refined_trait_application;
use crate::fact::{CancellationToken, FactQueryError};

/// An implementation that a constraint of a declaration needs.
#[derive(Clone, Copy)]
pub(in crate::compilation) struct ConstraintRequirement {
    /// The position of the constraint among the trait constraints of the declaration.
    pub(in crate::compilation) position: u32,
    /// What the constraint asks for, in terms of the declaration's own generic parameters.
    pub(in crate::compilation) constraint: ImplementationRequirementKey,
    /// The same for some generic arguments.
    pub(in crate::compilation) required: ImplementationRequirementKey,
}

impl Compilation {
    /// Returns the implementations that the constraints of a declaration need for some generic arguments, each with what
    /// the constraint itself asks for. An implementation also needs those of the types in its header, because its
    /// members can rely on them.
    pub(in crate::compilation) fn constraint_requirements(
        &self,
        owner: GenericOwnerId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<ConstraintRequirement>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let constraints = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let header = match ImplementationSymbolId::try_from_any(owner.symbol()) {
            Some(implementation) => implementation_header_constraints(&binding_context, implementation)?,
            None => Vec::new(),
        };

        let mut asked = Vec::new();

        for constraint in constraints
            .value()
            .constraints()
            .iter()
            .map(|constraint| constraint.kind())
            .chain(header)
        {
            let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint else {
                continue;
            };

            if asked.contains(&(subject, application)) {
                continue;
            }

            // Nothing implements a trait refinement. The declaration also has a constraint on the application that it
            // refines, which asks for the implementation.
            if applied_refined_trait_application(&binding_context, application)
                .map_err(binding_query_error)?
                .is_none()
            {
                asked.push((subject, application));
            }
        }

        let context = CompilationCheckerContext::new(binding_context);
        let mut requirements = Vec::new();
        let mut positions = 0..;

        // The constraint of a built-in implementation for tuples asks one requirement of each element.
        for substitution in self.element_substitutions(owner.symbol(), substitution)? {
            for (subject, application) in asked.iter().copied() {
                let constraint = ImplementationRequirementKey::new(subject, application);

                let position = positions
                    .next()
                    .expect("a declaration has fewer constraints than `u32` can count");

                let subject = values
                    .substitute_type(subject, substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let application = values
                    .substitute_trait_application(application, substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let definition = values.trait_application_data(application).definition();

                if bray_checker::is_built_in_conversion(&context, subject, application)?
                    || self.is_copyable_trait(definition)?
                {
                    continue;
                }

                requirements.push(ConstraintRequirement {
                    position,
                    constraint,
                    required: ImplementationRequirementKey::new(subject, application),
                });
            }
        }

        Ok(DiagnosticResult::new(requirements, constraints.diagnostics().clone()))
    }
}
