use bray_bound_tree::BoundExpressionId;
use bray_symbols::{AnonymousCallableSymbolId, TypeExpressionTemplate};

/// Type and identity evidence supplied by one independently checked nested callable unit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NestedCallableEvidence {
    expression: BoundExpressionId,
    callable: AnonymousCallableSymbolId,
    callable_type: TypeExpressionTemplate,
}

impl NestedCallableEvidence {
    /// Creates evidence connecting an outer expression to its nested callable result.
    pub fn new(
        expression: BoundExpressionId,
        callable: AnonymousCallableSymbolId,
        callable_type: TypeExpressionTemplate,
    ) -> Self {
        Self { expression, callable, callable_type }
    }

    /// Returns the outer anonymous-callable expression.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the exact nested local callable identity.
    pub const fn callable(&self) -> AnonymousCallableSymbolId {
        self.callable
    }

    pub(super) const fn callable_type(&self) -> &TypeExpressionTemplate {
        &self.callable_type
    }
}
