use std::collections::{BTreeMap, BTreeSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, BoundUnit, CheckedExpressionTypes,
    SelectedTraitView,
};
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{TypeCondition, TypeData, TypeId};

use super::super::Compilation;
use super::super::binder::CompilationBindingContext;
use super::model::OperationSite;
use super::selected_storage_callable;
use super::trait_view::expression_span;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Selects what each box of a unit needs that becomes a box of a trait view in its place.
    pub(in crate::compilation) fn select_box_views(
        &self,
        context: &CompilationBindingContext<'_>,
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<BTreeMap<BoundExpressionId, SelectedTraitView>, FactQueryError> {
        let mut views = BTreeMap::new();

        if types.box_views().is_empty() {
            return Ok(views);
        }

        // The view of a trusted expression forms where its value goes, outside the trust boundary.
        let trusted = unit
            .tree()
            .expressions()
            .filter_map(|(_, expression)| match expression {
                BoundExpression::Structured(structured)
                    if structured.kind() == BoundStructuredExpressionKind::TrustBoundary =>
                {
                    structured.operands().first().copied()
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        for &(expression, result_type) in types.box_views() {
            if trusted.contains(&expression) {
                continue;
            }

            let boxed = types
                .expression(expression)
                .expect("a box that becomes a view has its own type");

            let TypeData::OwnedIndirection { target, .. } = context.semantic_values().type_data(boxed.ty()) else {
                panic!("only a box becomes a box of a trait view: {boxed:?}");
            };

            let site = OperationSite::new(context, unit, expression);

            if let Some(view) = self.select_box_view(&site, *target, result_type, cancellation, diagnostics)? {
                views.insert(expression, view);
            }
        }

        Ok(views)
    }

    /// Selects what a box of type `stored` needs to become a box of a trait view of type `result_type`.
    pub(super) fn select_box_view(
        &self,
        site: &OperationSite<'_, '_>,
        stored: TypeId,
        result_type: TypeId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SelectedTraitView>, FactQueryError> {
        let (context, unit) = (site.binding_context, site.unit);

        let TypeData::OwnedIndirection { storage, target } = context.semantic_values().type_data(result_type) else {
            panic!("a box of a trait view has the type of a box: {result_type:?}");
        };

        let Some(mut view) = self.select_trait_view(site, stored, *target, result_type, diagnostics)? else {
            return Ok(None);
        };

        // Nothing that ends the box later knows which type the view hides.
        let premises = self.stated_type_conditions(unit.key(), &[], cancellation)?;

        if !self.type_condition_holds(TypeCondition::Disposable, stored, &premises, cancellation)? {
            let checker = self.checker_context(cancellation)?;
            let span = expression_span(unit, site.expression);

            diagnostics.add(
                Diagnostic::new(DiagnosticKind::CheckingTypeConditionNotSatisfied, SeverityKind::Error)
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

        Ok(Some(view))
    }
}
