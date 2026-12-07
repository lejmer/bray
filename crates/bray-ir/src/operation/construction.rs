use std::sync::Arc;

use bray_base::shared_slice;
use bray_bound_tree::{ConstructionInputId, ConstructionTarget};

use crate::MirOperand;

/// The normalized representation built by one aggregate operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirAggregateKind {
    /// A tuple value.
    Tuple,
    /// A fixed array with one operand per element.
    Array,
    /// A fixed array with one repeated-value operand and an extent carried by its result type.
    RepeatedArray,
    /// A bounded half-open range with lower and upper operands.
    Range,
    /// The present state of a nullable value.
    NullablePresent,
}

/// One aggregate construction with operands in evaluation order.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirAggregate {
    kind: MirAggregateKind,
    pub(crate) operands: Arc<[MirOperand]>,
}

impl MirAggregate {
    /// Creates one normalized aggregate construction.
    pub fn new(kind: MirAggregateKind, operands: impl IntoIterator<Item = MirOperand>) -> Self {
        Self { kind, operands: shared_slice(operands) }
    }

    /// Returns the aggregate representation.
    pub const fn kind(&self) -> MirAggregateKind {
        self.kind
    }

    /// Returns aggregate operands in evaluation order.
    pub fn operands(&self) -> &[MirOperand] {
        &self.operands
    }
}

/// One supplied or defaulted input of a normalized construction operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirConstructionInput {
    input: ConstructionInputId,
    ordinal: u32,
    pub(crate) value: MirOperand,
}

impl MirConstructionInput {
    /// Retains an evaluated input whose default and failure handling are already explicit.
    pub const fn new(input: ConstructionInputId, ordinal: u32, value: MirOperand) -> Self {
        Self { input, ordinal, value }
    }

    /// Returns the initialized field or parameter.
    pub const fn input(&self) -> ConstructionInputId {
        self.input
    }

    /// Returns the input's declaration-order ordinal.
    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// Returns the evaluated input transferred by construction.
    pub const fn value(&self) -> &MirOperand {
        &self.value
    }
}

/// One normalized struct, union-variant, or type-form construction.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirConstruction {
    target: ConstructionTarget,
    pub(crate) inputs: Arc<[MirConstructionInput]>,
}

impl MirConstruction {
    /// Creates one construction from its checked target and ordered inputs.
    pub fn new(target: ConstructionTarget, inputs: impl IntoIterator<Item = MirConstructionInput>) -> Self {
        Self { target, inputs: shared_slice(inputs) }
    }

    /// Returns the exact construction target.
    pub const fn target(&self) -> ConstructionTarget {
        self.target
    }

    /// Returns evaluated inputs in their source and default evaluation order.
    pub fn inputs(&self) -> &[MirConstructionInput] {
        &self.inputs
    }
}
