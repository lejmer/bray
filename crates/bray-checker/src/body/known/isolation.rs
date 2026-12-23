use bray_bound_tree::{BoundSourceAnchor, StorageProjection};
use bray_ir::{MirOperand, MirOperationId, MirPlace, MirStorageId, MirStorageKind};
use bray_symbols::{BorrowKind, CallableInstanceData, TypeData, TypeId};

use super::find::BodyPremises;
use super::operations::ContractCall;
use crate::body::accesses::source;
use crate::body::apart::{Overlap, overlap_by_shape};
use crate::body::dataflow::BodyLocation;
use crate::body::loans::{EndChanges, LoanId, LoanOrigin, Loans, RequiredIsolation};
use crate::body::terms::{BodyTerms, BodyValueName};
use crate::execution_guarantees::parts::{overlay, part_of};
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// An `isolated(...)` condition of a call that the body doesn't establish.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnprovenIsolation {
    /// Where the body calls.
    pub source: Option<BoundSourceAnchor>,
    /// The declaration that requires the condition.
    pub callable: Option<CallableInstanceData>,
    /// The position of the input whose storage may be reached.
    pub storage: u32,
}

/// The storage of the body that an input names.
struct NamedStorage {
    storage: MirStorageId,
    /// Whether it lies behind the reference or the raw pointer that the storage holds.
    is_behind: bool,
}

/// Decides whether the storage that an argument names is isolated from what another one reaches.
///
/// The loans of a value don't tell where else it may lead, because a value from a function that got no borrow has none.
/// So the storage itself needs a name in the body, and has to be storage that nothing without a loan can point into:
/// storage of the body, or what an exclusive borrow of an input leads to. Otherwise only the body's own declaration can
/// say it.
struct Isolations<'a, 'body> {
    premises: &'a BodyPremises<'body>,
    /// The terms that name storage.
    names: BodyTerms<'body>,
}

impl<'body> BodyPremises<'body> {
    /// Returns the `isolated(...)` conditions of calls that the body doesn't establish.
    pub(in crate::body) fn unproven_isolations(&self) -> Vec<UnprovenIsolation> {
        let mut unproven = Vec::new();
        let mut isolations = None;

        for block in self.facts.order() {
            for id in self.block(*block).operations() {
                let operation = self.operation(*id);

                let Some(declared) = (self.terms.loans().rules.declared)(operation.kind()) else {
                    continue;
                };

                if declared.required.is_empty() {
                    continue;
                }

                let call = ContractCall::of(operation).expect("a call that requires something has a contract");
                let arguments = call.arguments();

                let isolations = isolations.get_or_insert_with(|| Isolations {
                    premises: self,
                    names: self.terms.of_storage(self.groups.types()),
                });

                for required in &declared.required {
                    if !isolations.holds(*id, &arguments, required) {
                        unproven.push(UnprovenIsolation {
                            source: source(self.unit, BodyLocation::Operation(*id)),
                            callable: call.callable(),
                            storage: required.storage,
                        });
                    }
                }
            }
        }

        unproven
    }
}

impl Isolations<'_, '_> {
    fn holds(&self, call: MirOperationId, arguments: &[Option<&MirOperand>], required: &RequiredIsolation) -> bool {
        let argument = |position: u32| {
            usize::try_from(position)
                .ok()
                .and_then(|position| arguments.get(position).copied().flatten())
        };

        let location = BodyLocation::Operation(call);
        let loans = self.premises.terms.loans();

        let from = match required.from {
            None => None,
            Some(position) => match argument(position) {
                Some(from) if !loans.carries_borrows(self.type_of(from)) => return true,
                Some(from) => Some(from),
                None => return false,
            },
        };

        // The storage of an input itself is new in each call, so nothing can point into it yet.
        if required.is_input {
            return true;
        }

        let Some(storage) = argument(required.storage).filter(|_| required.in_target) else {
            return false;
        };

        let Some(target) = self.target_type(self.type_of(storage)) else {
            return false;
        };

        let Some(named) = self.named_storage(self.target_name(location, storage)) else {
            return false;
        };

        let owns_memory = (loans.rules.end_changes)(target) != EndChanges::Nothing;
        let reached = self.names.may_reach(location, from);

        // What owned memory a raw pointer addresses doesn't show in the storage that the pointer was made from.
        let follows_pointers = from.is_none_or(|from| (loans.rules.leads_to_pointers)(self.type_of(from)));

        if !named.is_behind {
            return !(follows_pointers && owns_memory)
                && !self.reaches_place(loans, &reached, named.storage, location, storage);
        }

        // Until a postcondition is evaluated, the declaration may have stored a borrow of what its inputs lead to.
        if self.premises.clauses.completion.is_some() {
            return false;
        }

        let Some(position) = self.input_position(named.storage) else {
            return false;
        };

        let is_exclusive = !follows_pointers
            && matches!(
                self.premises.constants.type_data(self.storage_type(named.storage)),
                TypeData::Borrow { kind: BorrowKind::Mutable, .. }
            )
            && !reached.iter().any(|loan| leads_behind(loans, *loan, named.storage, position));

        is_exclusive
            || from.is_some_and(|from| self.leads_into_body_only(location, from))
            || (!owns_memory || self.is_unchanged(location, storage, position))
                && self.is_declared(location, position, from, &reached)
    }

    /// Whether the body's own declaration says that nothing `from` reaches points into the target of an input.
    fn is_declared(&self, location: BodyLocation, storage: u32, from: Option<&MirOperand>, reached: &[LoanId]) -> bool {
        let Some(declared) = self.premises.terms.loans().rules.body else {
            return false;
        };

        declared
            .required
            .iter()
            .filter(|required| required.whole && required.in_target && required.storage == storage)
            .any(|required| match (required.from, from) {
                (None, None) => reached.is_empty(),
                (Some(position), Some(from)) => {
                    let ty = self.type_of(from);

                    if self.is_flat(ty) {
                        self.named_storage(self.target_name(location, from)).is_some_and(|named| {
                            named.is_behind && self.input_position(named.storage) == Some(position)
                        })
                    } else {
                        self.is_unchanged(location, from, position)
                    }
                }
                _ => false,
            })
    }

    /// Whether a type is a reference or a raw pointer to a value without borrows. What it reaches depends only on where it
    /// points.
    fn is_flat(&self, ty: TypeId) -> bool {
        self.target_type(ty)
            .is_some_and(|target| !self.premises.terms.loans().carries_borrows(target))
    }

    /// Whether an operand only leads to storage of the body, which no input can lead to.
    fn leads_into_body_only(&self, location: BodyLocation, operand: &MirOperand) -> bool {
        self.is_flat(self.type_of(operand))
            && self
                .named_storage(self.target_name(location, operand))
                .is_some_and(|named| !named.is_behind)
    }

    /// Whether an operand is an input of the body and everything that it reaches is as it was when the body started.
    fn is_unchanged(&self, location: BodyLocation, operand: &MirOperand, position: u32) -> bool {
        let unit = self.premises.unit;
        let terms = self.premises.terms;
        let term = terms.observed_at(location, operand);

        let input = unit
            .storages_with_ids()
            .find(|(storage, _)| self.input_position(*storage) == Some(position))
            .map(|(storage, data)| MirOperand::Move(MirPlace::new(storage, [], data.ty())));

        !term.contains_unknown() && input.is_some_and(|input| terms.operand_at_entry(&input) == term)
    }

    /// Whether a loan borrows storage of the body that overlaps what the operand `storage` borrows of it.
    fn reaches_place(
        &self,
        loans: &Loans<'_>,
        reached: &[LoanId],
        named: MirStorageId,
        location: BodyLocation,
        storage: &MirOperand,
    ) -> bool {
        let own = self.names.reached_at(location, storage);

        let places = own
            .iter()
            .filter(|place| place.storage() == named)
            .map(|place| place.projections())
            .collect::<Vec<_>>();

        reached
            .iter()
            .map(|loan| loans.loan(*loan).place())
            .filter(|place| place.storage() == named)
            .any(|reached| {
                places.is_empty()
                    || places
                        .iter()
                        .any(|place| overlap_by_shape(place, reached.projections()) != Overlap::Apart)
            })
    }

    /// Returns the term that names the target of a reference or a raw pointer.
    fn target_name(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        let term = self.names.observed_at(location, operand);

        if self.premises.terms.loans().is_raw_pointer(self.type_of(operand)) {
            part_of(&term, StorageProjection::AddressTarget)
        } else {
            // The term of a reference stands for its target.
            term
        }
    }

    /// Returns the storage of the body that holds a place, or that holds the reference that leads to it.
    fn named_storage(&self, name: ExecutionCondition) -> Option<NamedStorage> {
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
                        (false, 1) if self.premises.terms.loans().is_raw_pointer(ty) => {
                            Some(NamedStorage { storage, is_behind: true })
                        }
                        _ => None,
                    };
                }
                _ => return None,
            };
        }
    }

    fn input_position(&self, storage: MirStorageId) -> Option<u32> {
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

    fn storage_type(&self, storage: MirStorageId) -> TypeId {
        self.premises
            .unit
            .storage(storage)
            .expect("a named storage belongs to its body")
            .ty()
    }

    fn type_of(&self, operand: &MirOperand) -> TypeId {
        self.premises
            .unit
            .operand_type(operand)
            .expect("an argument of a call belongs to its body")
    }

    /// Returns the type of what a reference or a raw pointer leads to.
    fn target_type(&self, ty: TypeId) -> Option<TypeId> {
        match self.premises.constants.type_data(ty) {
            TypeData::Borrow { target, .. } => Some(*target),
            _ => (self.premises.terms.loans().rules.raw_pointer_target)(ty),
        }
    }
}

/// Whether a loan was made from the reference that an input holds.
fn leads_behind(loans: &Loans<'_>, loan: LoanId, storage: MirStorageId, position: u32) -> bool {
    let loan = loans.loan(loan);

    match loan.origin() {
        LoanOrigin::Lent(at) => at == position,
        LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => loan.place().storage() == storage,
        LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Static => false,
    }
}
