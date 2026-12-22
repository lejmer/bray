//! References to a trait's predicate on a type, such as `T(Limit).fits`.

use bray_binder::{BindingQueryContext, bind_trait_predicate_template};
use bray_bound_tree::{MemberTarget, SelectedOperation};
use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_symbols::{ImplementationRequirementKey, SymbolName, TraitPredicateMemberSymbolId};

use super::super::constraint::{constraint_evidence, unit_generic_constraints};
use super::super::model::{OperationSite, SemanticResolution};
use super::callable::member_call_generic_arguments;
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, type_scope};
use crate::fact::FactQueryError;

impl Compilation {
    /// Selects a trait's predicate on a type. The reference keeps its name: which predicate it stands for follows from
    /// the type, also where a generic argument decides it later.
    pub(super) fn resolve_trait_predicate_operation(
        &self,
        site: &OperationSite<'_, '_>,
        requirement: ImplementationRequirementKey,
        predicate: TraitPredicateMemberSymbolId,
        name: &SymbolName,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let definition = context
            .semantic_values()
            .trait_application_data(requirement.trait_application())
            .definition();

        if !bray_binder::check_member_access(
            context,
            unit.view(),
            expression.into(),
            definition.into(),
            predicate.into(),
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

        let constraints = unit_generic_constraints(context, unit.key(), diagnostics)?;

        // Inside the trait its own `Self` implements it.
        let is_own = requirement == crate::compilation::trait_predicate::own_requirement(context, definition)?;

        if !is_own && !super::is_constrained(&constraints, requirement) {
            let evidence = constraint_evidence(&constraints);

            let selection =
                self.implementation_selection_with_constraint_evidence(requirement, &evidence, context.cancellation())?;

            *diagnostics = diagnostics.merged(selection.diagnostics());

            if !matches!(selection.value(), bray_symbols::ImplementationSelection::Selected(_)) {
                if !diagnostics.has_errors() {
                    diagnostics.add(super::super::query::member_selection_diagnostic(
                        unit,
                        expression,
                        name,
                        DiagnosticKind::CheckingNoApplicableCandidate,
                    ));
                }

                return Ok(None);
            }
        }

        let owner = context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .expect("a bound unit belongs to a declaration");

        let arguments = member_call_generic_arguments(self, unit, expression)?;
        let scope = type_scope(context, owner).map_err(binding_query_error)?;

        let template = bind_trait_predicate_template(context, predicate, requirement, &arguments, &scope)
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(template.diagnostics());

        // The operation shares the immutable parts of the template.
        Ok(template.value().clone().map(|template| {
            SemanticResolution::new(
                expression,
                None,
                [],
                Some(SelectedOperation::Member(MemberTarget::predicate(template))),
            )
        }))
    }
}
