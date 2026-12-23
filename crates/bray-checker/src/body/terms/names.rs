use bray_ir::{MirBlockId, MirOperationId, MirUnitId, MirValueId};
use bray_symbols::{ConstantValueData, ConstantValueId, ConstantValueKind, SemanticValueStore, TypeId};

use crate::body::dataflow::BodyLocation;
use crate::body::paths::MovePathId;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Names a value of one MIR body that the proof rules treat as opaque.
///
/// Each name has one definition that dominates every use of it, so a fact about it holds wherever the place that
/// established the fact dominates. Body names never leave their body.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BodyValueName {
    /// A value an operation or a block parameter defines.
    Value(MirValueId),
    /// What a move path holds when the body starts.
    Entry(MovePathId),
    /// The input at a position, when the body never uses it and has no storage for it.
    Unused(u32),
    /// The index of any one element of a sequence. Nothing is known about it, so what holds for that element holds for
    /// each of them.
    AnyIndex,
    /// What a move path holds after a write whose value the check doesn't follow.
    Written(BodyLocation, MovePathId),
    /// What a move path holds where paths that hold different values meet.
    Joined(MirBlockId, MovePathId),
    /// A borrow of what a move path holds. It names the place and not its contents, which the path's own term says.
    Borrow(MovePathId),
    /// The borrow that an operation makes of a place behind another reference, or of an element at a run-time index. It
    /// names that place and not its contents.
    Reborrow(MirOperationId),
    /// The mutable borrow that an input held when the body moved it to another place. It names the place that the input
    /// leads to and not its contents.
    MovedInput(MovePathId),
    /// A raw pointer to a move path. It names the place and not its contents, as a borrow does.
    Address(MovePathId),
    /// A raw pointer to a place behind a reference. It names the place that an operation borrows, and not its contents.
    ReborrowAddress(MirOperationId),
    /// A value inside the body of a `const` function that the numbered call runs. Only what that body establishes
    /// speaks of it.
    Inside {
        call: u32,
        value: u32,
    },
}

/// Returns a constant as the solver reads it: a boolean as a truth value, anything else as a literal.
pub(in crate::body) fn constant_term(constants: &SemanticValueStore, value: ConstantValueId) -> ExecutionCondition {
    let value = constants.shared_constant_value_data(value);

    match value.kind() {
        ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
        _ => ExecutionCondition::new(ExecutionConditionKind::Literal(value)),
    }
}

/// Returns `none` of a nullable type, behind any borrows of it, as the solver reads it.
pub(in crate::body) fn absent(constants: &SemanticValueStore, nullable: TypeId) -> ExecutionCondition {
    let absent = ConstantValueData::new(constants.unborrowed_type(nullable), ConstantValueKind::NullableAbsent);

    ExecutionCondition::new(ExecutionConditionKind::Literal(std::sync::Arc::new(absent)))
}

/// Returns the name of a borrow, when a term is one.
pub(super) fn borrow_name(term: &ExecutionCondition) -> Option<BodyValueName> {
    match term.kind() {
        ExecutionConditionKind::BodyValue(
            name @ (BodyValueName::Borrow(_) | BodyValueName::Reborrow(_) | BodyValueName::MovedInput(_)),
            _,
        ) => Some(*name),
        _ => None,
    }
}

pub(in crate::body) fn value_id(unit: MirUnitId, index: usize) -> MirValueId {
    MirValueId::from_slot(unit, u32::try_from(index).expect("MIR value slots fit in u32"))
}

pub(super) fn body_value(name: BodyValueName, ty: TypeId) -> ExecutionCondition {
    ExecutionCondition::new(ExecutionConditionKind::BodyValue(name, ty))
}

pub(super) fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
