use bray_bound_tree::{BoundExpression, BoundStructuredExpressionKind};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    DiagnosticCondition, DiagnosticConstantOperation, DiagnosticContractObligation, DiagnosticContractObligationKind,
    DiagnosticName,
};
use bray_symbols::SymbolName;

use crate::diagnostic::expression_snippet;
use crate::{CheckerRequestContext, CheckerUnitView};

/// Returns what an index has to meet to select an element, for the access at `source`. `selected_inside` counts the
/// elements and ranges that the access selects inside the one with the index. There is no such requirement for a range,
/// and for an element that the source doesn't select with an index.
pub fn element_obligation<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    source: SyntaxAnchor,
    mut selected_inside: usize,
) -> Option<DiagnosticContractObligation> {
    let mut current = request.unit().tree().expressions().find_map(|(id, expression)| {
        let is_access = matches!(expression, BoundExpression::Structured(_) | BoundExpression::MemberAccess(_));

        (is_access && expression.origin().source_anchor() == source).then_some(id)
    })?;

    loop {
        match request.view().expression(current)? {
            BoundExpression::MemberAccess(member) => current = member.receiver(),
            BoundExpression::Structured(index)
                if matches!(
                    index.kind(),
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                ) =>
            {
                let sequence = *index.operands().first()?;

                if selected_inside > 0 {
                    selected_inside -= 1;
                    current = sequence;

                    continue;
                }

                if index.kind() == BoundStructuredExpressionKind::SliceIndex {
                    return None;
                }

                let access = request.source(index.origin().source_anchor());
                let index = *index.operands().get(1)?;
                let index_anchor = request.view().expression(index)?.origin().source_anchor();

                // The access starts with the sequence. A name alone doesn't know its own range, because its source is
                // the whole access.
                let (sequence, _) = access.text_before(request.source(index_anchor)).rsplit_once('[')?;

                let sequence = access.part(0, sequence.trim_end().len());

                let name = SymbolName::try_new("length").expect("`length` is a name");

                let length = DiagnosticCondition::Application {
                    subject: None,
                    path: vec![DiagnosticName::of(&name)],
                    types: Vec::new(),
                    arguments: vec![DiagnosticCondition::Source(sequence.snippet())],
                };

                let condition = DiagnosticCondition::Operation {
                    operation: DiagnosticConstantOperation::Less,
                    operands: vec![
                        DiagnosticCondition::Source(expression_snippet(request, index)),
                        length,
                    ],
                };

                return Some(DiagnosticContractObligation {
                    kind: DiagnosticContractObligationKind::ElementAccess,
                    required: condition.clone(),
                    actual: condition,
                });
            }
            _ => return None,
        }
    }
}
