use hashbrown::{HashMap, HashSet};

use bray_ir::{
    MirBinaryOperator, MirBlockId, MirOperand, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirStorageId, MirStorageKind, MirUnit, MirValueId,
};
use bray_symbols::BorrowKind;

use super::{for_each_effect, index_storage, indexes, steps};
use crate::body::paths::{MovePaths, PathStep};

/// How a body calculated an index. Two equal sources give the same index for as long as nothing that they read changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct IndexSource {
    term: Term,
    reads: Vec<MirStorageId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Term {
    Constant(MirOperand),
    Place(MirStorageId, Vec<Step>),
    Binary(MirBinaryOperator, Box<(Self, Self)>),
}

/// One step to a place that an index was read from.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Step {
    Fixed(MirProjection),
    /// An element at a run-time index.
    Element(Term),
}

impl IndexSource {
    /// Returns the source of an index that stands for itself.
    fn itself(index: MirStorageId) -> Self {
        Self {
            term: Term::Place(index, Vec::new()),
            reads: vec![index],
        }
    }

    pub(super) fn reads(&self, storage: MirStorageId) -> bool {
        self.reads.contains(&storage)
    }
}

/// Returns how each index into the given storages was calculated. An index stands for itself when the body calculated it
/// in more than one place, over paths that meet or from a static, which other code can change. An index that something can
/// change through a borrow has no source.
pub(super) fn index_sources(
    unit: &MirUnit,
    paths: &MovePaths,
    losing: &HashSet<MirStorageId>,
) -> HashMap<MirStorageId, IndexSource> {
    let mut used = HashSet::new();
    let mut borrowed = HashSet::new();
    let mut writes = HashMap::<_, usize>::new();

    for_each_effect(unit, |storage, projections, effect| {
        let (storage, projections) = paths.named(storage, projections);

        if losing.contains(&storage) {
            used.extend(indexes(&projections));
        }

        match effect {
            MirPlaceEffect::Borrow(BorrowKind::Mutable) => {
                borrowed.insert(storage);
            }
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign => *writes.entry(storage).or_default() += 1,
            _ => {}
        }
    });

    let mut sources = used
        .iter()
        .map(|index| (*index, IndexSource::itself(*index)))
        .collect::<HashMap<_, _>>();

    if used.is_empty() {
        return sources;
    }

    let before = only_predecessors(unit);
    let mut ends = HashMap::<MirBlockId, Calculated>::new();

    for block in unit.blocks() {
        let mut calculated = before
            .get(&block.id())
            .copied()
            .flatten()
            .and_then(|before| ends.get(&before))
            .cloned()
            .unwrap_or_default();

        for operation in block.operations() {
            let operation = unit.operation(*operation).expect("a block lists operations of its body");

            let source = calculated.source(unit, operation.kind());

            operation.kind().for_each_place_effect(|storage, projections, effect| {
                calculated.apply(paths.named(storage, projections).0, effect);
            });

            let Some(source) = source else {
                continue;
            };

            if let Some(result) = operation.result() {
                calculated.values.insert(result, source);
            } else if let MirOperationKind::Store { destination, .. } = operation.kind()
                && destination.projections().is_empty()
                && writes.get(&destination.storage()) == Some(&1)
                && !borrowed.contains(&destination.storage())
            {
                if used.contains(&destination.storage()) {
                    sources.insert(destination.storage(), source.clone());
                }

                calculated.storages.insert(destination.storage(), source);
            }
        }

        let terminator = block.terminator().kind();

        let mut apply = |storage, projections: &[MirProjection], effect| {
            calculated.apply(paths.named(storage, projections).0, effect);
        };

        terminator.for_each_place_effect(&mut apply);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut apply));

        ends.insert(block.id(), calculated);
    }

    sources.retain(|index, source| {
        !borrowed.contains(index) && !source.reads.iter().any(|storage| borrowed.contains(storage))
    });

    sources
}

/// Returns the block before each block that only one edge leads to.
fn only_predecessors(unit: &MirUnit) -> HashMap<MirBlockId, Option<MirBlockId>> {
    let mut before = HashMap::new();

    for block in unit.blocks() {
        block.terminator().kind().for_each_successor(|successor| {
            before
                .entry(successor)
                .and_modify(|before| *before = None)
                .or_insert(Some(block.id()));
        });
    }

    before
}

/// What the way to a point of the body calculated from storages that kept their values.
#[derive(Clone, Default)]
struct Calculated {
    values: HashMap<MirValueId, IndexSource>,
    storages: HashMap<MirStorageId, IndexSource>,
}

impl Calculated {
    fn apply(&mut self, storage: MirStorageId, effect: MirPlaceEffect) {
        if !matches!(
            effect,
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::Update
        ) {
            return;
        }

        self.storages.remove(&storage);
        self.values.retain(|_, source| !source.reads(storage));
        self.storages.retain(|_, source| !source.reads(storage));
    }

    /// Returns how an operation calculates its result or the value that it stores.
    fn source(&self, unit: &MirUnit, kind: &MirOperationKind) -> Option<IndexSource> {
        match kind {
            MirOperationKind::Store { value, .. } => self.operand(unit, value),
            MirOperationKind::Binary { operator, left, right } => {
                let left = self.operand(unit, left)?;
                let right = self.operand(unit, right)?;

                Some(IndexSource {
                    term: Term::Binary(*operator, Box::new((left.term, right.term))),
                    reads: [left.reads, right.reads].concat(),
                })
            }
            _ => None,
        }
    }

    fn operand(&self, unit: &MirUnit, operand: &MirOperand) -> Option<IndexSource> {
        match operand {
            MirOperand::Value(value) => self.values.get(value).cloned(),
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } => Some(IndexSource {
                term: Term::Constant(operand.clone()),
                reads: Vec::new(),
            }),
            MirOperand::Copy(place) | MirOperand::Move(place) => self.place(unit, place),
            _ => None,
        }
    }

    fn place(&self, unit: &MirUnit, place: &MirPlace) -> Option<IndexSource> {
        let storage = unit.storage(place.storage()).expect("a place starts in a storage of its body");

        if is_static(storage.kind()) {
            return None;
        }

        // Lowering copies operands to temporaries, so two equal calculations read different ones.
        if place.projections().is_empty()
            && matches!(storage.kind(), MirStorageKind::Temporary)
            && let Some(source) = self.storages.get(&place.storage())
        {
            return Some(source.clone());
        }

        let mut reads = vec![place.storage()];
        let mut path = Vec::with_capacity(place.projections().len());

        for (projection, step) in place.projections().iter().zip(steps(place.projections())?) {
            path.push(match projection.kind() {
                MirProjectionKind::Index(index) if step == PathStep::Elements => {
                    let source = self.storages.get(&index_storage(index)?)?;

                    reads.extend(&source.reads);

                    Step::Element(source.term.clone())
                }
                _ if step == PathStep::Elements => return None,
                _ => Step::Fixed(projection.clone()),
            });
        }

        Some(IndexSource { term: Term::Place(place.storage(), path), reads })
    }
}

const fn is_static(kind: &MirStorageKind) -> bool {
    matches!(kind, MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
}
