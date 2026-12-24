use std::sync::Arc;

use bray_symbols::{
    CallableInstanceData, CallableParameterDefaultProviderSymbolId, ImplementationRequirementKey, TypeId,
};

use super::construction::{ConstructionTarget, SelectedConstruction};
use super::conversion::{ConversionTarget, SelectedConversion};
use super::member::MemberTarget;
use super::operator::{IndexTarget, OperatorTarget};
use crate::{BoundExpression, BoundStructuredExpressionKind, SelectedImplementationWitness};

/// The semantic operation category retained by a checked selection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SelectionKind {
    /// An ordinary callable, method, or overload arm.
    Callable,
    /// A receiver-associated member.
    Member,
    /// A unary or binary operator implementation.
    Operator,
    /// An element or slice indexing contract.
    Index,
    /// A struct, variant, or type-form construction operation.
    Construction,
    /// An explicit conversion operation.
    Conversion,
    /// A trait implementation witness.
    Implementation,
}

impl SelectionKind {
    /// Returns this selection kind's stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Callable => "callable",
            Self::Member => "member",
            Self::Operator => "operator",
            Self::Index => "index",
            Self::Construction => "construction",
            Self::Conversion => "conversion",
            Self::Implementation => "implementation",
        }
    }
}

/// The selected operation and value type used by one compound assignment.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SelectedCompoundAssignment {
    target: OperatorTarget,
    value_type: TypeId,
    result_type: TypeId,
}

impl SelectedCompoundAssignment {
    /// Creates one checked compound-assignment operation.
    pub const fn new(target: OperatorTarget, value_type: TypeId, result_type: TypeId) -> Self {
        Self { target, value_type, result_type }
    }

    /// Returns the selected operator implementation.
    pub const fn target(&self) -> OperatorTarget {
        self.target
    }

    /// Returns the value type produced before assignment to the destination.
    pub const fn value_type(&self) -> TypeId {
        self.value_type
    }

    /// Returns the type of the complete assignment expression.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }
}

/// One exact operation whose operands have already been associated by binding and checking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SelectedOperation {
    /// A receiver-associated member.
    Member(MemberTarget),
    /// A unary or binary operator.
    Operator {
        /// The selected implementation.
        target: OperatorTarget,
        /// The expression result type.
        result_type: TypeId,
    },
    /// The operator selected for a compound assignment.
    CompoundAssignment(SelectedCompoundAssignment),
    /// Element or slice indexing.
    Index {
        /// The selected indexing contract.
        target: IndexTarget,
        /// The expression result type.
        result_type: TypeId,
    },
    /// Struct, union variant, or type-form construction.
    Construction(SelectedConstruction),
    /// An explicit conversion.
    Conversion(SelectedConversion),
    /// A trait implementation witness selected for an exact requirement.
    Implementation(SelectedImplementationWitness),
    /// Borrowed view formation with its proven exact implementation requirement.
    TraitView(SelectedTraitView),
}

/// What a value needs to be used through a trait view.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedTraitView {
    /// The concrete or constrained subject and exact trait application.
    pub requirement: ImplementationRequirementKey,
    /// The type of the borrow or the box of the view.
    pub result_type: TypeId,
    /// Callable fulfillments in the trait's declaration order.
    pub methods: Arc<[Option<MemberTarget>]>,
    /// Declaration-owned parameter providers in method and parameter order.
    pub defaults: Arc<[Option<(MemberTarget, CallableParameterDefaultProviderSymbolId)>]>,
    /// The shared and the mutable borrow with which the storage policy of a box reaches the viewed value. A borrowed
    /// view has none.
    pub storage: Option<[CallableInstanceData; 2]>,
}

impl SelectedTraitView {
    /// Returns the operation that calls a method of this view, and one of its defaults.
    pub fn members(&self) -> impl Iterator<Item = &MemberTarget> {
        self.methods
            .iter()
            .flatten()
            .chain(self.defaults.iter().flatten().map(|(target, _)| target))
    }

    /// Returns the implementation requirement and witness of every entry, which entries can share.
    pub fn witnesses(&self) -> impl Iterator<Item = SelectedImplementationWitness> {
        self.methods.iter().flatten().flat_map(MemberTarget::witnesses).copied()
    }
}

impl SelectedOperation {
    /// Returns the directly invoked declaration, excluding builtins and composite children.
    pub fn invoked_callable(&self) -> Option<CallableInstanceData> {
        if let Some(target) = self.operator_target() {
            return match target {
                OperatorTarget::Trait { fulfillment, .. } => Some(fulfillment),
                OperatorTarget::TraitConstraint { member, .. } => Some(member),
                OperatorTarget::BuiltIn(_) => None,
            };
        }

        match self {
            Self::Construction(construction) => match construction.target() {
                ConstructionTarget::TypeForm { callable, .. } => Some(callable),
                ConstructionTarget::Struct(_) | ConstructionTarget::UnionVariant(_) => None,
            },
            Self::Conversion(conversion) => conversion.target().invoked_callable(),
            Self::Index { target, .. } => match target {
                IndexTarget::Custom { fulfillment, .. } => Some(*fulfillment),
                IndexTarget::TraitConstraint { member, .. } => Some(*member),
                IndexTarget::ArrayElement
                | IndexTarget::SliceElement
                | IndexTarget::ArraySlice
                | IndexTarget::Slice
                | IndexTarget::RawElement
                | IndexTarget::RawRange => None,
            },
            Self::Member(_) | Self::Implementation(_) | Self::TraitView(_) => None,
            Self::Operator { .. } | Self::CompoundAssignment(_) => {
                unreachable!("operator selections retain their target")
            }
        }
    }

    /// Returns the type and the trait that select the implementation of an operation for a generic type, excluding
    /// composite children.
    pub const fn constrained_requirement(&self) -> Option<ImplementationRequirementKey> {
        match self {
            Self::Operator {
                target: OperatorTarget::TraitConstraint { requirement, .. },
                ..
            }
            | Self::Index {
                target: IndexTarget::TraitConstraint { requirement, .. },
                ..
            } => Some(*requirement),
            Self::CompoundAssignment(assignment) => match assignment.target() {
                OperatorTarget::TraitConstraint { requirement, .. } => Some(requirement),
                OperatorTarget::Trait { .. } | OperatorTarget::BuiltIn(_) => None,
            },
            Self::Conversion(conversion) => conversion.target().constrained_requirement(),
            _ => None,
        }
    }

    /// Returns this operation's closed selection category.
    pub const fn kind(&self) -> SelectionKind {
        match self {
            Self::Member(_) => SelectionKind::Member,
            Self::Operator { .. } | Self::CompoundAssignment(_) => SelectionKind::Operator,
            Self::Index { .. } => SelectionKind::Index,
            Self::Construction(_) => SelectionKind::Construction,
            Self::Conversion(_) => SelectionKind::Conversion,
            Self::Implementation(_) | Self::TraitView(_) => SelectionKind::Implementation,
        }
    }

    /// Returns whether this operation can panic directly or through a selected implementation, in machine or exact
    /// arithmetic.
    pub fn may_propagate_synchronous_panic(&self, expression: &BoundExpression, machine_arithmetic: bool) -> bool {
        match self {
            Self::Operator { target, .. } | Self::CompoundAssignment(SelectedCompoundAssignment { target, .. }) => {
                match target {
                    OperatorTarget::BuiltIn(operator) => operator.builtin_may_panic(machine_arithmetic),
                    OperatorTarget::Trait { .. } | OperatorTarget::TraitConstraint { .. } => true,
                }
            }
            Self::Index { target, .. } => {
                matches!(target, IndexTarget::Custom { .. } | IndexTarget::TraitConstraint { .. })
            }
            Self::Conversion(conversion) => conversion.invokes_source(),
            Self::Construction(construction) => {
                matches!(construction.target(), ConstructionTarget::TypeForm { .. })
                    || matches!(expression, BoundExpression::BoxConstruction(_))
            }
            Self::Member(_) => false,
            Self::Implementation(_) | Self::TraitView(_) => false,
        }
    }

    /// Returns the selected operation's result type when it produces a value.
    pub fn result_type(&self) -> Option<TypeId> {
        match self {
            Self::Member(target) => target.result_type(),
            Self::Operator { result_type, .. } | Self::Index { result_type, .. } => Some(*result_type),
            Self::TraitView(view) => Some(view.result_type),
            Self::CompoundAssignment(selection) => Some(selection.result_type()),
            Self::Construction(construction) => match construction.view() {
                Some(view) => Some(view.result_type),
                None => Some(construction.result_type()),
            },
            Self::Conversion(conversion) => Some(conversion.target_type()),
            Self::Implementation(_) => None,
        }
    }

    /// Returns the selected operator implementation, when this is an operator selection.
    pub const fn operator_target(&self) -> Option<OperatorTarget> {
        match self {
            Self::Operator { target, .. } => Some(*target),
            Self::CompoundAssignment(selection) => Some(selection.target()),
            _ => None,
        }
    }

    /// Returns the value type produced by an operator implementation.
    pub const fn operator_value_type(&self) -> Option<TypeId> {
        match self {
            Self::Operator { result_type, .. } => Some(*result_type),
            Self::CompoundAssignment(selection) => Some(selection.value_type()),
            _ => None,
        }
    }

    /// Returns whether this operation can describe the supplied bound expression category.
    pub fn matches_expression(&self, expression: &BoundExpression) -> bool {
        match (self, expression) {
            (Self::Member(_), BoundExpression::MemberAccess(_))
            | (Self::Member(_), BoundExpression::TraitQualifiedMember(_)) => true,
            (Self::Operator { target, .. }, BoundExpression::Unary(source)) => target.operator() == source.operator(),
            (Self::Operator { target, .. }, BoundExpression::Binary(source)) => target.operator() == source.operator(),
            (Self::Operator { target, .. }, BoundExpression::Assignment(source)) => {
                source.operator().binary_operator() == Some(target.operator())
            }
            (Self::CompoundAssignment(selection), BoundExpression::Assignment(source)) => {
                source.operator().binary_operator() == Some(selection.target().operator())
            }
            (Self::Index { target, .. }, BoundExpression::Structured(source)) => {
                index_target_matches(*target, source.kind())
            }
            (Self::Construction(construction), BoundExpression::StructConstruction(_)) => {
                matches!(construction.target(), ConstructionTarget::Struct(_))
            }
            (Self::Construction(construction), BoundExpression::BoxConstruction(_)) => {
                matches!(construction.target(), ConstructionTarget::TypeForm { .. })
            }
            (
                Self::Construction(construction),
                BoundExpression::LeadingDotVariant(_)
                | BoundExpression::UnqualifiedVariant(_)
                | BoundExpression::MemberAccess(_)
                | BoundExpression::Call(_),
            ) => matches!(construction.target(), ConstructionTarget::UnionVariant(_)),
            (Self::Conversion(conversion), BoundExpression::Conversion(source)) => {
                source.target_type().is_none_or(|target| target == conversion.target_type())
            }
            (Self::Implementation(_), _) => true,
            (Self::TraitView(_), BoundExpression::Structured(source)) => {
                source.kind() == BoundStructuredExpressionKind::Borrow
            }
            _ => false,
        }
    }

    /// Returns every exact implementation requirement and witness used by this operation.
    pub fn witnesses(&self) -> Vec<SelectedImplementationWitness> {
        let mut witnesses = match self {
            Self::Member(target) => target.witnesses().to_vec(),
            Self::Operator {
                target: OperatorTarget::Trait { requirement, witness, .. },
                ..
            }
            | Self::CompoundAssignment(SelectedCompoundAssignment {
                target: OperatorTarget::Trait { requirement, witness, .. },
                ..
            })
            | Self::Index {
                target: IndexTarget::Custom { requirement, witness, .. },
                ..
            } => vec![SelectedImplementationWitness::new(*requirement, *witness)],
            Self::Conversion(conversion) => conversion_witnesses(conversion),
            Self::Implementation(witness) => vec![*witness],
            Self::Construction(construction) => match construction.target() {
                ConstructionTarget::TypeForm { requirement, witness, .. } => {
                    std::iter::once(SelectedImplementationWitness::new(requirement, witness))
                        .chain(construction.view().into_iter().flat_map(SelectedTraitView::witnesses))
                        .collect()
                }
                ConstructionTarget::Struct(_) | ConstructionTarget::UnionVariant(_) => Vec::new(),
            },
            Self::TraitView(view) => view.witnesses().collect(),
            Self::Operator { .. } | Self::CompoundAssignment(_) | Self::Index { .. } => Vec::new(),
        };

        witnesses.sort_unstable();
        witnesses.dedup();

        witnesses
    }
}

fn conversion_witnesses(conversion: &SelectedConversion) -> Vec<SelectedImplementationWitness> {
    let mut witnesses = Vec::new();

    conversion.visit_targets(|target| match target {
        ConversionTarget::Trait { requirement, witness, .. } => {
            witnesses.push(SelectedImplementationWitness::new(*requirement, *witness))
        }
        ConversionTarget::Composite(_) => {}
        ConversionTarget::Identity
        | ConversionTarget::CallableContract
        | ConversionTarget::NullablePresent
        | ConversionTarget::BuiltInScalar
        | ConversionTarget::CVariadicPromotion
        | ConversionTarget::TraitConstraint { .. } => {}
    });

    witnesses.sort_unstable();
    witnesses.dedup();

    witnesses
}

const fn index_target_matches(target: IndexTarget, source: BoundStructuredExpressionKind) -> bool {
    match source {
        BoundStructuredExpressionKind::ElementIndex => matches!(
            target,
            IndexTarget::ArrayElement
                | IndexTarget::SliceElement
                | IndexTarget::RawElement
                | IndexTarget::Custom { .. }
                | IndexTarget::TraitConstraint { .. }
        ),
        BoundStructuredExpressionKind::SliceIndex => matches!(
            target,
            IndexTarget::ArraySlice
                | IndexTarget::Slice
                | IndexTarget::RawRange
                | IndexTarget::Custom { .. }
                | IndexTarget::TraitConstraint { .. }
        ),
        _ => false,
    }
}
