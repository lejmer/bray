use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpression, BoundUnit, CheckedExpressionTypes, SelectedOperation, SemanticSelection};
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{TypeCondition, TypeData, TypeId};

use super::super::super::Compilation;
use super::super::super::binder::CompilationBindingContext;
use super::super::model::{OperationSite, OperationSubject, SemanticResolution};
use super::super::query::construction_operands;
use super::super::selected_storage_callable;
use super::super::trait_view::expression_span;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Selects the construction of a box of a trait view: the construction of a box of the operand's own type, and what
    /// a view of that box needs.
    #[expect(
        clippy::too_many_arguments,
        reason = "a construction is selected from its bound expression, its expected type and the types of its unit"
    )]
    pub(super) fn resolve_view_construction(
        &self,
        key: &OperationSubject,
        context: &CompilationBindingContext<'_>,
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        (expression, result_type): (&BoundExpression, TypeId),
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SelectedOperation>, FactQueryError> {
        let values = context.semantic_values();

        let TypeData::OwnedIndirection { storage, target } = values.type_data(result_type) else {
            panic!("a box of a trait view has the type of a box: {result_type:?}");
        };

        let Some(stored) = construction_operands(expression)
            .next()
            .and_then(|operand| types.expression(operand))
            .filter(|ty| !ty.is_recovered())
        else {
            return Ok(None);
        };

        let stored = stored.ty();
        let boxed = values.intern_type(TypeData::OwnedIndirection { storage: *storage, target: stored })?;

        let candidate = self.type_form_construction_candidate(key, context, boxed, cancellation, diagnostics)?;

        let selected = self.select_operation(
            key,
            context,
            unit,
            types,
            construction_operands(expression),
            candidate,
            cancellation,
            diagnostics,
        )?;

        let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
            selected.as_ref().and_then(SemanticResolution::selection)
        else {
            return Ok(None);
        };

        let site = OperationSite::new(context, unit, key.expression());

        let Some(mut view) = self.select_trait_view(&site, stored, *target, result_type, diagnostics)? else {
            return Ok(None);
        };

        // Nothing that ends the box later knows which type the view hides.
        let premises = self.stated_type_conditions(unit.key(), &[], cancellation)?;

        if !self.type_condition_holds(TypeCondition::Disposable, stored, &premises, cancellation)? {
            let checker = self.checker_context(cancellation)?;
            let span = expression_span(unit, key.expression());

            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::new(span.start().bytes()),
                    DiagnosticKind::CheckingTypeConditionNotSatisfied,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, stored).map_err(FactQueryError::from)?,
                ))
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&TypeCondition::Disposable)))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::BoxDisposableValueInView)),
            );

            return Ok(None);
        }

        let mut borrows = Vec::with_capacity(2);

        for member in ["StorageBorrow", "StorageBorrowMut"] {
            let member = CompilerKnownDeclarationKey::try_new(member).expect("a storage borrow has a valid key");

            let selected = selected_storage_callable(self, context, *storage, stored, &member, cancellation)?;

            diagnostics.add_range(selected.diagnostics().iter().cloned());

            let Some((_, _, callable, _)) = selected.value() else {
                return Ok(None);
            };

            borrows.push(*callable);
        }

        view.storage = Some([borrows[0], borrows[1]]);

        // The resolution keeps its own copy of the construction that the ordinary selection returned.
        Ok(Some(SelectedOperation::Construction(construction.clone().with_view(view))))
    }
}
