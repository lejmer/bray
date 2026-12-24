use bray_bound_tree::{BoundControlTransferExpression, BoundControlTransferKind, BoundExpression, BoundExpressionId};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticSnippet, SeverityKind,
};
use bray_symbols::LocalScopeId;
use bray_syntax::{
    ExpressionSyntax, SyntaxKind, SyntaxNodeView, SyntaxToken, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node,
};

use super::ExpressionBinder;
use crate::BindingQueryContext;
use crate::binder::{Binder, ControlTarget, ControlTargetKind};
use crate::binding::{BindingError, BindingResult};

impl ExpressionBinder {
    pub(super) fn bind_control_transfer<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: SyntaxNodeView<'_>,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let kind = match syntax.kind() {
            SyntaxKind::YieldExpression => BoundControlTransferKind::Yield,
            SyntaxKind::ReturnExpression => BoundControlTransferKind::Return,
            SyntaxKind::BreakExpression => BoundControlTransferKind::Break,
            SyntaxKind::ContinueExpression => BoundControlTransferKind::Continue,
            _ => return Err(BindingError::UnsupportedSyntax),
        };

        let operand = self.bind_optional_operand(binder, scope, syntax)?;
        let target = control_transfer_target(binder, kind);

        if target.is_none()
            && !syntax.is_recovered()
            && let Some(diagnostic) = missing_target_diagnostic(kind, syntax)
        {
            binder.add_diagnostic(diagnostic);
        }

        let is_recovered = syntax.is_recovered()
            || target.is_none()
            || operand.is_some_and(|operand| binder.expression_is_recovered(operand));

        let expression = BoundControlTransferExpression::new(
            binder.source_origin(&syntax),
            kind,
            operand,
            target,
            None,
            is_recovered,
        );

        self.push(binder, BoundExpression::ControlTransfer(expression))
    }

    fn bind_optional_operand<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: SyntaxNodeView<'_>,
    ) -> BindingResult<Option<BoundExpressionId>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let mut result = None;
        let mut first = true;

        walk_syntax_node(&syntax, |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            if first {
                first = false;

                return SyntaxWalkControl::Continue;
            }

            if node.kind() != SyntaxKind::Expression {
                return SyntaxWalkControl::Continue;
            }

            let Some(expression) = node.cast::<ExpressionSyntax>() else {
                result = Some(Err(BindingError::UnsupportedSyntax));

                return SyntaxWalkControl::Stop;
            };

            result = Some(self.bind_expression(binder, scope, Some(&expression)));

            SyntaxWalkControl::Stop
        });

        result.transpose()
    }
}

/// Reports a control transfer that nothing around it can take. Only a constant has no place that takes a `return`, and the
/// check of the constant reports it.
fn missing_target_diagnostic(kind: BoundControlTransferKind, syntax: SyntaxNodeView<'_>) -> Option<Diagnostic> {
    let source = syntax.source();
    let span = source.span(syntax.range());

    let (kind, note) = match kind {
        BoundControlTransferKind::Yield => (
            DiagnosticKind::BindingYieldWithoutRegion,
            DiagnosticNoteKind::YieldBelongsToRegion,
        ),
        BoundControlTransferKind::Break | BoundControlTransferKind::Continue => (
            DiagnosticKind::BindingLoopControlOutsideLoop,
            DiagnosticNoteKind::LoopControlBelongsToLoop,
        ),
        BoundControlTransferKind::Return => return None,
    };

    let diagnostic = Diagnostic::new(kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::ControlTransferWithoutTarget,
            span,
        ))
        .with_note(DiagnosticNote::new(note));

    if kind == DiagnosticKind::BindingYieldWithoutRegion {
        return Some(diagnostic);
    }

    let keyword = syntax
        .tokens()
        .find(SyntaxToken::is_present)
        .expect("a control transfer starts with its keyword");

    Some(diagnostic.with_arg(DiagnosticArg::token_text(DiagnosticSnippet::from_source(
        source,
        keyword.range(),
    ))))
}

fn control_transfer_target<C>(
    binder: &Binder<'_, C>,
    kind: BoundControlTransferKind,
) -> Option<bray_declarations::SyntaxAnchor>
where
    C: BindingQueryContext + ?Sized,
{
    let target = match kind {
        BoundControlTransferKind::Yield => {
            binder.control_target_of_kinds(&[ControlTargetKind::GeneratorRegion, ControlTargetKind::Block])
        }
        BoundControlTransferKind::Return => binder.control_target_of_kind(ControlTargetKind::Callable),
        BoundControlTransferKind::Break | BoundControlTransferKind::Continue => binder.control_target_of_kinds(&[
            ControlTargetKind::GeneratorIteration,
            ControlTargetKind::Loop,
        ]),
    };

    target.map(ControlTarget::syntax)
}
