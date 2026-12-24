use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpressionId, BoundUnit};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{SymbolName, TraitApplicationId, TypeData, TypeId};

use super::constraint::{constraint_evidence, unit_generic_constraints};
use super::model::OperationSite;
use super::trait_view::expression_span;
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::ConstraintEvidence;
use crate::compilation::implementation::NeededTrait;
use crate::compilation::trait_refinement::applied_refined_trait_application;
use crate::fact::FactQueryError;

impl Compilation {
    /// Says why none of the types a value can be used as implements a trait. When a dependency has an implementation, the
    /// error names it. Otherwise the error is about the first type.
    pub(super) fn missing_implementation_diagnostic(
        &self,
        site: &OperationSite<'_, '_>,
        subjects: &[TypeId],
        application: TraitApplicationId,
    ) -> Result<Diagnostic, FactQueryError> {
        let context = site.binding_context;

        // Nothing implements a refinement, only the trait that it refines.
        let implemented = applied_refined_trait_application(context, application)
            .map_err(binding_query_error)?
            .unwrap_or(application);

        let needed = NeededTrait::Application(implemented);

        if let Some(unimported) = self.unimported_implementation_diagnostic(site, subjects, needed)? {
            return Ok(unimported);
        }

        let subject = *subjects.first().expect("a use of a trait has a type");

        let diagnostic = self.unusable_view_diagnostic(
            site,
            subject,
            application,
            DiagnosticKind::CheckingMissingViewImplementation,
        )?;

        Ok(diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ImplementTraitOfView)))
    }

    /// Says that a type implements the trait that `refinement` refines, but doesn't promise what the refinement states.
    pub(super) fn unmet_refinement_diagnostic(
        &self,
        site: &OperationSite<'_, '_>,
        subject: TypeId,
        refinement: TraitApplicationId,
    ) -> Result<Diagnostic, FactQueryError> {
        let diagnostic =
            self.unusable_view_diagnostic(site, subject, refinement, DiagnosticKind::CheckingUnmetViewRefinement)?;

        Ok(diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::MeetTraitRefinement)))
    }

    /// Returns an error of `kind` that names a type and the trait view that its values can't be used as.
    fn unusable_view_diagnostic(
        &self,
        site: &OperationSite<'_, '_>,
        subject: TypeId,
        application: TraitApplicationId,
        kind: DiagnosticKind,
    ) -> Result<Diagnostic, FactQueryError> {
        let context = site.binding_context;
        let checker = self.checker_context(context.cancellation())?;
        let described = |ty| bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from);

        let view = context
            .semantic_values()
            .intern_type(TypeData::TraitView(application))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(missing_implementation(site.unit, site.expression, kind)
            .with_arg(DiagnosticArg::expected_type(described(view)?))
            .with_arg(DiagnosticArg::actual_type(described(subject)?)))
    }

    /// Names an implementation of a dependency that would give a value a member of this name, when there is one.
    pub(super) fn unimported_member_diagnostic(
        &self,
        site: &OperationSite<'_, '_>,
        subjects: &[TypeId],
        name: &SymbolName,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        self.unimported_implementation_diagnostic(site, subjects, NeededTrait::WithMember(name))
    }

    fn unimported_implementation_diagnostic(
        &self,
        site: &OperationSite<'_, '_>,
        subjects: &[TypeId],
        needed: NeededTrait<'_>,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        let context = site.binding_context;

        // The search for an imported implementation already reported what is wrong with a constraint.
        let constraints = unit_generic_constraints(context, site.unit.key(), &mut DiagnosticBag::new())?;
        let evidence = constraint_evidence(&constraints);

        let Some(found) =
            self.unimported_implementation(context, subjects, needed, ConstraintEvidence::new(&evidence))?
        else {
            return Ok(None);
        };

        let checker = self.checker_context(context.cancellation())?;
        let path = bray_checker::declaration_path(&checker, found.implementation.into_any())?;

        Ok(Some(
            missing_implementation(site.unit, site.expression, DiagnosticKind::CheckingImplementationNotImported)
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::qualified(&path)))
                .with_arg(DiagnosticArg::actual_type(bray_checker::diagnostic_type(
                    &checker,
                    found.subject,
                )?))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::ImportImplementation)),
        ))
    }
}

fn missing_implementation(unit: &BoundUnit, expression: BoundExpressionId, kind: DiagnosticKind) -> Diagnostic {
    let span = expression_span(unit, expression);

    Diagnostic::new(kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
}
