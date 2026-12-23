use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpression, BoundUnit, CheckedExpressionTypes, SelectedOperation, SemanticSelection};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{TypeData, TypeId};

use super::super::super::Compilation;
use super::super::super::binder::CompilationBindingContext;
use super::super::model::{OperationSite, OperationSubject, SemanticResolution};
use super::super::query::construction_operands;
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

        let TypeData::OwnedIndirection { storage, .. } = values.type_data(result_type) else {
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

        let Some(view) = self.select_box_view(&site, stored, result_type, cancellation, diagnostics)? else {
            return Ok(None);
        };

        // The resolution keeps its own copy of the construction that the ordinary selection returned.
        Ok(Some(SelectedOperation::Construction(construction.clone().with_view(view))))
    }
}
