use bray_bound_tree::{BoundNodeOrigin, BoundSourceAnchor};
use bray_declarations::SyntaxAnchor;
use bray_syntax::SourceSyntaxNode;

use super::{BindingError, BindingResult};
use crate::{BindingQueryContext, binder::Binder};

impl<C> Binder<'_, C>
where
    C: BindingQueryContext + ?Sized,
{
    pub(super) fn check_cancellation(&self) -> BindingResult<(), C::UpstreamError> {
        if self.binding_context().is_cancelled() {
            return Err(BindingError::Cancelled);
        }

        Ok(())
    }

    pub(super) fn pattern_origin(&self, syntax: &impl SourceSyntaxNode) -> BoundNodeOrigin {
        self.source_origin(syntax)
    }

    pub(super) fn source_origin(&self, syntax: &impl SourceSyntaxNode) -> BoundNodeOrigin {
        self.anchor_origin(SyntaxAnchor::from_node(syntax))
    }

    /// Anchors a postfix operation at the whole expression it completes. `expression` is the
    /// syntax holding the postfix chain that ends with `operation`.
    pub(super) fn postfix_origin(
        &self,
        expression: &impl SourceSyntaxNode,
        operation: &impl SourceSyntaxNode,
    ) -> BoundNodeOrigin {
        self.anchor_origin(SyntaxAnchor::from_postfix_operation(expression, operation))
    }

    fn anchor_origin(&self, syntax: SyntaxAnchor) -> BoundNodeOrigin {
        let source = BoundSourceAnchor::new(syntax, self.unit().key().source().source_version());

        BoundNodeOrigin::source(source)
    }
}
