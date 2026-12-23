use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirOperand, MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind};
use bray_symbols::{AccessPathStep, TypeData, TypeId};

use crate::flow::dataflow::BodyLocation;
use crate::flow::escapes::EntryPaths;
use crate::flow::known::find::BodyPremises;
use crate::flow::loans::{LoanId, LoanOrigin, Loans};
use crate::flow::parts::typed_component;
use crate::flow::terms::{BodyTerms, BodyValueName};
use crate::execution_guarantees::parts::overlay;
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// A place that an input of a call names, by the storage of the body that the way to it starts from.
pub(super) struct NamedStorage {
    pub(super) storage: MirStorageId,
    /// The steps from the storage to the place. A part that no clause can name counts as an element.
    pub(super) steps: Vec<AccessPathStep>,
    /// How many of the steps lead through the last reference or raw pointer. The steps after them stay in the storage there
    /// and in what it owns through boxes.
    pub(super) behind: usize,
    /// Whether the place is memory that a value owns through a box.
    pub(super) is_owned: bool,
}

impl NamedStorage {
    /// Whether the place lies behind a reference or a raw pointer, and not in the storage itself.
    pub(super) const fn is_behind(&self) -> bool {
        self.behind > 0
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
    /// The types of the parts that the body selects, by the type that has each part.
    parts: HashMap<(TypeId, StorageProjection), TypeId>,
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
            parts: selected_parts(premises),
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
        let mut way = WayBack::default();

        if self.loans().is_raw_pointer(self.type_of(operand)) {
            way.leave_reference();
        }

        loop {
            name = match name.kind() {
                K::Projection(part, whole) => {
                    self.step_back(*part, whole, &mut way);

                    whole
                }
                K::Element(whole, _) => {
                    self.step_back(StorageProjection::AnyElement, whole, &mut way);

                    whole
                }
                // A slice is where the elements themselves lie, also when they are references.
                K::Slice { sequence: whole, .. } => {
                    way.steps.push(AccessPathStep::Element);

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
                        way.leave_reference();
                    }

                    return Some(way.from(storage));
                }
                _ => return None,
            };
        }
    }

    /// Adds the steps to a part of a value, from the last one to the first one. A part that the body doesn't select itself
    /// may be a reference.
    fn step_back(&self, part: StorageProjection, whole: &ExecutionCondition, way: &mut WayBack) {
        let is_value = part.is_raw_place()
            || self
                .part_type(part, whole)
                .is_some_and(|ty| !matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. }));

        if !is_value {
            way.leave_reference();
        }

        match part {
            StorageProjection::ProductField(field) => way.steps.push(AccessPathStep::Field(field)),
            StorageProjection::TupleElement(position) => way.steps.push(AccessPathStep::TupleElement(position)),
            StorageProjection::AddressTarget => way.leave_reference(),
            StorageProjection::OwnedTarget => way.leave_box(),
            _ => way.steps.push(AccessPathStep::Element),
        }

        // The elements that a raw pointer addresses lie behind it too.
        if part.is_raw_place() && part != StorageProjection::AddressTarget {
            way.leave_reference();
        }
    }

    /// Returns the type of a part of what a term stands for, when the body shows it.
    fn part_type(&self, part: StorageProjection, whole: &ExecutionCondition) -> Option<TypeId> {
        let constants = self.premises.constants;

        let owner = self.premises.groups.types().type_of(whole).or_else(|| match whole.kind() {
            K::Projection(part, whole) => self.part_type(*part, whole),
            _ => None,
        })?;

        let owner = constants.unborrowed_type(owner);

        match constants.type_data(owner) {
            TypeData::OwnedIndirection { target, .. } if part == StorageProjection::OwnedTarget => Some(*target),
            _ => self.parts.get(&(owner, part)).copied(),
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

/// The way from a place back to the storage of the body where it starts.
#[derive(Default)]
struct WayBack {
    /// The steps so far, from the last one to the first one.
    steps: Vec<AccessPathStep>,
    /// How many of them come after the last reference or raw pointer on the way.
    within: Option<usize>,
    /// Whether one of those leads into a box.
    is_owned: bool,
}

impl WayBack {
    fn leave_reference(&mut self) {
        self.within.get_or_insert(self.steps.len());
        self.steps.push(AccessPathStep::Target);
    }

    fn leave_box(&mut self) {
        self.is_owned |= self.within.is_none();
        self.steps.push(AccessPathStep::Target);
    }

    fn from(mut self, storage: MirStorageId) -> NamedStorage {
        self.steps.reverse();

        NamedStorage {
            storage,
            behind: self.within.map_or(0, |within| self.steps.len() - within),
            steps: self.steps,
            is_owned: self.is_owned,
        }
    }
}

/// Returns the types of the parts that a body selects, by the type that has each part.
fn selected_parts(premises: &BodyPremises<'_>) -> HashMap<(TypeId, StorageProjection), TypeId> {
    let mut parts = HashMap::new();

    let mut visit = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
        for projection in projections {
            if let Some(part) = typed_component(projection.kind()) {
                parts.insert((projection.source_type(), part), projection.result_type());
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

    parts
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
