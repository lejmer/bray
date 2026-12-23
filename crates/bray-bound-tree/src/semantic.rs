use std::collections::BTreeMap;

use super::{
    BoundExpressionId, BoundUnit, BoundUnitId, BoundUnitKind, CheckedExpressionTypes, CheckedLiteralValues,
    CheckedSemanticSelections, SelectedTraitView,
};

/// Expression semantics established together for one bound semantic unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CheckedExpressionSemantics {
    types: CheckedExpressionTypes,
    selections: CheckedSemanticSelections,
    literals: CheckedLiteralValues,
}

impl CheckedExpressionSemantics {
    /// Creates a snapshot of results that all describe the same unit.
    pub fn new(
        types: CheckedExpressionTypes,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
    ) -> Self {
        let unit = (types.unit(), types.kind());

        assert_eq!(
            (selections.unit(), selections.kind()),
            unit,
            "selections must describe the typed unit"
        );

        assert_eq!(
            (literals.unit(), literals.kind()),
            unit,
            "literals must describe the typed unit"
        );

        Self { types, selections, literals }
    }

    /// Returns this snapshot with what each box needs that becomes a box of a trait view in its place.
    pub fn with_box_views(self, unit: &BoundUnit, views: BTreeMap<BoundExpressionId, SelectedTraitView>) -> Self {
        Self {
            selections: self.selections.with_box_views(unit, views),
            ..self
        }
    }

    /// Returns the exact bound unit described by this snapshot.
    pub const fn unit(&self) -> BoundUnitId {
        self.types.unit()
    }

    /// Returns the semantic category of the checked bound unit.
    pub const fn kind(&self) -> BoundUnitKind {
        self.types.kind()
    }

    /// Returns the complete expression type table.
    pub const fn types(&self) -> &CheckedExpressionTypes {
        &self.types
    }

    /// Returns the complete semantic selection table.
    pub const fn selections(&self) -> &CheckedSemanticSelections {
        &self.selections
    }

    /// Returns the complete source-literal value table.
    pub const fn literals(&self) -> &CheckedLiteralValues {
        &self.literals
    }
}
