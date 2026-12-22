use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperand, MirStorageId, MirStorageKind};
use bray_symbols::{TypeData, TypeId};

use crate::body::dataflow::BodyLocation;
use crate::body::known::find::BodyPremises;
use crate::body::loans::{LoanId, LoanOrigin, Loans};
use crate::execution_guarantees::parts::{overlay, part_of};
use crate::body::terms::{BodyTerms, BodyValueName};
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// The storage of the body that an input names.
pub(super) struct NamedStorage {
    pub(super) storage: MirStorageId,
    /// Whether it lies behind the reference or the raw pointer that the storage holds.
    pub(super) is_behind: bool,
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
}

impl<'a, 'body> Isolations<'a, 'body> {
    pub(super) fn new(premises: &'a BodyPremises<'body>) -> Self {
        Self {
            premises,
            names: premises.terms.of_storage(premises.groups.types()),
        }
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

    /// Returns the term that names the target of a reference or a raw pointer.
    pub(super) fn target_name(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        let ty = self.type_of(operand);
        let term = self.place_terms(ty).observed_at(location, operand);

        if self.loans().is_raw_pointer(ty) {
            part_of(&term, StorageProjection::AddressTarget)
        } else {
            // The term of a reference stands for its target.
            term
        }
    }

    /// Returns the storage of the body that holds a place, or that holds the reference that leads to it.
    pub(super) fn named_storage(&self, name: ExecutionCondition) -> Option<NamedStorage> {
        let mut name = overlay(&name).0.clone();
        let mut pointers = 0;

        loop {
            name = match name.kind() {
                K::Projection(StorageProjection::OwnedTarget, _) => return None,
                K::Projection(part, whole) => {
                    pointers += usize::from(part.is_raw_place());

                    whole.as_ref().clone()
                }
                K::Element(whole, _) | K::Slice { sequence: whole, .. } | K::Constructed(whole, _) => {
                    whole.as_ref().clone()
                }
                K::BodyValue(BodyValueName::Entry(path), _) => {
                    let place = self.premises.facts.move_paths().place(self.premises.unit.unit(), *path);

                    if !place.projections().is_empty() {
                        return None;
                    }

                    let storage = place.storage();
                    let ty = self.storage_type(storage);
                    let is_reference = matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. });

                    return match (is_reference, pointers) {
                        (true, 0) => Some(NamedStorage { storage, is_behind: true }),
                        (false, 0) => Some(NamedStorage { storage, is_behind: false }),
                        (false, 1) if self.loans().is_raw_pointer(ty) => {
                            Some(NamedStorage { storage, is_behind: true })
                        }
                        _ => None,
                    };
                }
                _ => return None,
            };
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
        self.premises
            .unit
            .operand_type(operand)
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

/// Whether a loan was made from the reference that an input holds. The body keeps the input in `storage`, when it uses
/// it.
pub(super) fn leads_behind(loans: &Loans<'_>, loan: LoanId, storage: Option<MirStorageId>, position: u32) -> bool {
    let loan = loans.loan(loan);

    match loan.origin() {
        LoanOrigin::Lent(at) => at == position,
        LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => Some(loan.place().storage()) == storage,
        LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Static => false,
    }
}
