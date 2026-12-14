//! What gets smaller from one call to the next.

use std::collections::BTreeSet;

use bray_bound_tree::{BoundSourceAnchor, StorageProjection};
use bray_ir::{MirPlace, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind, MirUnit};
use bray_symbols::{SemanticValueStore, TypeData, TypeId};

use crate::body::dataflow::BodyLocation;
use crate::body::parts::component;

/// Something about the inputs of a declaration that can't get smaller forever.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct InputSize {
    /// The position of the input, from a receiver on.
    pub(in crate::body) input: u32,
    /// The parts that lead from the input to what is measured. A borrowed input stands for what it leads to.
    pub(in crate::body) parts: Box<[StorageProjection]>,
    pub(in crate::body) kind: SizeKind,
}

/// How a value is measured.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::body) enum SizeKind {
    /// By an unsigned integer of this type.
    Amount(TypeId),
    /// By the length of a slice of this type.
    Length(TypeId),
    /// By everything it contains, which is more than any of its parts contains.
    Contents,
}

/// Returns the sizes of the inputs of a body: what each input contains, and the unsigned integers and the slices in the
/// inputs that the body names.
pub fn input_sizes(
    unit: &MirUnit,
    constants: &SemanticValueStore,
    is_unsigned: &dyn Fn(TypeId) -> bool,
) -> Vec<InputSize> {
    let mut sizes = BTreeSet::new();

    let mut add = |input, parts: &[StorageProjection], ty| {
        let kind = if is_unsigned(ty) {
            SizeKind::Amount(ty)
        } else if matches!(constants.type_data(ty), TypeData::Slice(_)) {
            SizeKind::Length(ty)
        } else {
            return;
        };

        sizes.insert(InputSize { input, parts: parts.into(), kind });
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

        let ty = constants.unborrowed_type(storage.ty());

        add(*position, &[], ty);

        contents.push(InputSize {
            input: *position,
            parts: Box::default(),
            kind: SizeKind::Contents,
        });
    }

    sizes.into_iter().chain(contents).collect()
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
