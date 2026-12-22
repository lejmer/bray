use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirUnit};
use bray_symbols::{AnySymbolId, BorrowKind, ConstantTermId, PredicateDomain, SemanticValueStore, TypeId};

/// What the declarations of types require of every value, for each type that requires something.
pub type TypeRequirements = BTreeMap<TypeId, TypeRequirement>;

/// What is true of every value of one type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypeRequirement {
    /// The declaration with the clauses. For a type that only its traits say something about, the first of the traits.
    pub declaration: AnySymbolId,
    /// The ordinary conditions, over the value as their only input, and the conditions about the thread that the value
    /// lives on. `None` is one that has no form that a body can read, so nothing proves it.
    pub conditions: Vec<Option<ConstantTermId>>,
    /// The conditions with a trusted part, in the same form. Only trusted evidence proves them.
    pub trusted: Vec<Option<ConstantTermId>>,
    /// The conditions of the traits that the type is known to implement. The check of the implementation proves them, so
    /// a body only relies on them.
    pub implied: Vec<ConstantTermId>,
    /// The conditions of those traits that have a trusted part.
    pub implied_trusted: Vec<ConstantTermId>,
    /// The traits with the implied conditions.
    pub traits: Vec<AnySymbolId>,
}

impl TypeRequirement {
    /// Returns every declaration that states some of the conditions.
    pub fn declarations(&self) -> impl Iterator<Item = AnySymbolId> {
        std::iter::once(self.declaration).chain(self.traits.iter().copied())
    }

    /// Returns the conditions of a domain that a body has to prove of the values that it creates or changes. The
    /// conditions about the thread count as ordinary ones.
    pub fn of(&self, domain: PredicateDomain) -> &[Option<ConstantTermId>] {
        match domain {
            PredicateDomain::Value => &self.conditions,
            PredicateDomain::Trusted => &self.trusted,
            PredicateDomain::Storage | PredicateDomain::Execution => &[],
        }
    }

    /// Returns the ordinary conditions that a body can rely on.
    pub fn known(&self) -> impl Iterator<Item = ConstantTermId> {
        self.conditions.iter().flatten().chain(&self.implied).copied()
    }

    /// Returns the conditions with a trusted part that a body can rely on.
    pub fn known_trusted(&self) -> impl Iterator<Item = ConstantTermId> {
        self.trusted.iter().flatten().chain(&self.implied_trusted).copied()
    }
}

/// Returns the types of the values that a body creates or whose parts it may change itself. Only such a value can stop
/// satisfying what its type requires.
pub fn changed_types(unit: &MirUnit, values: &SemanticValueStore) -> BTreeSet<TypeId> {
    let mut changed = BTreeSet::new();

    let mut visit = |storage: MirStorageId, projections: &[MirProjection], effect: MirPlaceEffect| {
        let changes = !matches!(
            effect,
            MirPlaceEffect::Read
                | MirPlaceEffect::Measure
                | MirPlaceEffect::End
                | MirPlaceEffect::Borrow(BorrowKind::Shared)
        );

        let Some((_, around)) = projections.split_last().filter(|_| changes) else {
            return;
        };

        let storage = unit.storage(storage).expect("an effect is on storage of its body");

        changed.extend(
            std::iter::once(storage.ty())
                .chain(around.iter().map(MirProjection::result_type))
                .map(|ty| values.unborrowed_type(ty)),
        );
    };

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);
    }

    let created = unit
        .operations()
        .iter()
        .filter(|operation| matches!(operation.kind(), MirOperationKind::Construct(_)))
        .filter_map(|operation| unit.value(operation.result()?));

    changed.extend(created.map(|value| value.ty()));

    changed
}
