use std::borrow::Cow;
use std::ops::Range;

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirOperand, MirOperationId, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirUnit, MirValueId,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData, TypeId};
use hashbrown::HashMap;

use super::super::apart::selects_elements;
use super::super::dense::{DenseIndex, DenseSet};
use super::super::facts::BodyFacts;
use super::declared::{BorrowRules, InputBorrows, SharedChanges, StoredBorrows};
use super::model::{Loan, LoanId, LoanOrigin};
use super::parts::{CallPart, Parts};
use super::rows::{PlaceRows, Rows, array_position};
use super::state::{before_reference, is_behind_reference, reference_depth};
use super::statics::{CallStatic, add_call_statics};

/// The loans of one body, one for each borrow of the program and for what the inputs lead to, and what can hold them.
///
/// The loans of the inputs and of the statics exist since before the body began. No access of the body conflicts with them, except with
/// those that the default of a parameter made of an earlier one. They only tell which borrows a result or the storage of
/// a caller may end up with.
///
/// A pointer that lowering makes to reach a place is no borrow of the program. An access through it is an access to the
/// place it addresses, so such a pointer creates no loan and holds none. A borrow of a place behind a shared reference
/// creates no loan either. Nothing can change that place while the reference's own borrow lasts, and the new borrow
/// holds that one too.
#[derive(Clone)]
pub struct Loans<'body> {
    pub(super) unit: &'body MirUnit,
    pub(super) values: &'body SemanticValueStore,
    pub(in crate::body) rules: BorrowRules<'body>,
    pub(super) loans: Box<[Loan]>,
    /// The loans that the body can't name, because they were inside its inputs or inside a static.
    pub(super) came_in: DenseSet<LoanId>,
    /// The borrows of pointers that borrows of raw places hold. A borrow of a raw place depends on the root of its
    /// pointer, and the trusted declaration that returns or stores it vouches that its target lives as long as the
    /// declaration says.
    pub(super) vouched: DenseSet<LoanId>,
    /// Whether borrows of raw places leave out what their pointers depend on.
    leaves_out_pointers: bool,
    created: HashMap<MirValueId, LoanId>,
    /// The parts of inputs that the declarations of the body and its calls name.
    parts: Parts,
    /// The parts of statics that the results of operations can lead to.
    pub(super) call_statics: HashMap<MirOperationId, Box<[CallStatic]>>,
    /// What each input holds when the body starts, itself and inside.
    pub(super) inputs: Box<[(MirStorageId, LoanId, Option<LoanId>)]>,
    /// The rows of the parts of statics that can hold borrows, with the loan of each.
    pub(super) statics: Box<[(PlaceRows, LoanId)]>,
    /// The rows of the parts of owned inputs that have loans of their own. Those loans are the last ones.
    pub(super) separate: Box<[PlaceRows]>,
    /// The loans of the references behind a borrow in an input that have loans of their own.
    pub(super) behind: Range<usize>,
    borrowed: HashMap<MirStorageId, Box<[LoanId]>>,
    /// The storages and values that can hold borrows, and their parts.
    pub(super) rows: Rows,
}

impl<'body> Loans<'body> {
    /// Collects the loans of one body. A storage or value whose type can't contain a borrow holds no loan, even when it
    /// is computed from values that do.
    pub fn new(
        unit: &'body MirUnit,
        facts: &BodyFacts,
        values: &'body SemanticValueStore,
        rules: BorrowRules<'body>,
    ) -> Self {
        let BorrowRules { carries_borrows, names_borrows, .. } = rules;
        let pointers = unit.address_values();

        let mut loans = Vec::new();
        let mut created = HashMap::new();
        let mut borrowed = HashMap::<_, Vec<_>>::new();
        let mut borrows = HashMap::new();

        for (operation_id, operation) in unit.operations_with_ids() {
            let MirOperationKind::Borrow { kind, place } = operation.kind() else {
                continue;
            };

            let result = operation
                .result()
                .unwrap_or_else(|| panic!("borrow {operation_id:?} produces its borrow value"));

            // A storage policy borrows the storage it manages only to return the pointer to the target.
            let reaches_target = place
                .projections()
                .last()
                .is_some_and(|projection| matches!(projection.kind(), MirProjectionKind::OwnedStorage));

            if reaches_target || pointers.contains(&result) {
                continue;
            }

            borrows.insert(result, (*kind, place));

            let (storage, projections) = facts.move_paths().named(place.storage(), place.projections());

            if projections.iter().any(|projection| is_shared_reference(values, projection)) {
                continue;
            }

            let loan = LoanId::from_index(loans.len());

            created.insert(result, loan);
            borrowed.entry(storage).or_default().push(loan);

            loans.push(Loan {
                origin: LoanOrigin::Borrow(operation_id),
                place: MirPlace::new(storage, projections.iter().cloned(), place.ty()),
                kind: *kind,
                carries_borrows: carries_borrows(place.ty()),
                takes_named: names_borrows(place.ty()),
            });
        }

        let mut inputs = Vec::new();

        for (id, storage) in unit.storages_with_ids() {
            let (MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) = *storage.kind()
            else {
                continue;
            };

            let ty = storage.ty();

            if !carries_borrows(ty) {
                continue;
            }

            let mut input = |origin, kind, carries_borrows| {
                loans.push(Loan {
                    origin,
                    place: MirPlace::new(id, [], ty),
                    kind,
                    carries_borrows,
                    takes_named: names_borrows(match values.type_data(ty) {
                        TypeData::Borrow { target, .. } => *target,
                        _ => ty,
                    }),
                });

                LoanId::from_index(loans.len() - 1)
            };

            let kind_of_contents = |leads_to_borrows| {
                if leads_to_borrows {
                    BorrowKind::Mutable
                } else {
                    BorrowKind::Shared
                }
            };

            let declared = rules.body.map_or(InputBorrows::Owned, |declared| declared.input(position));
            let contents = LoanOrigin::Contents(position);

            inputs.push(match values.type_data(ty) {
                TypeData::Borrow { kind, target } if matches!(declared, InputBorrows::Lent { .. }) => {
                    let carries = carries_borrows(*target);
                    let lent = input(LoanOrigin::Lent(position), *kind, carries);

                    let inside = carries.then(|| {
                        // Behind a shared borrow, only guarded storage can take in a borrow.
                        let leads_to_borrows = *kind == BorrowKind::Mutable && (rules.leads_to_borrows)(*target)
                            || (rules.guards_borrows)(*target);

                        input(contents, kind_of_contents(leads_to_borrows), leads_to_borrows)
                    });

                    (id, lent, inside)
                }
                _ => {
                    let leads_to_borrows = (rules.leads_to_borrows)(ty);
                    let kind = kind_of_contents(leads_to_borrows);

                    if let Some(target) = (rules.raw_pointer_target)(ty) {
                        let own = input(LoanOrigin::Pointer(position), kind, leads_to_borrows);

                        let inside = carries_borrows(target).then(|| input(contents, kind, leads_to_borrows));

                        (id, own, inside)
                    } else {
                        let contents = input(contents, kind, leads_to_borrows);

                        (id, contents, Some(contents))
                    }
                }
            });
        }

        let parts = Parts::new(unit, facts, values, &rules, &borrows, |origin, place, kind| {
            let ty = place.ty();
            let storage = place.storage();

            loans.push(Loan {
                origin,
                place,
                kind,
                carries_borrows: carries_borrows(ty),
                takes_named: names_borrows(ty),
            });

            let loan = LoanId::from_index(loans.len() - 1);

            if matches!(origin, LoanOrigin::Borrow(_)) {
                borrowed.entry(storage).or_default().push(loan);
            }

            loan
        });

        let call_statics = add_call_statics(values, &rules, &mut loans, &mut borrowed);

        for borrow in rules.default_borrows {
            let input = |position| {
                unit.storages_with_ids()
                    .find(|(_, storage)| *storage.kind() == MirStorageKind::Parameter(position))
            };

            // A body has no storage for an input that it doesn't use.
            let (Some((holder, _)), Some((lender, storage))) = (input(borrow.holder), input(borrow.lender)) else {
                continue;
            };

            let ty = storage.ty();

            borrowed.entry(lender).or_default().push(LoanId::from_index(loans.len()));

            loans.push(Loan {
                origin: LoanOrigin::Default(holder),
                place: MirPlace::new(lender, [], ty),
                kind: BorrowKind::Shared,
                carries_borrows: carries_borrows(ty),
                takes_named: names_borrows(ty),
            });
        }

        let rows = Rows::new(unit, values, &rules);
        let statics = rows.static_loans(unit, values, &rules, &mut loans);
        let mut came_in = DenseSet::empty(loans.len());

        for (index, loan) in loans.iter().enumerate() {
            if matches!(
                loan.origin,
                LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Static
            ) {
                came_in.insert(LoanId::from_index(index));
            }
        }

        let mut vouched = DenseSet::empty(loans.len());

        for operation in unit.operations() {
            if let MirOperationKind::Memory(memory) = operation.kind()
                && matches!(
                    memory.kind(),
                    CheckedMemoryOperationKind::BorrowFrom { .. } | CheckedMemoryOperationKind::BorrowRangeFrom { .. }
                )
                && let Some(MirOperand::Value(owner)) = memory.operands().first()
                && let Some(loan) = created.get(owner)
            {
                vouched.insert(*loan);
            }
        }

        Self {
            unit,
            values,
            rules,
            loans: loans.into_boxed_slice(),
            came_in,
            vouched,
            leaves_out_pointers: false,
            created,
            parts,
            call_statics,
            inputs: inputs.into_boxed_slice(),
            statics,
            separate: Box::default(),
            behind: 0..0,
            borrowed: borrowed
                .into_iter()
                .map(|(storage, loans)| (storage, loans.into_boxed_slice()))
                .collect(),
            rows,
        }
    }

    /// Returns the number of loans.
    pub const fn len(&self) -> usize {
        self.loans.len()
    }

    /// Returns whether the body borrows nothing.
    pub const fn is_empty(&self) -> bool {
        self.loans.is_empty()
    }

    /// Returns whether a write through a shared loan changes what the borrowed reference reaches, and the paths to the
    /// parts that it changes there, when they aren't all of the value.
    pub(in crate::body) fn shared_changes(&self, loan: LoanId) -> (bool, Option<SharedChanges>) {
        let ty = self.loan(loan).place().ty();

        let (is_reached, reached) = match self.values.type_data(ty) {
            TypeData::Borrow { target, .. } => (true, *target),
            _ => (false, ty),
        };

        (is_reached, (self.rules.shared_changes)(reached))
    }

    /// Returns every loan.
    pub(in crate::body) fn ids(&self) -> impl Iterator<Item = LoanId> {
        (0..self.len()).map(LoanId::from_index)
    }

    /// Returns one loan.
    pub fn loan(&self, loan: LoanId) -> &Loan {
        &self.loans[loan.index()]
    }

    /// Returns whether a loan came in with an input or belongs to a static, and the types say that code can store a borrow in what the loan leads
    /// to. A type that the body doesn't know says nothing, because the body can't take its values apart.
    pub(super) fn takes_in_borrows(&self, loan: LoanId) -> bool {
        !self.loan(loan).is_made_by_body() && (self.rules.stores_known)(self.brought_type(loan))
    }

    /// Returns the type of the value that holds the borrows of a loan that came in with an input or belongs to a static.
    fn brought_type(&self, loan: LoanId) -> TypeId {
        let loan = self.loan(loan);
        let ty = loan.place().ty();

        // The loan of what is stored behind a borrow that is lent doesn't lead to the target of that borrow.
        let is_behind_lent = matches!(loan.origin(), LoanOrigin::Contents(position)
            if self.rules.body.is_some_and(|body| matches!(body.input(position), InputBorrows::Lent { .. })));

        match self.values.type_data(ty) {
            TypeData::Borrow { target, .. } if is_behind_lent && loan.place().projections().is_empty() => *target,
            _ => ty,
        }
    }

    /// Returns whether a loan leads to storage behind a borrow that came in with an input and that the callers of the body
    /// may not see.
    pub(super) fn is_hidden(&self, loan: LoanId) -> bool {
        matches!(self.loan(loan).origin(), LoanOrigin::Contents(position) if self.rules.hidden_inputs.contains(&position))
    }

    /// Returns whether any input brings borrows that the callers of the body may not see.
    pub(in crate::body) fn has_hidden_inputs(&self) -> bool {
        !self.rules.hidden_inputs.is_empty()
    }

    /// Returns whether the borrows of a loan that came in with an input lead to more than one storage that the body can
    /// store a borrow in, as far as the loan itself tells.
    pub(super) fn leads_to_several_stores(&self, loan: LoanId) -> bool {
        self.has_several_stores(self.brought_type(loan))
    }

    /// Returns whether the borrows in a value of a type lead to more than one storage that the body can store a borrow in.
    pub(super) fn has_several_stores(&self, ty: TypeId) -> bool {
        (self.rules.holds_several)(ty) || (self.rules.stores_deeper)(ty)
    }

    /// Returns the loan that a borrow operation creates, from its result.
    pub(in crate::body) fn created_by(&self, value: MirValueId) -> Option<LoanId> {
        self.created.get(&value).copied()
    }

    /// Returns the parts of an input that a call's declaration names, when it names parts of it.
    pub(super) fn call_parts(&self, operation: MirOperationId, position: u32) -> Option<&[CallPart]> {
        self.parts.of_call(operation, position)
    }

    /// Replaces the loan of a whole input in a set with that of the narrowest part of the input that a place lies within,
    /// when the body's declaration names parts of the input. What depends on the place depends only on that part.
    pub(in crate::body) fn narrow_to_part(
        &self,
        storage: MirStorageId,
        projections: &[MirProjection],
        loans: &mut DenseSet<LoanId>,
    ) {
        let Some((_, part)) = self.parts.of_input(storage, projections) else {
            return;
        };

        let (_, whole, contents) = self
            .inputs
            .iter()
            .find(|(input, ..)| *input == storage)
            .expect("a part belongs to an input");

        if loans.contains(*whole) {
            loans.remove(*whole);
            loans.insert(part);
        }

        // A part behind a reference that the input holds stands for what that reference reaches too.
        if let Some(contents) = contents
            && loans.contains(*contents)
            && self.parts.behind(storage, projections).is_some()
            && reference_depth(projections) > 1
        {
            loans.remove(*contents);
            loans.insert(part);
        }
    }

    /// Replaces the loans of each input in a set, of the whole input or of its parts, with the loans of the parts that the
    /// body's result keeps, when the body's declaration lets it keep parts of the input. The set is what an anchored
    /// borrow keeps: it depends on the root of its owner or capability but reaches only what its pointer addresses, and a
    /// declaration that lets the result keep a part of an input lets it depend on the input's root.
    pub(super) fn anchor_to_parts(&self, loans: &mut DenseSet<LoanId>) {
        for (storage, whole, _) in &self.inputs {
            let parts = self.parts.of_storage(*storage).collect::<Vec<_>>();

            let is_held = loans.contains(*whole) || parts.iter().any(|(part, _)| loans.contains(*part));

            if !is_held || !parts.iter().any(|(_, kept)| *kept) {
                continue;
            }

            loans.remove(*whole);

            for (part, kept) in parts {
                if kept {
                    loans.insert(part);
                } else {
                    loans.remove(part);
                }
            }
        }
    }

    /// Returns the loan of the narrowest part of a body's input that a place lies within, when the body's declaration
    /// names a part behind every reference on the way to the place.
    pub(in crate::body) fn part_behind(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<LoanId> {
        self.parts.behind(storage, projections).map(|(_, loan)| loan)
    }

    /// Returns whether the body can change what a loan of an input borrows, when the body's declaration names parts of
    /// the input.
    pub(in crate::body) fn changes_part(&self, loan: LoanId) -> Option<bool> {
        self.parts
            .of_body_loan(loan, self.loan(loan).origin())
            .map(|(_, written)| written)
    }

    /// Returns the loans that an input can hold because the default of its parameter made them.
    pub(super) fn default_borrows(&self, input: MirStorageId) -> impl Iterator<Item = LoanId> {
        self.ids()
            .filter(move |loan| self.loan(*loan).origin() == LoanOrigin::Default(input))
    }

    /// Returns the loans of a storage and its parts, including what is behind references in it.
    pub(in crate::body) fn borrowing(&self, storage: MirStorageId) -> &[LoanId] {
        self.borrowed.get(&storage).map_or(&[], |loans| loans)
    }

    /// Returns the type of what a call gets through an operand.
    pub(in crate::body) fn given_type(&self, unit: &MirUnit, operand: &MirOperand) -> Option<TypeId> {
        (self.rules.viewed_receiver)(operand).or_else(|| unit.operand_type(operand))
    }

    /// Returns which of these loans a place can take in, when `takes_named` says whether it can hold those that the body
    /// can name.
    pub(super) fn taken_in<'set>(
        &self,
        loans: &'set DenseSet<LoanId>,
        takes_named: bool,
    ) -> Cow<'set, DenseSet<LoanId>> {
        if takes_named {
            return Cow::Borrowed(loans);
        }

        let mut taken_in = loans.clone();

        taken_in.intersect_with(&self.came_in);

        Cow::Owned(taken_in)
    }

    /// Returns these loans for an analysis in which borrows of raw places leave out what their pointers depend on, or
    /// nothing when the body makes no such borrow.
    pub(in crate::body) fn without_raw_pointers(&self) -> Option<Self> {
        self.vouched
            .iter()
            .next()
            .is_some()
            .then(|| Self { leaves_out_pointers: true, ..self.clone() })
    }

    /// Returns the rows of the storage that a loan borrows, or of the first reference on the way to it.
    ///
    /// A raw pointer made from a borrow of one element of an array can reach the other elements, so such a borrow counts
    /// as one of the whole array. A borrow of a part whose type can't hold a borrow reaches no rows, whatever the value
    /// around the part holds.
    pub(super) fn reached_rows(&self, loan: LoanId) -> Option<PlaceRows> {
        let first = self.len() - self.separate.len();

        if let Some(separate) = loan.index().checked_sub(first) {
            return Some(self.separate[separate].clone());
        }

        let place = self.loan(loan).place();
        let mut projections = before_reference(place.projections());

        if projections.len() == place.projections().len() {
            projections = &projections[..self.first_element(loan).unwrap_or(projections.len())];

            if !self.can_hold(place.storage(), projections) {
                return None;
            }
        }

        self.rows.place(self.values, place.storage(), projections)
    }

    /// Returns the position of the first projection that selects elements of an array on the way to what a loan borrows,
    /// when no reference leads there.
    pub(super) fn first_element(&self, loan: LoanId) -> Option<usize> {
        let projections = self.loan(loan).place().projections();

        (!is_behind_reference(projections))
            .then(|| projections.iter().position(|projection| selects_elements(projection.kind())))
            .flatten()
    }

    /// Returns whether borrows of raw places leave out what their pointers depend on.
    pub(super) const fn leaves_out_pointers(&self) -> bool {
        self.leaves_out_pointers
    }

    /// Returns whether a loan belongs to a borrow of a raw place that leaves out what its pointer depends on.
    pub(super) fn leaves_out_pointer(&self, loan: LoanId) -> bool {
        self.leaves_out_pointers && self.vouched.contains(loan)
    }

    /// Returns whether the result of the body may hold a loan.
    pub(in crate::body) fn may_return(&self, loan: LoanId) -> bool {
        match self.loan(loan).origin() {
            LoanOrigin::Borrow(_) => {
                (self.vouched.contains(loan) || self.can_leave_body(loan)) && !self.mutably_borrows_shared_part(loan)
            }
            LoanOrigin::Lent(position) => {
                let declared = self.rules.body.expect("only a declaration says that an input is lent");

                // When the declaration names parts of the input, the result keeps only those that it says.
                match self.parts.of_body_loan(loan, LoanOrigin::Lent(position)) {
                    Some((kept, _)) => kept,
                    None => !matches!(declared.input(position), InputBorrows::Lent { kept: false, .. }),
                }
            }
            // A declaration that lists what the result depends on may leave an input out.
            LoanOrigin::Contents(position) => self
                .rules
                .body
                .is_none_or(|declared| declared.stored(position) != StoredBorrows::Nothing),
            // An entry such as `pointer.*` names what is stored where the pointer points, not the pointer itself.
            LoanOrigin::Pointer(position) => self
                .rules
                .body
                .is_none_or(|declared| declared.stored(position) == StoredBorrows::Kept),
            // The caller knows whether the default made the borrow, and it checks what it does with the result.
            LoanOrigin::Default(_) | LoanOrigin::Static => true,
        }
    }

    /// Returns whether the references in the result of the body may lead to a loan. The declaration says for each lent
    /// borrow whether a type there has a place for it.
    pub(in crate::body) fn may_return_behind(&self, loan: LoanId) -> bool {
        let LoanOrigin::Lent(position) = self.loan(loan).origin() else {
            return true;
        };

        // Where no type has a place for a borrow, the analysis only couldn't tell what is there from the result itself.
        self.rules
            .body
            .is_none_or(|declared| declared.leads_to_lent.is_none() || declared.leads_to_lent(position))
    }

    /// Returns whether a loan is a mutable borrow of a part of an input that the body's declaration lets the result keep
    /// only shared.
    pub(in crate::body) fn mutably_borrows_shared_part(&self, loan: LoanId) -> bool {
        let loan = self.loan(loan);

        loan.kind() == BorrowKind::Mutable
            && self.parts.keeps_shared(loan.place().storage(), loan.place().projections())
    }

    /// Returns the `isolated(...)` postconditions of the body's declaration for inputs that the body has storage for, as
    /// the input that nothing may point into, its storage, and the storage of the other input that it is isolated from or
    /// none for what lies outside the program.
    pub(in crate::body) fn isolations(&self) -> Vec<(u32, MirStorageId, Option<MirStorageId>)> {
        let Some(declared) = self.rules.body else {
            return Vec::new();
        };

        let input = |position| {
            self.unit.storages_with_ids().find_map(|(id, storage)| {
                matches!(
                    *storage.kind(),
                    MirStorageKind::Parameter(at) | MirStorageKind::BorrowedParameter(at) if at == position
                )
                .then_some(id)
            })
        };

        declared
            .isolated
            .iter()
            .filter_map(|isolation| {
                let storage = isolation.storage.position;

                let from = match isolation.from.as_ref().map(|from| from.position) {
                    Some(from) if from == storage => return None,
                    Some(from) => Some(input(from)?),
                    None => None,
                };

                Some((storage, input(storage)?, from))
            })
            .collect()
    }

    /// Returns whether a loan points into the storage of the input at a position, whose storage in the body is
    /// `storage`: the borrow that the call lends through it, the borrows that a raw pointer in an owned input brings, or
    /// a borrow that the body makes of it.
    pub(in crate::body) fn points_into_input(&self, loan: LoanId, position: u32, storage: MirStorageId) -> bool {
        let loan = self.loan(loan);

        let lent = self
            .rules
            .body
            .is_some_and(|body| matches!(body.input(position), InputBorrows::Lent { .. }));

        match loan.origin() {
            LoanOrigin::Lent(at) => at == position,
            // What is stored where a raw pointer points doesn't point there itself.
            LoanOrigin::Contents(at) => at == position && !lent && !self.is_raw_pointer(loan.place().ty()),
            LoanOrigin::Pointer(at) => at == position,
            LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => loan.place().storage() == storage,
            LoanOrigin::Static => false,
        }
    }

    /// Returns whether a loan may be stored where it outlives the body.
    pub(in crate::body) fn may_store_outside(&self, loan: LoanId) -> bool {
        match self.loan(loan).origin() {
            // An input that the caller keeps is only there for this body to look at.
            LoanOrigin::Borrow(_) => {
                self.vouched.contains(loan) || (self.can_leave_body(loan) && !self.borrows_lent_storage(loan))
            }
            LoanOrigin::Lent(position) => {
                let declared = self.rules.body.expect("only a declaration says that an input is lent");

                matches!(declared.input(position), InputBorrows::Lent { stored: true, .. })
            }
            LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Static | LoanOrigin::Default(_) => true,
        }
    }

    /// Returns whether a loan borrows the storage of an input that the caller keeps.
    fn borrows_lent_storage(&self, loan: LoanId) -> bool {
        let loan = self.loan(loan);

        let storage = self
            .unit
            .storage(loan.place().storage())
            .expect("a borrowed storage belongs to its body");

        !loan.is_behind_reference() && matches!(storage.kind(), MirStorageKind::BorrowedParameter(_))
    }

    /// Returns whether a loan can leave the body that makes it. A borrow of a thread-local static can't, like a borrow
    /// of a local, because the thread that the borrow goes to may end before the borrow does.
    fn can_leave_body(&self, loan: LoanId) -> bool {
        let storage = self
            .unit
            .storage(self.loan(loan).place().storage())
            .expect("a borrowed storage belongs to its body");

        let stays = matches!(
            storage.kind(),
            MirStorageKind::Static(selection) if (self.rules.stays_on_thread)(selection.template().declaration())
        );

        self.outlives_body(loan) && (self.loan(loan).is_behind_reference() || !stays)
    }

    /// Returns whether a loan's storage still exists when the body returns.
    fn outlives_body(&self, loan: LoanId) -> bool {
        let loan = self.loan(loan);

        let storage = self
            .unit
            .storage(loan.place().storage())
            .expect("a borrowed storage belongs to its body");

        loan.is_behind_reference()
            || match storage.kind() {
                MirStorageKind::BorrowedParameter(_)
                | MirStorageKind::Static(_)
                | MirStorageKind::NativeStatic(_)
                | MirStorageKind::CurrentFrame
                | MirStorageKind::CurrentTask
                | MirStorageKind::ChildTask => true,
                MirStorageKind::Parameter(_)
                | MirStorageKind::Local
                | MirStorageKind::Temporary
                | MirStorageKind::BroadcastLocal
                | MirStorageKind::FrameCompletion
                | MirStorageKind::Return
                | MirStorageKind::InactiveFrame => false,
            }
    }

    /// Returns whether what a loan borrows is storage of a caller or of the program, as far as the loan itself tells.
    pub(in crate::body) fn is_outside(&self, loan: LoanId) -> bool {
        !self.loan(loan).is_made_by_body() || !self.loan(loan).is_behind_reference() && self.outlives_body(loan)
    }

    /// Returns the position of the array element that a projection selects, when the body doesn't calculate it.
    pub(in crate::body) fn element_position(&self, projection: &MirProjection) -> Option<u32> {
        array_position(projection.kind(), projection.source_type(), self.values)
    }

    /// Returns whether a value of a type can contain a borrow.
    pub(in crate::body) fn carries_borrows(&self, ty: TypeId) -> bool {
        (self.rules.carries_borrows)(ty)
    }

    /// Whether a value of a type can contain a borrow that isn't a raw pointer.
    pub(in crate::body) fn carries_references(&self, ty: TypeId) -> bool {
        (self.rules.carries_references)(ty)
    }

    /// Returns the store of the types in the body.
    pub(in crate::body) const fn values(&self) -> &'body SemanticValueStore {
        self.values
    }

    /// Returns whether a loan stays valid when the storage it borrows ends.
    ///
    /// A borrow of a raw place reaches memory that the pointer only names. When the borrowed storage is the pointer
    /// itself, ending it ends nothing that the borrow reaches. The caller checks how long the borrow lasts that the
    /// default of a parameter made.
    pub(in crate::body) fn survives_end(&self, loan: LoanId) -> bool {
        let storage = self.loan(loan).place().storage();

        matches!(self.loan(loan).origin(), LoanOrigin::Default(_))
            || self.vouched.contains(loan)
                && self.is_raw_pointer(self.unit.storage(storage).expect("a borrowed storage belongs to its body").ty())
    }

    /// Returns whether a type is a raw pointer.
    pub(in crate::body) fn is_raw_pointer(&self, ty: TypeId) -> bool {
        (self.rules.raw_pointer_target)(ty).is_some()
    }

    /// Returns whether the first reference that projections step through is a mutable one.
    pub(in crate::body) fn goes_through_mutable(&self, projections: &[MirProjection]) -> bool {
        projections
            .get(before_reference(projections).len())
            .is_some_and(|reference| !is_shared_reference(self.values, reference))
    }

    /// Returns the position of the last projection that steps through a shared reference.
    pub(super) fn last_shared_reference(&self, projections: &[MirProjection]) -> Option<usize> {
        projections
            .iter()
            .rposition(|projection| is_shared_reference(self.values, projection))
    }

    /// Returns whether the value of a place can contain a borrow.
    pub(in crate::body) fn can_hold(&self, storage: MirStorageId, projections: &[MirProjection]) -> bool {
        let ty = projections.last().map_or_else(
            || {
                self.unit
                    .storage(storage)
                    .expect("an accessed storage belongs to its body")
                    .ty()
            },
            MirProjection::result_type,
        );

        self.carries_borrows(ty)
    }
}

pub(super) fn is_shared_reference(values: &SemanticValueStore, projection: &MirProjection) -> bool {
    matches!(projection.kind(), MirProjectionKind::Dereference)
        && matches!(
            values.type_data(projection.source_type()),
            TypeData::Borrow { kind: BorrowKind::Shared, .. }
        )
}
