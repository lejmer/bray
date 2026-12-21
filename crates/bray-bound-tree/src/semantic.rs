use super::{BoundUnitId, BoundUnitKind, CheckedExpressionTypes, CheckedLiteralValues, CheckedSemanticSelections};
/// Identifies one semantic result whose unit identity is validated for a snapshot.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemanticSnapshotInputKind {
    /// Checked semantic selections.
    Selections,
    /// Checked source-literal values.
    Literals,
    /// Checked flow-sensitive refinements.
    Refinements,
    /// Checked storage flow.
    StorageFlow,
    /// Checked dependency contracts.
    Dependencies,
    /// Checked asynchronous behavior.
    Asynchronous,
    /// Direct body-behavior contributions.
    Behavior,
}

impl SemanticSnapshotInputKind {
    /// Returns the stable machine-readable name of this semantic result.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Selections => "selections",
            Self::Literals => "literals",
            Self::Refinements => "refinements",
            Self::StorageFlow => "storage_flow",
            Self::Dependencies => "dependencies",
            Self::Asynchronous => "asynchronous",
            Self::Behavior => "behavior",
        }
    }
}

/// An exact unit-identity mismatch that prevents construction of one semantic snapshot.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SemanticSnapshotBuildError {
    input: SemanticSnapshotInputKind,
    expected_unit: BoundUnitId,
    expected_kind: BoundUnitKind,
    actual_unit: BoundUnitId,
    actual_kind: BoundUnitKind,
}

impl SemanticSnapshotBuildError {
    /// Returns the semantic result whose identity did not match.
    pub const fn input(self) -> SemanticSnapshotInputKind {
        self.input
    }

    /// Returns the expected bound unit identity.
    pub const fn expected_unit(self) -> BoundUnitId {
        self.expected_unit
    }

    /// Returns the expected bound unit category.
    pub const fn expected_kind(self) -> BoundUnitKind {
        self.expected_kind
    }

    /// Returns the supplied bound unit identity.
    pub const fn actual_unit(self) -> BoundUnitId {
        self.actual_unit
    }

    /// Returns the supplied bound unit category.
    pub const fn actual_kind(self) -> BoundUnitKind {
        self.actual_kind
    }
}

/// Expression semantics established together for one bound semantic unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CheckedExpressionSemantics {
    types: CheckedExpressionTypes,
    selections: CheckedSemanticSelections,
    literals: CheckedLiteralValues,
}

impl CheckedExpressionSemantics {
    /// Creates a snapshot when every result describes the same unit and unit kind.
    pub fn try_new(
        types: CheckedExpressionTypes,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
    ) -> Result<Self, SemanticSnapshotBuildError> {
        require_semantic_identity(
            types.unit(),
            types.kind(),
            selections.unit(),
            selections.kind(),
            SemanticSnapshotInputKind::Selections,
        )?;

        require_semantic_identity(
            types.unit(),
            types.kind(),
            literals.unit(),
            literals.kind(),
            SemanticSnapshotInputKind::Literals,
        )?;

        Ok(Self { types, selections, literals })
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

fn require_semantic_identity(
    expected_unit: BoundUnitId,
    expected_kind: BoundUnitKind,
    actual_unit: BoundUnitId,
    actual_kind: BoundUnitKind,
    input: SemanticSnapshotInputKind,
) -> Result<(), SemanticSnapshotBuildError> {
    if (actual_unit, actual_kind) != (expected_unit, expected_kind) {
        return Err(SemanticSnapshotBuildError {
            input,
            expected_unit,
            expected_kind,
            actual_unit,
            actual_kind,
        });
    }

    Ok(())
}
