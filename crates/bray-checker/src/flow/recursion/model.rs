//! What gets smaller from one call to the next.

use std::collections::BTreeSet;

use bray_bound_tree::StorageProjection;
use bray_compiler_known::IntegerRepresentation;
use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirBinaryOperator, MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirUnit,
};
use bray_symbols::{
    CallImplementation, CallableInstanceData, ConstantValueId, SemanticValueStore, SizeChange, TypeData, TypeId,
};

use crate::ExecutionCondition;
use crate::flow::callees::ConstantCallee;
use crate::flow::dataflow::BodyLocation;
use crate::flow::parts::component;
use crate::execution_guarantees::ExecutionCallResult;

/// Something about the inputs of a declaration that can't get smaller forever.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputSize {
    /// A number that is never negative.
    Amount(InputNumber),
    /// How far one number is below another one. It can only get smaller a limited number of times while `from <= to`
    /// holds.
    Distance {
        from: InputNumber,
        to: InputNumber,
    },
    /// Everything that the input at a position contains, which is more than any of its parts contains.
    Contents(u32),
}

/// An integer that the inputs of a declaration say, or one that the declaration compares them with.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct InputNumber {
    pub(in crate::flow) representation: IntegerRepresentation,
    pub(in crate::flow) value: NumberValue,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::flow) enum NumberValue {
    /// A part of an input.
    Part(InputPart),
    /// The length of a slice of this type.
    Length(InputPart, TypeId),
    Constant(ConstantValueId),
}

/// An input, or a part of it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::flow) struct InputPart {
    /// The position of the input, from a receiver on.
    pub(in crate::flow) input: u32,
    /// The parts that lead from the input to this one. A borrowed input stands for what it leads to.
    pub(in crate::flow) parts: Box<[StorageProjection]>,
}

/// Returns the sizes of the inputs of a body: what each input contains, the numbers in the inputs that the body names and
/// that are never negative, and the distances between those numbers. A distance can also lead to a constant that the body
/// compares something with.
pub fn input_sizes(
    unit: &MirUnit,
    constants: &SemanticValueStore,
    representation: &dyn Fn(TypeId) -> Option<IntegerRepresentation>,
) -> Vec<InputSize> {
    let mut numbers = BTreeSet::new();

    let mut add = |input, parts: &[StorageProjection], ty| {
        let part = InputPart { input, parts: parts.into() };

        if let Some(representation) = representation(ty) {
            numbers.insert(InputNumber { representation, value: NumberValue::Part(part) });
            return;
        }

        // A reference to a slice has the length of the slice.
        let ty = constants.unborrowed_type(ty);

        if matches!(constants.type_data(ty), TypeData::Slice(_)) {
            numbers.insert(InputNumber {
                representation: IntegerRepresentation::TargetUnsigned,
                value: NumberValue::Length(part, ty),
            });
        }
    };

    let input = |storage: MirStorageId| match unit.storage(storage)?.kind() {
        MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position) => Some(*position),
        _ => None,
    };

    let mut visit = |storage, projections: &[MirProjection], _| {
        let Some(input) = input(storage) else {
            return;
        };

        let mut parts = Vec::new();

        for (depth, projection) in projections.iter().enumerate() {
            // A borrowed input stands for what it leads to.
            if depth > 0 || *projection.kind() != MirProjectionKind::Dereference {
                let Some(part) = component(projection.kind()) else {
                    return;
                };

                parts.push(part);
            }

            add(input, &parts, projection.result_type());
        }
    };

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    let mut contents = Vec::new();

    for (_, storage) in unit.storages_with_ids() {
        let (MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) = storage.kind() else {
            continue;
        };

        add(*position, &[], constants.unborrowed_type(storage.ty()));

        contents.push(InputSize::Contents(*position));
    }

    let amounts = numbers
        .iter()
        .filter(|number| number.is_unsigned())
        .cloned()
        .map(InputSize::Amount)
        .collect::<Vec<_>>();

    numbers.extend(compared_constants(unit, representation));

    amounts.into_iter().chain(distances(&numbers)).chain(contents).collect()
}

/// Returns the constants that a body compares something with.
fn compared_constants(
    unit: &MirUnit,
    representation: &dyn Fn(TypeId) -> Option<IntegerRepresentation>,
) -> Vec<InputNumber> {
    let mut found = Vec::new();

    for operation in unit.operations() {
        let MirOperationKind::Binary { operator, left, right } = operation.kind() else {
            continue;
        };

        let compares = matches!(
            operator,
            MirBinaryOperator::Equal
                | MirBinaryOperator::NotEqual
                | MirBinaryOperator::LessThan
                | MirBinaryOperator::LessThanOrEqual
                | MirBinaryOperator::GreaterThan
                | MirBinaryOperator::GreaterThanOrEqual
        );

        if !compares {
            continue;
        }

        for operand in [left, right] {
            if let MirOperand::Constant { value, ty } = operand
                && let Some(representation) = representation(*ty)
            {
                found.push(InputNumber {
                    representation,
                    value: NumberValue::Constant(*value),
                });
            }
        }
    }

    found
}

/// Returns the distances between some numbers of the same type. One of the two comes from an input, and a constant below
/// an amount says no more than the amount.
fn distances(numbers: &BTreeSet<InputNumber>) -> Vec<InputSize> {
    let mut distances = Vec::new();

    for from in numbers {
        let starts_constant = matches!(from.value, NumberValue::Constant(_));

        if starts_constant && from.is_unsigned() {
            continue;
        }

        for to in numbers {
            if from != to
                && from.representation == to.representation
                && !(starts_constant && matches!(to.value, NumberValue::Constant(_)))
            {
                distances.push(InputSize::Distance { from: from.clone(), to: to.clone() });
            }
        }
    }

    distances
}

impl InputNumber {
    const fn is_unsigned(&self) -> bool {
        matches!(
            self.representation,
            IntegerRepresentation::Unsigned(_) | IntegerRepresentation::TargetUnsigned
        )
    }
}

/// A call of a declaration that can lead back to the body that makes the call.
#[derive(Clone, Debug)]
pub struct RecursiveCall {
    /// Where the body makes the call.
    pub location: BodyLocation,
    /// The position of the called declaration among those that call each other.
    pub callee: usize,
    /// What the called declaration gets.
    pub with: CalledWith,
}

/// What a called declaration gets as its inputs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CalledWith {
    /// The operands of the operation that makes the call.
    Operands {
        /// Whether the called declaration gets something inside of each operand.
        inside: bool,
    },
    /// A value that ends. It is what the place holds, or something inside of that.
    Ended {
        /// The place whose value ends.
        place: MirPlace,
        /// Whether the called declaration ends something inside of the value.
        inside: bool,
    },
    /// What other code passes on that gets these inputs itself.
    Through {
        /// What the other code gets.
        with: Box<CalledWith>,
        /// How what it passes on compares to that.
        changes: InputChanges,
    },
    /// Nothing is known about the inputs.
    Anything,
}

impl CalledWith {
    /// Whether the called code gets something inside of the values.
    pub(in crate::flow) const fn is_inside(&self) -> bool {
        matches!(self, Self::Operands { inside: true } | Self::Ended { inside: true, .. })
    }
}

/// The function that says how many elements a cursor still returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemainingFunction {
    pub callable: CallableInstanceData,
    pub implementation: CallImplementation,
    /// The type of its result.
    pub result: TypeId,
}

impl RemainingFunction {
    /// Returns the function as something that proofs speak of.
    pub const fn callee(&self) -> ConstantCallee {
        ConstantCallee::Function(self.callable, Some(self.implementation))
    }

    /// Returns what it returns for a cursor.
    pub(in crate::flow) fn call(&self, values: &SemanticValueStore, cursor: ExecutionCondition) -> ExecutionCondition {
        ExecutionCondition::call(
            self.callable,
            Some(self.implementation),
            self.implementation.selected(),
            vec![cursor],
            Some(ExecutionCallResult::new(values, self.result)),
        )
    }

    /// Returns the type of the number.
    pub(in crate::flow) fn count_type(&self, values: &SemanticValueStore) -> TypeId {
        match *values.type_data(self.result) {
            TypeData::Nullable(count) => count,
            _ => self.result,
        }
    }
}

/// How everything that each input of some code contains compares to what each input of other code contains, which leads to
/// the first one.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InputChanges(pub(in crate::flow) Vec<Vec<SizeChange>>);

impl InputChanges {
    /// Returns the changes that an interface states.
    pub fn new(changes: &[std::sync::Arc<[SizeChange]>]) -> Self {
        Self(changes.iter().map(|changes| changes.to_vec()).collect())
    }

    /// Returns the changes as an interface states them.
    pub fn stated(&self) -> std::sync::Arc<[std::sync::Arc<[SizeChange]>]> {
        self.0.iter().map(|changes| changes.as_slice().into()).collect()
    }

    /// Returns inputs about which nothing is known.
    pub const fn unknown() -> Self {
        Self(Vec::new())
    }

    pub(in crate::flow) fn change(&self, input: usize, before: usize) -> SizeChange {
        self.0
            .get(input)
            .and_then(|changes| changes.get(before))
            .copied()
            .unwrap_or(SizeChange::Unknown)
    }

    /// Returns how these inputs compare to those that `earlier` compares the inputs before them to.
    pub fn after(&self, earlier: &Self) -> Self {
        let inputs = earlier.0.iter().map(Vec::len).max().unwrap_or(0);

        Self(
            self.0
                .iter()
                .map(|changes| (0..inputs).map(|before| earlier.best(changes, before)).collect())
                .collect(),
        )
    }

    /// Returns how an input compares to one that comes before these, given how it compares to each of these.
    fn best(&self, changes: &[SizeChange], before: usize) -> SizeChange {
        changes
            .iter()
            .enumerate()
            .map(|(input, change)| change.then(self.change(input, before)))
            .min()
            .unwrap_or(SizeChange::Unknown)
    }

    /// Returns how each size of a callee compares to each size of its caller, as far as everything that the inputs contain
    /// says it.
    pub(in crate::flow) fn of_sizes(&self, caller: &[InputSize], callee: &[InputSize]) -> Vec<Vec<SizeChange>> {
        let position = |size: &InputSize| match size {
            InputSize::Contents(input) => usize::try_from(*input).ok(),
            InputSize::Amount(_) | InputSize::Distance { .. } => None,
        };

        let change = |size, before| match (position(size), position(before)) {
            (Some(size), Some(before)) => self.change(size, before),
            _ => SizeChange::Unknown,
        };

        callee
            .iter()
            .map(|size| caller.iter().map(|before| change(size, before)).collect())
            .collect()
    }

    /// Returns what a part of each input gets.
    pub fn inside(mut self) -> Self {
        for change in self.0.iter_mut().flatten() {
            if *change == SizeChange::NotLarger {
                *change = SizeChange::Smaller;
            }
        }

        self
    }

    /// Keeps the worst of two ways to pass inputs on. Returns whether that is worse than these.
    pub fn join(&mut self, other: &Self) -> bool {
        let mut is_worse = self.0.len() > other.0.len();

        self.0.truncate(other.0.len());

        for (changes, others) in self.0.iter_mut().zip(&other.0) {
            is_worse |= changes.len() > others.len();
            changes.truncate(others.len());

            for (change, other) in changes.iter_mut().zip(others) {
                if other > change {
                    *change = *other;
                    is_worse = true;
                }
            }
        }

        is_worse
    }
}

/// How the sizes of a callee's inputs compare to those of its caller when the caller started.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallSizes {
    pub(in crate::flow) caller: usize,
    pub(in crate::flow) callee: usize,
    pub(in crate::flow) source: Option<SyntaxAnchor>,
    /// For each size of the callee, how it compares to each size of the caller.
    pub(in crate::flow) changes: Vec<Vec<SizeChange>>,
}

impl CallSizes {
    /// Returns a call about whose inputs nothing is known.
    pub const fn unknown(caller: usize, callee: usize, source: Option<SyntaxAnchor>) -> Self {
        Self { caller, callee, source, changes: Vec::new() }
    }

    /// Adds how a further size, which only the declaration itself has, compares to what it was in the caller.
    pub(in crate::flow) fn add_own_size(&mut self, change: SizeChange) {
        let mut changes = vec![SizeChange::Unknown; self.changes.len()];

        changes.push(change);
        self.changes.push(changes);
    }

    /// Returns how many sizes the inputs of the called declaration have.
    pub(in crate::flow) const fn callee_sizes(&self) -> usize {
        self.changes.len()
    }

    /// Returns the position of the declaration that makes the call.
    pub const fn caller(&self) -> usize {
        self.caller
    }

    /// Returns the source of the call, in a body that has source.
    pub const fn source(&self) -> Option<SyntaxAnchor> {
        self.source
    }

    pub(super) fn change(&self, callee: usize, caller: usize) -> SizeChange {
        self.changes
            .get(callee)
            .and_then(|changes| changes.get(caller))
            .copied()
            .unwrap_or(SizeChange::Unknown)
    }
}
