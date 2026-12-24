use bray_binder::SymbolQueryProvider;
use bray_checker::diagnostic_type;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    CheckedConstraintKind, GenericConstraintTemplate, GenericConstraintsQuery, GenericDeclarationTemplateQuery,
    GenericOwnerId, GenericTypeConstraintsQuery, ImplementationSymbolId, ProofOutcome, SelfTypeContext,
    SymbolQueryRequest, TraitApplicationId, TraitSymbolId, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::{KnownConditions, implementation_header_constraints};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks that the subject of a trait implementation meets the constraints that the trait states about `Self`.
    pub(super) fn implementing_type_diagnostics(
        &self,
        implementation: ImplementationSymbolId,
        subject: TypeId,
        trait_application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let application = values.trait_application_data(trait_application);
        let definition = application.definition();
        let owner = GenericOwnerId::try_new(definition.into()).expect("a trait owns static constraints");

        // Only a constraint about types can speak of `Self`.
        let required = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let mut diagnostics = DiagnosticBag::new();
        let mut known = None;

        for constraint in required.value().constraints() {
            if !bray_checker::constrains_implementing_type(values, owner, constraint.kind()) {
                continue;
            }

            let constraint = values.substitute_value(&constraint.kind(), application.substitution())?;

            let constraint =
                values.substitute_contextual_self_in_value(&constraint, SelfTypeContext::Trait(definition), subject)?;

            if known.is_none() {
                known = Some(self.implementation_conditions(implementation, cancellation)?);
            }

            let known = known.as_ref().expect("the conditions were just found");

            if self.static_condition_outcome(constraint, known, cancellation)? == ProofOutcome::Proven {
                continue;
            }

            let span = self
                .symbol_graph()?
                .declaration_syntax_anchor(implementation.into_any())
                .expect("a source implementation keeps its declaration syntax")
                .span();

            let name = context
                .member_name(definition.into())
                .map_err(binding_query_error)?
                .expect("a trait has a name");

            diagnostics.add(unmet_constraint_diagnostic(
                &self.checker_context(cancellation)?,
                constraint,
                subject,
                DiagnosticName::of(&name),
                span,
            )?);
        }

        Ok(diagnostics)
    }

    /// Reports a trait refinement whose `with(...)` clause constrains `Self`. What meets the refinement depends only on the
    /// implementation of the refined trait, so nothing would check the constraint.
    pub(super) fn refinement_constraint_diagnostics(
        &self,
        refinement: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let owner = GenericOwnerId::try_new(refinement.into()).expect("a refinement owns static constraints");
        let about_self = self.implementing_type_constraints(owner, cancellation)?;
        let mut diagnostics = DiagnosticBag::new();

        if about_self.is_empty() {
            return Ok(diagnostics);
        }

        let template = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        // One error covers the clause.
        let span = template.value().constraints().iter().find_map(|constraint| match constraint {
            GenericConstraintTemplate::TraitSatisfaction { ordinal, unit, .. }
            | GenericConstraintTemplate::TypeEquality { ordinal, unit, .. }
            | GenericConstraintTemplate::Condition { ordinal, unit, .. }
                if about_self.contains(ordinal) =>
            {
                Some(unit.span())
            }
            _ => None,
        });

        let span = span.expect("a source refinement states its constraints in a clause");

        diagnostics.add(
            Diagnostic::new(DiagnosticKind::CheckingRefinementConstrainsSelf, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RefinementSelfConstraint, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::ConstrainRefinedTrait)),
        );

        Ok(diagnostics)
    }

    /// Returns what an implementation states and what the types in its header require.
    fn implementation_conditions(
        &self,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<KnownConditions, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let owner = GenericOwnerId::try_new(implementation.into_any()).expect("an implementation owns constraints");

        let declared = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let declared = declared.value().constraints().iter().map(|constraint| constraint.kind());

        Ok(KnownConditions::default()
            .with_guards(declared)
            .with_guards(implementation_header_constraints(&context, implementation)?))
    }
}

fn unmet_constraint_diagnostic(
    checker: &crate::compilation::checker::CompilationCheckerContext<'_>,
    constraint: CheckedConstraintKind,
    subject: TypeId,
    trait_name: DiagnosticName,
    span: SourceSpan,
) -> Result<Diagnostic, FactQueryError> {
    let argument = |ty| {
        diagnostic_type(checker, ty)
            .map(DiagnosticArg::actual_type)
            .map_err(FactQueryError::from)
    };

    let (diagnostic, label, note) = match constraint {
        CheckedConstraintKind::Condition { condition, subject } => (
            Diagnostic::new(DiagnosticKind::CheckingTypeConditionNotSatisfied, SeverityKind::Error)
                .with_arg(argument(subject)?)
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition))),
            DiagnosticLabelKind::UnsatisfiedTypeCondition,
            DiagnosticNoteKind::ImplementForSatisfyingTypes,
        ),
        _ => (
            Diagnostic::new(DiagnosticKind::CheckingTraitConstraintUnsatisfied, SeverityKind::Error)
                .with_arg(argument(subject)?)
                .with_arg(DiagnosticArg::referenced_name(trait_name)),
            DiagnosticLabelKind::UnsatisfiedTraitConstraint,
            DiagnosticNoteKind::MeetTraitConstraints,
        ),
    };

    Ok(diagnostic
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(label, span))
        .with_note(DiagnosticNote::new(note)))
}
