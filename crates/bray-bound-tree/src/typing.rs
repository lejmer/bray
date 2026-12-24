use std::sync::Arc;

use bray_symbols::TypeId;

use crate::{BoundExpressionId, BoundUnitId, BoundUnitKind};

/// Whether expression typing completed normally or retained a recovery type.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExpressionTypeStatus {
    /// The expression has a valid canonical semantic type.
    Valid,
    /// An earlier or local type error required conservative recovery.
    Recovered,
}

impl ExpressionTypeStatus {
    /// Returns this expression-type status's stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Recovered => "recovered",
        }
    }
}

/// The canonical type and validity state of one expression occurrence.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExpressionTypeResult {
    ty: TypeId,
    status: ExpressionTypeStatus,
}

impl ExpressionTypeResult {
    /// Creates one durable expression type result.
    pub const fn new(ty: TypeId, status: ExpressionTypeStatus) -> Self {
        Self { ty, status }
    }

    /// Returns the canonical checked or recovery type.
    pub const fn ty(self) -> TypeId {
        self.ty
    }

    /// Returns whether checking established a valid type or recovered.
    pub const fn status(self) -> ExpressionTypeStatus {
        self.status
    }

    /// Returns whether this result was retained through recovery.
    pub const fn is_recovered(self) -> bool {
        matches!(self.status, ExpressionTypeStatus::Recovered)
    }
}

/// One source-correlated expression and its durable type result.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExpressionTypeEntry {
    expression: BoundExpressionId,
    result: ExpressionTypeResult,
}

impl ExpressionTypeEntry {
    /// Creates one source-correlated expression type entry.
    pub const fn new(expression: BoundExpressionId, result: ExpressionTypeResult) -> Self {
        Self { expression, result }
    }

    /// Returns the exact expression occurrence.
    pub const fn expression(self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the expression's canonical type result.
    pub const fn result(self) -> ExpressionTypeResult {
        self.result
    }
}

/// Complete immutable expression types for one bound semantic unit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedExpressionTypes {
    unit: BoundUnitId,
    kind: BoundUnitKind,
    entries: Arc<[ExpressionTypeEntry]>,
    box_views: Arc<[(BoundExpressionId, TypeId)]>,
    flexible_callables: Arc<[BoundExpressionId]>,
    callable_result_type: Option<TypeId>,
}

impl CheckedExpressionTypes {
    /// Creates a complete expression type table in expression ID order.
    pub fn new(unit: BoundUnitId, kind: BoundUnitKind, entries: impl IntoIterator<Item = ExpressionTypeEntry>) -> Self {
        let mut entries = entries.into_iter().collect::<Vec<_>>();

        entries.sort_unstable_by_key(|entry| entry.expression());

        Self {
            unit,
            kind,
            entries: entries.into(),
            box_views: Arc::default(),
            flexible_callables: Arc::default(),
            callable_result_type: None,
        }
    }

    /// Returns these expression types with the boxes that become boxes of trait views in their places, each with the
    /// type that its place gets.
    pub fn with_box_views(mut self, views: impl IntoIterator<Item = (BoundExpressionId, TypeId)>) -> Self {
        let mut views = views.into_iter().collect::<Vec<_>>();

        views.sort_unstable();

        self.box_views = views.into();

        self
    }

    /// Returns these expression types with the functions and lambdas that take the callable type of their place.
    pub fn with_flexible_callables(mut self, callables: impl IntoIterator<Item = BoundExpressionId>) -> Self {
        let mut callables = callables.into_iter().collect::<Vec<_>>();

        callables.sort_unstable();

        self.flexible_callables = callables.into();

        self
    }

    /// Returns these expression types with the checked callable result boundary.
    pub const fn with_callable_result_type(mut self, ty: TypeId) -> Self {
        self.callable_result_type = Some(ty);

        self
    }

    /// Returns the exact bound unit described by these types.
    pub const fn unit(&self) -> BoundUnitId {
        self.unit
    }

    /// Returns the semantic category of the checked bound unit.
    pub const fn kind(&self) -> BoundUnitKind {
        self.kind
    }

    /// Returns entries in canonical bound-expression ID order.
    pub fn entries(&self) -> &[ExpressionTypeEntry] {
        &self.entries
    }

    /// Returns the type result for one expression occurrence.
    pub fn expression(&self, expression: BoundExpressionId) -> Option<ExpressionTypeResult> {
        self.entries
            .binary_search_by_key(&expression, |entry| entry.expression())
            .ok()
            .map(|index| self.entries[index].result())
    }

    /// Returns the expressions whose box becomes a box of a trait view in its place, each with the type of that view.
    pub fn box_views(&self) -> &[(BoundExpressionId, TypeId)] {
        &self.box_views
    }

    /// Returns the type of the value that an expression gives its place. It differs from the type of the expression where
    /// a box becomes a box of a trait view.
    pub fn given_value(&self, expression: BoundExpressionId) -> Option<ExpressionTypeResult> {
        let result = self.expression(expression)?;

        let view = self
            .box_views
            .binary_search_by_key(&expression, |(expression, _)| *expression)
            .ok()
            .map(|index| self.box_views[index].1);

        Some(view.map_or(result, |view| ExpressionTypeResult::new(view, result.status())))
    }

    /// Whether an expression is a function or a lambda, which takes the callable type of its place.
    pub fn takes_callable_type(&self, expression: BoundExpressionId) -> bool {
        self.flexible_callables.binary_search(&expression).is_ok()
    }

    /// Returns the callable result boundary active for this unit, when any.
    pub const fn callable_result_type(&self) -> Option<TypeId> {
        self.callable_result_type
    }

    /// Returns whether any expression required type recovery.
    pub fn is_recovered(&self) -> bool {
        self.entries.iter().any(|entry| entry.result().is_recovered())
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckedExpressionTypes, ExpressionTypeEntry, ExpressionTypeResult, ExpressionTypeStatus};
    use crate::test_support::error_type;
    use crate::{BoundExpressionId, BoundUnitId, BoundUnitKind};

    #[test]
    fn expression_types_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ExpressionTypeResult>();
        assert_send_sync::<ExpressionTypeEntry>();
        assert_send_sync::<CheckedExpressionTypes>();
    }

    #[test]
    fn expression_type_tables_canonicalize_entry_order() {
        let unit = BoundUnitId::new(1);
        let first = BoundExpressionId::from_slot(unit, 0);
        let second = BoundExpressionId::from_slot(unit, 1);
        let result = ExpressionTypeResult::new(error_type(), ExpressionTypeStatus::Recovered);

        let types = CheckedExpressionTypes::new(
            unit,
            BoundUnitKind::CallableBody,
            [
                ExpressionTypeEntry::new(second, result),
                ExpressionTypeEntry::new(first, result),
            ],
        );

        assert_eq!(
            types.entries(),
            [
                ExpressionTypeEntry::new(first, result),
                ExpressionTypeEntry::new(second, result),
            ]
        );
    }

    #[test]
    fn expression_types_retain_the_checked_callable_result_boundary() {
        let result_type = error_type();

        let types = CheckedExpressionTypes::new(BoundUnitId::new(1), BoundUnitKind::CallableBody, [])
            .with_callable_result_type(result_type);

        assert_eq!(types.callable_result_type(), Some(result_type));
    }
}
