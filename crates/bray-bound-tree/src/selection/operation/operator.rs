use bray_symbols::{BorrowKind, CallableInstanceData, ImplementationRequirementKey, TypeId};

use crate::BoundOperator;

/// The exact implementation of a source unary or binary operator.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperatorTarget {
    /// Compiler-defined behavior for a non-overloadable operator.
    BuiltIn(BoundOperator),
    /// A selected compiler-known operator trait member and implementation witness.
    Trait {
        /// The exact source operator contract being implemented.
        operator: BoundOperator,
        /// The exact substituted trait member selected for the operation.
        member: CallableInstanceData,
        /// The exact substituted implementation callable that executes the operation.
        fulfillment: CallableInstanceData,
        /// The exact trait requirement selected for the operands.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
        /// Whether the right operand becomes a present value of the nullable type that the implementation compares.
        present_right: bool,
    },
    /// A compiler-known operator supplied by a surrounding generic constraint.
    TraitConstraint {
        /// The exact source operator contract being implemented.
        operator: BoundOperator,
        /// The exact substituted trait member selected for the operation.
        member: CallableInstanceData,
        /// The exact trait requirement supplied by the constraint.
        requirement: ImplementationRequirementKey,
        /// Whether the right operand becomes a present value of the nullable type that the implementation compares.
        present_right: bool,
    },
}

impl OperatorTarget {
    /// Returns the exact source operator implemented by this target.
    pub const fn operator(self) -> BoundOperator {
        match self {
            Self::BuiltIn(operator) | Self::Trait { operator, .. } | Self::TraitConstraint { operator, .. } => operator,
        }
    }

    /// Returns the nullable type that the right operand becomes before the comparison, as for `first == limit` with
    /// `first: u32?` and `limit: u32`. Both operands of the built-in comparison for a nullable type have that type.
    pub const fn present_right_operand(self) -> Option<TypeId> {
        match self {
            Self::Trait { present_right: true, requirement, .. }
            | Self::TraitConstraint { present_right: true, requirement, .. } => Some(requirement.subject()),
            _ => None,
        }
    }
}

/// The exact implementation of element or slice access.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum IndexTarget {
    /// Built-in fixed-array element projection.
    ArrayElement,
    /// Built-in slice element projection.
    SliceElement,
    /// Built-in fixed-array slice projection.
    ArraySlice,
    /// Built-in slice projection.
    Slice,
    /// The raw place at an element of a raw pointer, as in `p[i]`.
    RawElement,
    /// The raw place over a range of elements of a raw pointer, as in `p[a..b]`.
    RawRange,
    /// A selected custom indexing contract callable and witness.
    Custom {
        /// The receiver and result-borrow capability selected for this access.
        borrow_kind: BorrowKind,
        /// The exact substituted trait member selected for indexing.
        member: CallableInstanceData,
        /// The exact substituted implementation callable that executes indexing.
        fulfillment: CallableInstanceData,
        /// The exact trait requirement selected for the subject and selectors.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
    /// A custom indexing operation supplied by a surrounding generic constraint.
    TraitConstraint {
        /// The receiver and result-borrow capability selected for this access.
        borrow_kind: BorrowKind,
        /// The exact substituted trait member selected for indexing.
        member: CallableInstanceData,
        /// The exact trait requirement supplied by the constraint.
        requirement: ImplementationRequirementKey,
    },
}

impl IndexTarget {
    /// Returns the borrow capability required by a custom indexing contract.
    pub const fn custom_borrow_kind(self) -> Option<BorrowKind> {
        match self {
            Self::Custom { borrow_kind, .. } | Self::TraitConstraint { borrow_kind, .. } => Some(borrow_kind),
            Self::ArrayElement
            | Self::SliceElement
            | Self::ArraySlice
            | Self::Slice
            | Self::RawElement
            | Self::RawRange => None,
        }
    }

    /// Returns the type that a custom indexing operation receives as its subject.
    pub const fn custom_subject(self) -> Option<bray_symbols::TypeId> {
        match self {
            Self::Custom { requirement, .. } | Self::TraitConstraint { requirement, .. } => Some(requirement.subject()),
            Self::ArrayElement
            | Self::SliceElement
            | Self::ArraySlice
            | Self::Slice
            | Self::RawElement
            | Self::RawRange => None,
        }
    }
}
