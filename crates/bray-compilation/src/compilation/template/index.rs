use super::build::{SourceTemplateBuilder, incomplete};
use crate::fact::FactQueryError;
use bray_bound_tree::{BoundExpressionId, BoundStructuredExpressionKind, SelectedOperation, SemanticSelection};
use bray_bound_tree::{CheckedTemplateNodeId, CheckedTemplateOperation};

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Returns whether an index expression calls the function of an implementation.
    pub(super) fn is_custom_index(&self, id: BoundExpressionId) -> bool {
        matches!(
            self.selections.expression(id),
            Some(SemanticSelection::Operation(SelectedOperation::Index {
                target: bray_bound_tree::IndexTarget::Custom { .. }
                    | bray_bound_tree::IndexTarget::TraitConstraint { .. },
                ..
            }))
        )
    }

    /// Builds the bounds of a slice expression that the source writes.
    pub(super) fn slice_bounds(
        &mut self,
        expression: &bray_bound_tree::BoundStructuredExpression,
    ) -> Result<(Option<CheckedTemplateNodeId>, Option<CheckedTemplateNodeId>), FactQueryError> {
        let bounds = expression.slice_bounds().ok_or_else(|| incomplete("missing_slice_bounds"))?;

        Ok((
            bounds.lower().map(|bound| self.operand(bound)).transpose()?,
            bounds.upper().map(|bound| self.operand(bound)).transpose()?,
        ))
    }

    /// Builds an index expression that calls the function of an implementation.
    pub(super) fn index(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let Some(SemanticSelection::Operation(SelectedOperation::Index { target, .. })) =
            self.selections.expression(id)
        else {
            return Err(incomplete("invalid_index_selection"));
        };

        let call = match target {
            bray_bound_tree::IndexTarget::Custom { borrow_kind, fulfillment, witness, .. } => {
                let (callable, substitution) = (fulfillment.definition().symbol(), fulfillment.substitution());

                Some(std::sync::Arc::new(bray_bound_tree::CheckedTemplateIndexCall {
                    callable,
                    substitution,
                    borrow_kind: *borrow_kind,
                    dispatch: {
                        let (implementation, substitution) = self.implementation_reference(*witness);

                        bray_bound_tree::CheckedTemplateDispatch::Implementation(implementation, substitution)
                    },
                }))
            }
            bray_bound_tree::IndexTarget::TraitConstraint { borrow_kind, member, requirement } => {
                let (callable, substitution) = (member.definition().symbol(), member.substitution());

                Some(std::sync::Arc::new(bray_bound_tree::CheckedTemplateIndexCall {
                    callable,
                    substitution,
                    borrow_kind: *borrow_kind,
                    dispatch: bray_bound_tree::CheckedTemplateDispatch::Requirement(*requirement),
                }))
            }
            _ => panic!("an index expression without a call names storage"),
        };

        match expression.kind() {
            BoundStructuredExpressionKind::ElementIndex => {
                let [subject, index] = expression.operands() else {
                    return Err(incomplete("invalid_index_operand_count"));
                };

                Ok(CheckedTemplateOperation::Index {
                    call,
                    subject: self.place_expression(*subject)?,
                    index: self.expression(*index)?,
                })
            }
            BoundStructuredExpressionKind::SliceIndex => {
                let Some(subject) = expression.operands().first() else {
                    return Err(incomplete("invalid_slice_operand_count"));
                };

                let subject = self.place_expression(*subject)?;

                let (lower, upper) = self.slice_bounds(expression)?;

                Ok(CheckedTemplateOperation::Slice { call, subject, lower, upper })
            }
            _ => Err(incomplete("invalid_index_expression_kind")),
        }
    }
}
