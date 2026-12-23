use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet};

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirOperand, MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind};
use bray_symbols::{AccessPathStep, TypeData, TypeId};

use crate::body::dataflow::BodyLocation;
use crate::body::escapes::EntryPaths;
use crate::body::known::find::BodyPremises;
use crate::body::loans::{LoanId, LoanOrigin, Loans};
use crate::body::parts::typed_component;
use crate::body::terms::{BodyTerms, BodyValueName};
use crate::execution_guarantees::parts::overlay;
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// A place that an input of a call names, by the storage of the body that the way to it starts from.
pub(super) struct NamedStorage {
    pub(super) storage: MirStorageId,
    /// The steps from the storage to the place. A part that no clause can name counts as an element.
    pub(super) steps: Vec<AccessPathStep>,
}

impl NamedStorage {
    /// Whether the place lies behind a reference or a raw pointer, and not in the storage itself.
    pub(super) fn is_behind(&self) -> bool {
        self.steps.contains(&AccessPathStep::Target)
    }
}

/// Decides whether storage is isolated from what a value reaches.
///
/// The loans of a value don't tell where else it may lead, because a value from a function that got no borrow has none.
/// So the storage itself needs a name in the body, and has to be storage that nothing without a loan can point into:
/// storage of the body, or what an exclusive borrow of an input leads to. Otherwise only the body's own declaration and
/// the calls that it makes can say it.
pub(super) struct Isolations<'a, 'body> {
    pub(super) premises: &'a BodyPremises<'body>,
    /// The terms that name storage.
    pub(super) names: BodyTerms<'body>,
    /// The parts that the body selects and that aren't references, by the type that has each part.
    values: HashSet<(TypeId, StorageProjection)>,
    /// Whether an operation of the body can give it a reference to where a raw pointer leads.
    pub(super) gets_address_targets: OnceCell<bool>,
    /// The only paths that count, when not all of them do.
    pub(super) paths: Option<&'a EntryPaths>,
}

impl<'a, 'body> Isolations<'a, 'body> {
    pub(super) fn new(premises: &'a BodyPremises<'body>, paths: Option<&'a EntryPaths>) -> Self {
        Self {
            premises,
            names: premises.terms.of_storage(premises.groups.types()),
            values: selected_values(premises),
            gets_address_targets: OnceCell::new(),
            paths,
        }
    }

    /// Whether control can get to a block on the paths that count.
    pub(super) fn is_reached(&self, block: MirBlockId) -> bool {
        !self.unreached().contains(&block)
    }

    /// Returns the blocks that the paths that matter don't get to.
    pub(super) fn unreached(&self) -> &BTreeSet<MirBlockId> {
        static NONE: BTreeSet<MirBlockId> = BTreeSet::new();

        self.paths.map_or(&NONE, |paths| &paths.unreached)
    }

    pub(super) const fn loans(&self) -> &'body Loans<'body> {
        self.premises.terms.loans()
    }

    /// Returns the terms that tell apart the places that references or raw pointers of a type lead to. An address is a
    /// value, and the terms of storage don't name what a copied value contains.
    pub(super) fn place_terms(&self, ty: TypeId) -> &BodyTerms<'body> {
        if self.loans().is_raw_pointer(ty) {
            self.premises.terms
        } else {
            &self.names
        }
    }

    /// Returns the term that names the target of a reference. A raw pointer keeps its own term, because no term names what
    /// it leads to.
    pub(super) fn target_name(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        let ty = self.type_of(operand);
        let terms = self.place_terms(ty);
        let term = terms.observed_at(location, operand);

        if self.loans().is_raw_pointer(ty) {
            term
        } else {
            // The term of a reference stands for its target.
            self.premises.sliced(&term, terms).unwrap_or(term)
        }
    }

    /// Returns the way to the target of an operand from the storage of the body where it starts, when `name` is the term
    /// that names the target.
    pub(super) fn named_storage(&self, operand: &MirOperand, name: &ExecutionCondition) -> Option<NamedStorage> {
        let mut name = overlay(name).0;
        let mut steps = Vec::new();

        if self.loans().is_raw_pointer(self.type_of(operand)) {
            steps.push(AccessPathStep::Target);
        }

        loop {
            name = match name.kind() {
                K::Projection(StorageProjection::OwnedTarget, _) => return None,
                K::Projection(part, whole) => {
                    self.step_back(*part, whole, &mut steps);

                    whole
                }
                K::Element(whole, _) => {
                    self.step_back(StorageProjection::AnyElement, whole, &mut steps);

                    whole
                }
                // A slice is where the elements themselves lie, also when they are references.
                K::Slice { sequence: whole, .. } => {
                    steps.push(AccessPathStep::Element);

                    whole
                }
                K::Constructed(whole, _) => whole,
                K::BodyValue(BodyValueName::Entry(path), _) => {
                    let place = self.premises.facts.move_paths().place(self.premises.unit.unit(), *path);

                    if !place.projections().is_empty() {
                        return None;
                    }

                    let storage = place.storage();

                    // The term of a reference stands for its target.
                    if matches!(
                        self.premises.constants.type_data(self.storage_type(storage)),
                        TypeData::Borrow { .. }
                    ) {
                        steps.push(AccessPathStep::Target);
                    }

                    steps.reverse();

                    return Some(NamedStorage { storage, steps });
                }
                _ => return None,
            };
        }
    }

    /// Adds the steps to a part of a value, from the last one to the first one. A part that the body doesn't select itself
    /// may be a reference.
    fn step_back(&self, part: StorageProjection, whole: &ExecutionCondition, steps: &mut Vec<AccessPathStep>) {
        let owner = self.premises.groups.types().type_of(whole);

        let is_value = part.is_raw_place()
            || owner.is_some_and(|owner| self.values.contains(&(self.premises.constants.unborrowed_type(owner), part)));

        if !is_value {
            steps.push(AccessPathStep::Target);
        }

        steps.push(match part {
            StorageProjection::ProductField(field) => AccessPathStep::Field(field),
            StorageProjection::TupleElement(position) => AccessPathStep::TupleElement(position),
            StorageProjection::AddressTarget => AccessPathStep::Target,
            _ => AccessPathStep::Element,
        });

        // The elements that a raw pointer addresses lie behind it too.
        if part.is_raw_place() && part != StorageProjection::AddressTarget {
            steps.push(AccessPathStep::Target);
        }
    }

    pub(super) fn input_position(&self, storage: MirStorageId) -> Option<u32> {
        let storage = self
            .premises
            .unit
            .storage(storage)
            .expect("a named storage belongs to its body");

        match storage.kind() {
            MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position) => Some(*position),
            _ => None,
        }
    }

    /// Returns the storage where the body keeps the input at a position. It has none for an input that it never uses.
    pub(super) fn input_storage(&self, position: u32) -> Option<MirStorageId> {
        self.premises
            .unit
            .storages_with_ids()
            .map(|(storage, _)| storage)
            .find(|storage| self.input_position(*storage) == Some(position))
    }

    pub(super) fn storage_type(&self, storage: MirStorageId) -> TypeId {
        self.premises
            .unit
            .storage(storage)
            .expect("a named storage belongs to its body")
            .ty()
    }

    pub(super) fn type_of(&self, operand: &MirOperand) -> TypeId {
        self.loans()
            .given_type(self.premises.unit, operand)
            .expect("an argument of a call belongs to its body")
    }

    /// Returns the type of what a reference or a raw pointer leads to.
    pub(super) fn target_type(&self, ty: TypeId) -> Option<TypeId> {
        match self.premises.constants.type_data(ty) {
            TypeData::Borrow { target, .. } => Some(*target),
            _ => (self.loans().rules.raw_pointer_target)(ty),
        }
    }
}

/// Returns the parts that a body selects and that aren't references, by the type that has each part.
fn selected_values(premises: &BodyPremises<'_>) -> HashSet<(TypeId, StorageProjection)> {
    let mut values = HashSet::new();

    let mut visit = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
        for projection in projections {
            let is_reference =
                matches!(premises.constants.type_data(projection.result_type()), TypeData::Borrow { .. });

            if let Some(part) = typed_component(projection.kind()).filter(|_| !is_reference) {
                values.insert((projection.source_type(), part));
            }
        }
    };

    for block in premises.facts.order() {
        let block = premises.block(*block);

        for operation in block.operations() {
            premises.operation(*operation).kind().for_each_place_effect(&mut visit);
        }

        block.terminator().kind().for_each_place_effect(&mut visit);
    }

    values
}

/// Whether a loan was made from the reference that an input holds. The body keeps the input in `storage`, when it uses
/// it.
pub(super) fn leads_behind(loans: &Loans<'_>, loan: LoanId, storage: Option<MirStorageId>, position: u32) -> bool {
    let loan = loans.loan(loan);

    match loan.origin() {
        LoanOrigin::Lent(at) => at == position,
        LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => Some(loan.place().storage()) == storage,
        LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Static | LoanOrigin::Outside { .. } => false,
    }
}
