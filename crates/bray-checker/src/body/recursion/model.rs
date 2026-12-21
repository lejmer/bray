//! What gets smaller from one call to the next.

use std::collections::BTreeSet;

use bray_bound_tree::{BoundSourceAnchor, StorageProjection};
use bray_compiler_known::IntegerRepresentation;
use bray_ir::{
    MirBinaryOperator, MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirUnit,
};
use bray_symbols::{ConstantValueId, SemanticValueStore, TypeData, TypeId};

use crate::body::dataflow::BodyLocation;
use crate::body::parts::component;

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
    pub(in crate::body) representation: IntegerRepresentation,
    pub(in crate::body) value: NumberValue,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::body) enum NumberValue {
    /// A part of an input.
    Part(InputPart),
    /// The length of a slice of this type.
    Length(InputPart, TypeId),
    Constant(ConstantValueId),
}

/// An input, or a part of it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::body) struct InputPart {
    /// The position of the input, from a receiver on.
    pub(in crate::body) input: u32,
    /// The parts that lead from the input to this one. A borrowed input stands for what it leads to.
    pub(in crate::body) parts: Box<[StorageProjection]>,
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
        } else if matches!(constants.type_data(ty), TypeData::Slice(_)) {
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
    Operands,
    /// A value that ends. It is what the place holds, or something inside of that.
    Ended {
        /// The place whose value ends.
        place: MirPlace,
        /// Whether the called declaration ends something inside of the value.
        inside: bool,
    },
    /// Nothing is known about the inputs.
    Anything,
}

/// How the sizes of a callee's inputs compare to those of its caller when the caller started.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallSizes {
    pub(in crate::body) caller: usize,
    pub(in crate::body) callee: usize,
    pub(in crate::body) source: Option<BoundSourceAnchor>,
    /// For each size of the callee, how it compares to each size of the caller.
    pub(in crate::body) changes: Vec<Vec<SizeChange>>,
}

impl CallSizes {
    /// Returns a call about whose inputs nothing is known.
    pub const fn unknown(caller: usize, callee: usize, source: Option<BoundSourceAnchor>) -> Self {
        Self { caller, callee, source, changes: Vec::new() }
    }

    /// Returns the position of the declaration that makes the call.
    pub const fn caller(&self) -> usize {
        self.caller
    }

    /// Returns the source of the call, in a body that has source.
    pub const fn source(&self) -> Option<BoundSourceAnchor> {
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

/// How one size compares to another one. The worst comes last.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::body) enum SizeChange {
    Smaller,
    NotLarger,
    Unknown,
}

impl SizeChange {
    /// Returns how the first size compares to the last one, when `self` compares it to one between them and `next`
    /// compares that one to the last.
    pub(super) const fn then(self, next: Self) -> Self {
        match (self, next) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::NotLarger, Self::NotLarger) => Self::NotLarger,
            _ => Self::Smaller,
        }
    }
}
