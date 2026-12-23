use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::{BorrowKind, TypeId};

use super::super::dense::{DenseRows, DenseSet};
use super::held::{Held, HeldValue};
use super::model::{Holder, Loan, LoanId, LoanOrigin};
use super::places::Loans;
use super::rows::{Part, PlaceRows};

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it, or when its references may
/// lead to such a value. A loan is active where some live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    pub(super) own: DenseRows<LoanId>,
    pub(super) inside: DenseRows<LoanId>,
    /// The loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    pub(super) stored_outside: DenseSet<LoanId>,
    /// The borrows that got where the callers of the body can't see them, when an analysis asks for them.
    pub(super) unseen: Option<UnseenStores>,
    /// The loans of which one value may hold several borrows: those that other code may have split into borrows of
    /// several parts, and those that the body put into more than one place of a value.
    pub(super) split: DenseSet<LoanId>,
}

/// The borrows that got into storage outside the body where its callers can't see them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) struct UnseenStores {
    /// The borrows in storage that they reach themselves. A borrow that came in with an input counts when a callee stored
    /// a part of it in another part.
    pub(in crate::flow) circular: DenseSet<LoanId>,
    /// The borrows in storage behind another borrow that the declaration of the body hides.
    pub(in crate::flow) hidden: DenseSet<LoanId>,
    /// The borrows through which code can change a static or storage outside the program, in storage of a caller. No clause
    /// of a declaration says that they are there.
    pub(in crate::flow) changing: DenseSet<LoanId>,
    /// The borrows that came in with an input, in storage outside the program.
    pub(in crate::flow) external: DenseSet<LoanId>,
}

impl LoanState {
    pub(super) fn empty(loans: &Loans<'_>) -> Self {
        let (rows, inside) = loans.rows.counts();

        Self {
            own: DenseRows::empty(rows, loans.len()),
            inside: DenseRows::empty(inside, loans.len()),
            stored_outside: DenseSet::empty(loans.len()),
            unseen: None,
            split: DenseSet::empty(loans.len()),
        }
    }

    /// Returns what the inputs and the statics hold when the body starts.
    pub(super) fn entry(loans: &Loans<'_>) -> Self {
        let mut state = Self::empty(loans);

        for (storage, own, inside) in &loans.inputs {
            if loans.is_separate(*storage) {
                continue;
            }

            let mut held = Held::nothing(loans);

            held.own.insert(*own);
            loans.default_borrows(*storage).for_each(|loan| held.own.insert(loan));

            if let Some(inside) = inside {
                held.inside.insert(*inside);
            }

            state.set_value(loans, loans.rows.storage(*storage), &held.into());
        }

        for (rows, loan) in loans.separate_parts() {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            loans
                .default_borrows(loans.loan(loan).place().storage())
                .for_each(|loan| held.insert(loan));

            state.add_to_row(loans, rows.row, &Held::anywhere(held));
        }

        for (rows, loan) in &loans.statics {
            let mut held = DenseSet::empty(loans.len());

            held.insert(*loan);

            state.add_to_row(loans, rows.row, &Held::anywhere(held));
        }

        // What the storage outside holds can lead further outside.
        for loan in loans.outside.values() {
            let storage = loans.loan(*loan).place().storage();

            if let Some(row) = loans.rows.storage(storage) {
                let mut held = DenseSet::empty(loans.len());

                held.insert(*loan);
                state.add_to_row(loans, row, &Held::anywhere(held));
            }
        }

        state
    }

    /// Adds every loan of another state and returns whether this one changed.
    pub(super) fn union_with(&mut self, other: &Self) -> bool {
        let own = self.own.union_with(&other.own);
        let inside = self.inside.union_with(&other.inside);

        let outside = self.stored_outside.union_with(&other.stored_outside);
        let split = self.split.union_with(&other.split);

        own || inside || outside || split
    }

    /// Returns the same state before anything was stored outside.
    pub(super) fn with_nothing_outside(&self) -> Self {
        let mut state = self.clone();

        state.stored_outside.clear();

        state
    }

    /// Returns the same state before any borrow was stored where the callers of the body can't see it.
    pub(super) fn with_nothing_unseen(&self, loans: &Loans<'_>) -> Self {
        Self {
            unseen: Some(UnseenStores {
                circular: DenseSet::empty(loans.len()),
                hidden: DenseSet::empty(loans.len()),
                changing: DenseSet::empty(loans.len()),
                external: DenseSet::empty(loans.len()),
            }),
            ..self.clone()
        }
    }

    /// Returns the borrows that got where the callers of the body can't see them.
    pub(super) fn into_unseen(self) -> UnseenStores {
        self.unseen.expect("the analysis asked for the stores that callers can't see")
    }

    /// Records which of the borrows in `stored` get where the callers of the body can't see them when they are stored in
    /// what the loan `target` borrows: those of the body that reach that storage, and those that came in with an input
    /// when the declaration of the body hides the borrow that leads there. The storage behind a borrow that came in with
    /// an input belongs to the caller, so the search ends there. A borrow through which code can change a static or storage
    /// outside the program is one of them in all storage of a caller, and one from an input is one in storage outside the
    /// program.
    pub(super) fn note_unseen(&mut self, loans: &Loans<'_>, stored: &DenseSet<LoanId>, target: LoanId) {
        if self.unseen.is_none() || !loans.is_outside(target) {
            return;
        }

        let is_hidden = loans.is_hidden(target);

        if loans.is_external(target)
            && let Some(unseen) = &mut self.unseen
        {
            let came_in = |loan: &LoanId| {
                matches!(
                    loans.loan(*loan).origin(),
                    LoanOrigin::Lent(_) | LoanOrigin::Contents(_) | LoanOrigin::Default(_)
                )
            };

            let taken = loans.taken_in(stored, loans.loan(target).takes_named());

            taken.iter().filter(came_in).for_each(|loan| unseen.external.insert(loan));
        }

        for loan in stored.iter() {
            let made = loans.loan(loan);

            if loans.stays_out_of(loan, target)
                && let Some(unseen) = &mut self.unseen
            {
                unseen.changing.insert(loan);
            }

            // Within the storage behind one borrow, what is stored there can move and be copied.
            if is_hidden
                && matches!(made.origin(), LoanOrigin::Contents(_))
                && (loan != target || loans.leads_to_several_stores(target))
                && let Some(unseen) = &mut self.unseen
            {
                unseen.hidden.insert(loan);
            }

            if !made.is_made_by_body() || !made.is_behind_reference() {
                continue;
            }

            let mut leads_to = DenseSet::empty(loans.len());
            let mut referents = DenseSet::empty(loans.len());

            leads_to.insert(loan);

            let reaches_target = self.reachable(loans, &leads_to, Loan::is_made_by_body).iter().any(|loan| {
                self.referent_loans(loans, loan, &mut referents);

                referents.contains(target) || referents.iter().any(|loan| loans.lies_behind(loan, target))
            });

            if reaches_target && let Some(unseen) = &mut self.unseen {
                unseen.circular.insert(loan);

                if is_hidden {
                    unseen.hidden.insert(loan);
                }
            }
        }
    }

    /// Returns the loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    pub(in crate::flow) const fn stored_outside(&self) -> &DenseSet<LoanId> {
        &self.stored_outside
    }

    /// Returns the loans of which one value may hold several borrows.
    pub(in crate::flow) const fn split(&self) -> &DenseSet<LoanId> {
        &self.split
    }

    fn may_hold(&self, loans: &Loans<'_>, row: usize, loan: LoanId) -> bool {
        self.own.contains(row, loan) || loans.rows.inside(row).is_some_and(|row| self.inside.contains(row, loan))
    }

    fn add_row_to(&self, loans: &Loans<'_>, row: usize, into: &mut Held) {
        self.own.add_row_to(row, &mut into.own);

        if let Some(row) = loans.rows.inside(row) {
            self.inside.add_row_to(row, &mut into.inside);
        }
    }

    fn add_to_row(&mut self, loans: &Loans<'_>, row: usize, held: &Held) {
        let (own, inside) = loans.rows.takes_named(row);

        self.own.add_to_row(row, &loans.taken_in(&held.own, own));

        if let Some(row) = loans.rows.inside(row) {
            self.inside.add_to_row(row, &loans.taken_in(&held.inside, inside));
        }
    }

    /// Returns what the value or the part in a row may hold, without what may be anywhere in the values around it.
    pub(super) fn value(&self, loans: &Loans<'_>, row: usize) -> HeldValue {
        let mut anywhere = Held::nothing(loans);

        self.add_row_to(loans, row, &mut anywhere);

        let parts = loans
            .rows
            .parts(row)
            .iter()
            .map(|(part, row)| (*part, self.value(loans, *row)))
            .collect();

        HeldValue { anywhere, parts }
    }

    /// Replaces what a value or a part may hold.
    pub(super) fn set_value(&mut self, loans: &Loans<'_>, row: Option<usize>, value: &HeldValue) {
        let Some(row) = row else {
            return;
        };

        for row in loans.rows.with_parts(row) {
            self.own.clear_row(row);

            if let Some(row) = loans.rows.inside(row) {
                self.inside.clear_row(row);
            }
        }

        self.add_value(loans, row, value);
    }

    fn add_value(&mut self, loans: &Loans<'_>, row: usize, value: &HeldValue) {
        self.add_to_row(loans, row, &value.anywhere);

        for (part, held) in &value.parts {
            let parts = loans.rows.parts(row);

            if let Some((_, row)) = parts.iter().find(|(own, _)| own == part) {
                self.add_value(loans, *row, held);
            } else {
                // Nothing in the body reads the part on its own.
                let rest = parts.iter().find(|(own, _)| *own == Part::Rest).map_or(row, |(_, rest)| *rest);

                self.add_to_row(loans, rest, &held.clone().flat());
            }
        }
    }

    /// Adds the loans that some live value may hold, and those stored outside the body.
    pub(in crate::flow) fn add_active_loans(
        &self,
        loans: &Loans<'_>,
        is_live: impl Fn(Holder) -> bool,
        into: &mut DenseSet<LoanId>,
    ) {
        for (row, _) in loans.rows.holders().filter(|(_, holder)| is_live(*holder)) {
            self.own.add_row_to(row, into);

            if let Some(row) = loans.rows.inside(row) {
                self.inside.add_row_to(row, into);
            }
        }

        into.union_with(&self.stored_outside);
    }

    /// Returns what keeps a loan active while the body still uses it.
    ///
    /// That is everything that may hold the loan. A storage that holds it is in use as long as the storage is borrowed,
    /// so what may hold such a borrow counts too.
    pub(in crate::flow) fn holders(&self, loans: &Loans<'_>, loan: LoanId) -> Vec<Holder> {
        let mut holders = Vec::new();
        let mut seen = DenseSet::empty(loans.len());
        let mut pending = vec![loan];

        seen.insert(loan);

        while let Some(loan) = pending.pop() {
            for (row, holder) in loans.rows.holders() {
                if !self.may_hold(loans, row, loan) || holders.contains(&holder) {
                    continue;
                }

                holders.push(holder);

                let Holder::Storage(storage) = holder else {
                    continue;
                };

                for around in loans.borrowing(storage) {
                    if loans.loan(*around).carries_borrows() && !seen.contains(*around) {
                        seen.insert(*around);
                        pending.push(*around);
                    }
                }
            }
        }

        holders
    }

    pub(super) fn storage(&self, loans: &Loans<'_>, storage: MirStorageId) -> Held {
        self.place(loans, storage, &[]).flat()
    }

    /// Returns what the value in a place may hold, as far as the storage of the place tells.
    pub(super) fn place(&self, loans: &Loans<'_>, storage: MirStorageId, projections: &[MirProjection]) -> HeldValue {
        loans
            .rows
            .place(loans.values, storage, projections)
            .map_or_else(|| HeldValue::nothing(loans), |place| self.at(loans, place))
    }

    /// Returns what the value in the rows of a place may hold.
    pub(super) fn at(&self, loans: &Loans<'_>, place: PlaceRows) -> HeldValue {
        let mut value = self.value(loans, place.row);

        if !place.is_exact {
            value = value.flat().into();
        }

        for row in place.around {
            self.add_row_to(loans, row, &mut value.anywhere);
        }

        value
    }

    /// Returns what the first reference on the way to a place may hold, or what the place itself may when no reference
    /// leads to it.
    pub(super) fn reference(&self, loans: &Loans<'_>, storage: MirStorageId, projections: &[MirProjection]) -> Held {
        self.place(loans, storage, before_reference(projections)).flat()
    }

    /// Returns what the storage that a loan borrows may hold, or what the first reference on the way to it may.
    pub(super) fn borrowed(&self, loans: &Loans<'_>, loan: LoanId) -> Held {
        let Some(place) = loans.reached_rows(loan) else {
            return Held::nothing(loans);
        };

        let mut held = self.at(loans, place).flat();
        let place = loans.loan(loan).place();

        for held in [&mut held.own, &mut held.inside] {
            if loans.is_reference_behind(loan) {
                loans.narrow_to(loan, held);
            } else {
                loans.narrow_to_reference(place.storage(), place.projections(), held);
            }
        }

        held
    }

    /// Adds the loans through which code that gets the value of a storage may write, as `Held::add_written` does.
    pub(in crate::flow) fn add_written_storage_loans(
        &self,
        loans: &Loans<'_>,
        (storage, ty): (MirStorageId, TypeId),
        passes_shared: bool,
        into: &mut DenseSet<LoanId>,
    ) {
        self.storage(loans, storage).add_written(loans, Some(ty), passes_shared, into);
    }

    /// Adds the loans a storage may hold to `into`.
    pub(in crate::flow) fn add_storage_loans(
        &self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        into: &mut DenseSet<LoanId>,
    ) {
        let held = self.storage(loans, storage);

        into.union_with(&held.own);
        into.union_with(&held.inside);
    }

    /// Returns each smallest part of a storage that can hold a borrow, with every loan that it may hold or lead to.
    pub(in crate::flow) fn held_by_parts(
        &self,
        loans: &Loans<'_>,
        storage: MirStorageId,
    ) -> Vec<(Box<[MirProjection]>, DenseSet<LoanId>)> {
        let mut parts = Vec::new();

        if let Some(row) = loans.rows.storage(storage) {
            loans.rows.add_smallest_parts(row, &mut Vec::new(), &mut Vec::new(), &mut parts);
        }

        parts
            .into_iter()
            .filter(|(_, _, ty)| loans.carries_borrows(*ty))
            .map(|(rows, path, _)| {
                let mut held = self.at(loans, rows).flat();

                held.own.union_with(&held.inside);
                self.close_over_referents(loans, &mut held.own);

                (path, held.own)
            })
            .collect()
    }

    /// Returns the loans that point into the storage of an input although an `isolated(...)` postcondition of the body's
    /// declaration says that nothing the other input reaches does, with the position of that input. For what lies
    /// outside the program it takes everything stored outside the body, which includes the storage of callers.
    pub(in crate::flow) fn broken_isolations(&self, loans: &Loans<'_>) -> Vec<(LoanId, u32)> {
        let mut broken = Vec::new();

        for (position, storage, from) in loans.isolations() {
            let reached = from.map_or_else(
                || self.stored_outside.clone(),
                |from| {
                    let held = self.storage(loans, from);
                    let mut reached = self.reached_through(loans, &held);

                    reached.union_with(&held.inside);

                    reached
                },
            );

            broken.extend(
                reached
                    .iter()
                    .filter(|loan| loans.points_into_input(*loan, position, storage))
                    .map(|loan| (loan, position)),
            );
        }

        broken
    }

    /// Returns the loans that code may reach through the references in a value, without those of the value itself.
    pub(super) fn reached_through(&self, loans: &Loans<'_>, held: &Held) -> DenseSet<LoanId> {
        let mut reached = held.inside.clone();
        let mut seen = held.own.clone();

        seen.union_with(&held.inside);

        let mut pending = seen.iter().collect::<Vec<_>>();

        while let Some(loan) = pending.pop() {
            if loans.leaves_out_pointer(loan) {
                reached.union_with(&self.behind_raw_place(loans, loan));

                continue;
            }

            let around = self.borrowed(loans, loan);

            // Behind a reference lies what the reference leads to, not the reference itself.
            if !loans.loan(loan).is_behind_reference() {
                reached.union_with(&around.own);
            }

            reached.union_with(&around.inside);

            for loan in around.own.iter().chain(around.inside.iter()) {
                if !seen.contains(loan) {
                    seen.insert(loan);
                    pending.push(loan);
                }
            }
        }

        reached
    }

    /// Returns what a borrow of a raw place leads to, without what its pointer depends on.
    pub(super) fn behind_raw_place(&self, loans: &Loans<'_>, loan: LoanId) -> DenseSet<LoanId> {
        self.borrowed(loans, loan).behind_pointer()
    }

    /// Adds what the storage borrowed by each loan in `held` holds, until nothing changes.
    pub(in crate::flow) fn close_over_referents(&self, loans: &Loans<'_>, held: &mut DenseSet<LoanId>) {
        let mut pending = held.iter().collect::<Vec<_>>();
        let mut reached = DenseSet::empty(loans.len());

        while let Some(loan) = pending.pop() {
            self.referent_loans(loans, loan, &mut reached);

            for loan in reached.iter().filter(|loan| !held.contains(*loan)).collect::<Vec<_>>() {
                held.insert(loan);
                pending.push(loan);
            }
        }
    }

    /// Puts the loans that the storage of a loan's place holds in an empty set. A loan of a part of an input that the
    /// body's declaration names depends on that part, not on the whole input.
    pub(in crate::flow) fn referent_loans(&self, loans: &Loans<'_>, loan: LoanId, into: &mut DenseSet<LoanId>) {
        let place = loans.loan(loan).place();

        let held = self.borrowed(loans, loan);

        into.clear();
        into.union_with(&held.own);
        into.union_with(&held.inside);
        loans.narrow_to_part(place.storage(), place.projections(), into);
    }

    /// Returns the loans of the body that code can write through when it gets what holds the loans in `held`. Those are
    /// the mutable loans it reaches, and when the code `passes_shared` borrows, the shared ones whose storage it can
    /// change through them.
    pub(in crate::flow) fn writable(
        &self,
        loans: &Loans<'_>,
        held: &DenseSet<LoanId>,
        passes_shared: bool,
    ) -> Box<[LoanId]> {
        self.reachable(loans, held, |loan| {
            loan.kind() == BorrowKind::Mutable || passes_shared && (loans.rules.changes_shared)(loan.place().ty())
        })
        .iter()
        .filter(|loan| loans.loan(*loan).is_made_by_body())
        .collect()
    }

    /// Returns the mutable loans that code reaches when it gets what holds the loans in `held`.
    ///
    /// Nothing changes behind a shared borrow, so a mutable borrow that only a shared one leads to doesn't count.
    pub(in crate::flow) fn mutable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| loan.kind() == BorrowKind::Mutable)
    }

    /// Returns the loans that code can store a borrow through when it gets what holds the loans in `held`. Those are
    /// the mutable loans it reaches, and the shared ones whose storage has guarded storage that can take in a borrow.
    pub(super) fn changeable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| is_changeable(loans, loan))
    }

    /// Returns the loans in `held` that code can store a borrow through, without those that they lead to.
    pub(super) fn directly_changeable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        let mut found = DenseSet::empty(loans.len());

        for loan in held.iter().filter(|loan| is_changeable(loans, loans.loan(*loan))) {
            found.insert(loan);
        }

        found
    }

    /// Returns the loans that `follows` accepts and that code reaches through such loans alone when it gets what holds
    /// the loans in `held`.
    fn reachable(
        &self,
        loans: &Loans<'_>,
        held: &DenseSet<LoanId>,
        follows: impl Fn(&Loan) -> bool,
    ) -> DenseSet<LoanId> {
        let followed = |loan: &LoanId| follows(loans.loan(*loan));

        let mut found = DenseSet::empty(loans.len());
        let mut pending = held.iter().filter(followed).collect::<Vec<_>>();
        let mut reached = DenseSet::empty(loans.len());

        while let Some(loan) = pending.pop() {
            if found.contains(loan) {
                continue;
            }

            found.insert(loan);
            self.referent_loans(loans, loan, &mut reached);
            pending.extend(reached.iter().filter(followed));
        }

        found
    }

    /// Records a write of `written` into a place behind a reference.
    pub(super) fn write_behind(
        &mut self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        projections: &[MirProjection],
        written: &Held,
    ) {
        let held = self.reference(loans, storage, projections);
        let mut reached = held.own.clone();

        if reference_depth(projections) > 1 {
            reached.union_with(&held.inside);
            self.close_over_referents(loans, &mut reached);
            loans.narrow_to_reference(storage, projections, &mut reached);
        }

        self.hold_in_place(loans, storage, projections, true, written);
        self.note_second_borrows(loans, &reached, &held.inside, written);

        for loan in reached.iter() {
            let target = loans.loan(loan);

            if !target.carries_borrows() {
                continue;
            }

            self.note_unseen(loans, &written.own, loan);

            if loans.is_outside(loan) {
                self.stored_outside
                    .union_with(&loans.taken_in(&written.own, target.takes_named()));
            }

            self.hold_in_borrowed(loans, loan, written);
        }
    }

    /// Adds `held` to what the storage that a loan borrows holds.
    pub(super) fn hold_in_borrowed(&mut self, loans: &Loans<'_>, loan: LoanId, held: &Held) {
        if let Some(place) = loans.reached_rows(loan) {
            self.hold_at(loans, place.row, loans.loan(loan).is_behind_reference(), held);
        }
    }

    /// Adds `held` to what a place holds, or to what the first reference on the way to it leads to when the place
    /// `is_behind` one.
    pub(super) fn hold_in_place(
        &mut self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        projections: &[MirProjection],
        is_behind: bool,
        held: &Held,
    ) {
        if let Some(place) = loans.rows.place(loans.values, storage, before_reference(projections)) {
            self.hold_at(loans, place.row, is_behind, held);
        }
    }

    fn hold_at(&mut self, loans: &Loans<'_>, row: usize, is_behind: bool, held: &Held) {
        if is_behind {
            let mut inside = held.inside.clone();

            inside.union_with(&held.own);

            let held = Held { own: DenseSet::empty(loans.len()), inside };

            self.add_to_row(loans, row, &held);
        } else {
            self.add_to_row(loans, row, held);
        }
    }

    /// Records that a place that no reference leads to holds `value` now. A place that the body can't tell from the
    /// places next to it, such as an element at an index that the body calculates, may still hold what it did.
    pub(super) fn write_place(
        &mut self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        projections: &[MirProjection],
        value: &HeldValue,
    ) {
        let Some(place) = loans.rows.place(loans.values, storage, projections) else {
            return;
        };

        if projections.is_empty() {
            self.replace(loans, storage, value);

            return;
        }

        if place.is_exact {
            self.set_value(loans, Some(place.row), &HeldValue::nothing(loans));
        }

        self.note_repeated(&self.storage(loans, storage), &value.clone().flat());

        if place.is_exact {
            self.set_value(loans, Some(place.row), value);
        } else {
            self.add_to_row(loans, place.row, &value.clone().flat());
        }
    }

    /// Replaces a storage's whole value.
    ///
    /// Loans through the old value's reference borrow from storage the new value no longer reaches, so they end. A
    /// value that still borrows from that storage also holds the loan the reference came from.
    fn replace(&mut self, loans: &Loans<'_>, storage: MirStorageId, value: &HeldValue) {
        self.set_value(loans, loans.rows.storage(storage), value);

        for loan in loans.borrowing(storage) {
            if loans.loan(*loan).is_behind_reference() {
                self.own.remove(*loan);
                self.inside.remove(*loan);
            }
        }
    }
}

/// Whether code can store a borrow through a loan.
fn is_changeable(loans: &Loans<'_>, loan: &Loan) -> bool {
    loan.kind() == BorrowKind::Mutable || (loans.rules.guards_borrows)(loan.place().ty())
}

/// Returns whether projections step through a reference.
pub fn is_behind_reference(projections: &[MirProjection]) -> bool {
    reference_depth(projections) > 0
}

/// Returns the projections up to the first one that steps through a reference.
pub(in crate::flow) fn before_reference(projections: &[MirProjection]) -> &[MirProjection] {
    let reference = projections
        .iter()
        .position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference));

    &projections[..reference.unwrap_or(projections.len())]
}

/// Returns how many references projections step through.
pub(in crate::flow) fn reference_depth(projections: &[MirProjection]) -> usize {
    projections
        .iter()
        .filter(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        .count()
}
