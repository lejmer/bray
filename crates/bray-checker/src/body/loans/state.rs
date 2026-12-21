use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::BorrowKind;

use super::super::dense::{DenseRows, DenseSet};
use super::places::{Holder, Loan, LoanId, Loans};
use super::rows::Part;

/// The loans that one value may hold.
#[derive(Clone)]
pub(super) struct Held {
    /// The borrows that the value itself contains, and those that they were derived from.
    pub(super) own: DenseSet<LoanId>,
    /// The borrows that code reaches through the references in the value, as far as no storage of the body tells. For a
    /// future, they are the borrows that its completion value may hold.
    pub(super) inside: DenseSet<LoanId>,
}

impl Held {
    pub(super) fn nothing(loans: &Loans<'_>) -> Self {
        Self {
            own: DenseSet::empty(loans.len()),
            inside: DenseSet::empty(loans.len()),
        }
    }

    /// Returns what a value holds that may hold each loan in `loans`, both itself and inside.
    pub(super) fn anywhere(loans: DenseSet<LoanId>) -> Self {
        Self { own: loans.clone(), inside: loans }
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.own.union_with(&other.own);
        self.inside.union_with(&other.inside);
    }
}

/// The loans that one value may hold, and where in the value they are as far as the body tells.
#[derive(Clone)]
pub(super) struct HeldValue {
    /// The loans that may be anywhere in the value.
    pub(super) anywhere: Held,
    /// The loans that parts of the value hold besides those.
    pub(super) parts: Vec<(Part, Self)>,
}

impl HeldValue {
    pub(super) fn nothing(loans: &Loans<'_>) -> Self {
        Held::nothing(loans).into()
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.anywhere.add(&other.anywhere);

        for (part, held) in &other.parts {
            match self.parts.iter_mut().find(|(own, _)| own == part) {
                Some((_, own)) => own.add(held),
                None => self.parts.push((*part, held.clone())),
            }
        }
    }

    /// Returns everything that the value may hold.
    pub(super) fn flat(mut self) -> Held {
        for (_, part) in std::mem::take(&mut self.parts) {
            self.anywhere.add(&part.flat());
        }

        self.anywhere
    }
}

impl From<Held> for HeldValue {
    fn from(anywhere: Held) -> Self {
        Self { anywhere, parts: Vec::new() }
    }
}

/// What a callee gets from the body through one input.
pub(super) struct HandedOver {
    /// The position of the input in the declaration.
    pub(super) position: u32,
    /// The loans of the input itself, without what lies inside what it borrows.
    pub(super) own: DenseSet<LoanId>,
    /// The loans that the input holds.
    pub(super) leads_to: DenseSet<LoanId>,
    /// The loans that the callee may store in what it can change.
    pub(super) passed_on: DenseSet<LoanId>,
    /// Whether the callee can store a borrow that the body can name in what the input leads to.
    pub(super) stores_named: bool,
    /// Whether the callee may change what the input leads to at all.
    pub(super) is_changed: bool,
}

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it, or when its references may
/// lead to such a value. A loan is active where some live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    pub(super) own: DenseRows<LoanId>,
    pub(super) inside: DenseRows<LoanId>,
    /// The loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    stored_outside: DenseSet<LoanId>,
    /// The body's borrows that got into storage outside the body that they reach themselves, when an analysis asks for
    /// them.
    circular: Option<DenseSet<LoanId>>,
}

impl LoanState {
    pub(super) fn empty(loans: &Loans<'_>) -> Self {
        let (rows, inside) = loans.rows.counts();

        Self {
            own: DenseRows::empty(rows, loans.len()),
            inside: DenseRows::empty(inside, loans.len()),
            stored_outside: DenseSet::empty(loans.len()),
            circular: None,
        }
    }

    /// Returns what the inputs hold when the body starts.
    pub(super) fn entry(loans: &Loans<'_>) -> Self {
        let mut state = Self::empty(loans);

        for (storage, own, inside) in &loans.inputs {
            if let Some(parts) = loans.separate.get(storage) {
                for (row, loan) in parts {
                    let mut held = DenseSet::empty(loans.len());

                    held.insert(*loan);
                    state.set_value(loans, Some(*row), &Held::anywhere(held).into());
                }

                continue;
            }

            let mut held = Held::nothing(loans);

            held.own.insert(*own);

            if let Some(inside) = inside {
                held.inside.insert(*inside);
            }

            state.set_value(loans, loans.rows.storage(*storage), &held.into());
        }

        state
    }

    /// Adds every loan of another state and returns whether this one changed.
    pub(super) fn union_with(&mut self, other: &Self) -> bool {
        let own = self.own.union_with(&other.own);
        let inside = self.inside.union_with(&other.inside);

        self.stored_outside.union_with(&other.stored_outside) || own || inside
    }

    /// Returns the same state before anything was stored outside.
    pub(super) fn with_nothing_outside(&self) -> Self {
        let mut state = self.clone();

        state.stored_outside.clear();

        state
    }

    /// Returns the same state before any borrow was stored in storage that it reaches itself.
    pub(super) fn with_nothing_circular(&self, loans: &Loans<'_>) -> Self {
        Self {
            circular: Some(DenseSet::empty(loans.len())),
            ..self.clone()
        }
    }

    /// Returns the body's borrows that got into storage outside the body that they reach themselves.
    pub(super) fn into_circular(self) -> DenseSet<LoanId> {
        self.circular.expect("the analysis asked for circular borrows")
    }

    /// Records which of the body's borrows in `stored` reach what a loan from outside the body borrows. They are stored
    /// there. The storage behind a borrow that came in with an input belongs to the caller, so the search ends there.
    fn note_circular(&mut self, loans: &Loans<'_>, stored: &DenseSet<LoanId>, target: LoanId) {
        if self.circular.is_none() || !loans.is_outside(target) {
            return;
        }

        for loan in stored.iter() {
            let made = loans.loan(loan);

            if !made.is_made_by_body() || !made.is_behind_reference() {
                continue;
            }

            let mut leads_to = DenseSet::empty(loans.len());
            let mut referents = DenseSet::empty(loans.len());

            leads_to.insert(loan);

            let reaches_target = self.reachable(loans, &leads_to, Loan::is_made_by_body).iter().any(|loan| {
                self.referent_loans(loans, loan, &mut referents);

                referents.contains(target)
            });

            if reaches_target && let Some(circular) = &mut self.circular {
                circular.insert(loan);
            }
        }
    }

    /// Returns the loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    pub(in crate::body) const fn stored_outside(&self) -> &DenseSet<LoanId> {
        &self.stored_outside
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
            match loans.rows.parts(row).iter().find(|(own, _)| own == part) {
                Some((_, row)) => self.add_value(loans, *row, held),
                // Nothing in the body reads the part on its own.
                None => self.add_to_row(loans, row, &held.clone().flat()),
            }
        }
    }

    /// Adds the loans that some live value may hold, and those stored outside the body.
    pub(in crate::body) fn add_active_loans(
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
    pub(in crate::body) fn holders(&self, loans: &Loans<'_>, loan: LoanId) -> Vec<Holder> {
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
        let Some(place) = loans.rows.place(storage, projections) else {
            return HeldValue::nothing(loans);
        };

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
        let place = loans.loan(loan).place();

        self.reference(loans, place.storage(), place.projections())
    }

    /// Adds the loans a storage may hold to `into`.
    pub(in crate::body) fn add_storage_loans(
        &self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        into: &mut DenseSet<LoanId>,
    ) {
        let held = self.storage(loans, storage);

        into.union_with(&held.own);
        into.union_with(&held.inside);
    }

    /// Returns the loans that point into the storage of an input although an `isolated(...)` postcondition of the body's
    /// declaration says that nothing the other input reaches does, with the position of that input. For what lies
    /// outside the program it takes everything stored outside the body, which includes the storage of callers.
    pub(in crate::body) fn broken_isolations(&self, loans: &Loans<'_>) -> Vec<(LoanId, u32)> {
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
            let around = self.borrowed(loans, loan);

            if loans.leaves_out_pointer(loan) {
                reached.union_with(&around.inside);

                continue;
            }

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

    /// Adds what the storage borrowed by each loan in `held` holds, until nothing changes.
    pub(in crate::body) fn close_over_referents(&self, loans: &Loans<'_>, held: &mut DenseSet<LoanId>) {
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
    pub(in crate::body) fn referent_loans(&self, loans: &Loans<'_>, loan: LoanId, into: &mut DenseSet<LoanId>) {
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
    pub(in crate::body) fn writable(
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
    pub(in crate::body) fn mutable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| loan.kind() == BorrowKind::Mutable)
    }

    /// Returns the loans that code can store a borrow through when it gets what holds the loans in `held`. Those are
    /// the mutable loans it reaches, and the shared ones whose storage has guarded storage that can take in a borrow.
    fn changeable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| {
            loan.kind() == BorrowKind::Mutable || (loans.rules.guards_borrows)(loan.place().ty())
        })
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

    /// Records what a callee may store behind the mutable borrows in its inputs.
    ///
    /// It can't store a borrow from an input in what that same borrow leads to, which the check of its own body makes
    /// sure of. What another input leads to can take it in, also when both borrow from one storage. An `isolated(...)`
    /// postcondition, given as the positions of the two inputs, says that the callee stores nothing that points into the
    /// first input in what the second one leads to.
    pub(super) fn store_by_callee(
        &mut self,
        loans: &Loans<'_>,
        inputs: &[HandedOver],
        isolated: &[(u32, Option<u32>)],
    ) {
        let mut stored = Vec::new();

        for (target, into) in inputs.iter().enumerate().filter(|(_, into)| into.is_changed) {
            let written = self
                .changeable(loans, &into.leads_to)
                .iter()
                .filter(|loan| loans.loan(*loan).carries_borrows())
                .collect::<Vec<_>>();

            if written.is_empty() {
                continue;
            }

            for (source, from) in inputs.iter().enumerate() {
                let mut passed_on = loans.taken_in(&from.passed_on, into.stores_named);

                if isolated.contains(&(from.position, Some(into.position))) {
                    passed_on.to_mut().subtract(&from.own);
                }

                for loan in passed_on.iter() {
                    let mut held = DenseSet::empty(loans.len());

                    held.insert(loan);

                    let leads_to = (source == target).then(|| {
                        let mut leads_to = held.clone();

                        self.close_over_referents(loans, &mut leads_to);

                        leads_to
                    });

                    for written in &written {
                        if leads_to.as_ref().is_some_and(|leads_to| leads_to.contains(*written)) {
                            continue;
                        }

                        // The callee's own check covers what it gets through one input.
                        if source != target {
                            self.note_circular(loans, &held, *written);
                        }

                        let target = loans.loan(*written);

                        if loans.is_outside(*written) {
                            self.stored_outside.union_with(&loans.taken_in(&held, target.takes_named()));
                        }

                        stored.push((*written, loan));
                    }
                }
            }
        }

        stored.sort_unstable();
        stored.dedup();

        for (target, loan) in stored {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            self.hold_in_borrowed(loans, target, &Held::anywhere(held));
        }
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
        let mut reached = held.own;

        if reference_depth(projections) > 1 {
            reached.union_with(&held.inside);
            self.close_over_referents(loans, &mut reached);
        }

        self.hold_in_place(loans, storage, projections, true, written);

        for loan in reached.iter() {
            let target = loans.loan(loan);

            if !target.carries_borrows() {
                continue;
            }

            self.note_circular(loans, &written.own, loan);

            if loans.is_outside(loan) {
                self.stored_outside
                    .union_with(&loans.taken_in(&written.own, target.takes_named()));
            }

            self.hold_in_borrowed(loans, loan, written);
        }
    }

    /// Adds `held` to what the storage that a loan borrows holds.
    fn hold_in_borrowed(&mut self, loans: &Loans<'_>, loan: LoanId, held: &Held) {
        let loan = loans.loan(loan);
        let place = loan.place();

        self.hold_in_place(loans, place.storage(), place.projections(), loan.is_behind_reference(), held);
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
        let Some(place) = loans.rows.place(storage, before_reference(projections)) else {
            return;
        };

        if is_behind {
            let mut inside = held.inside.clone();

            inside.union_with(&held.own);

            let held = Held { own: DenseSet::empty(loans.len()), inside };

            self.add_to_row(loans, place.row, &held);
        } else {
            self.add_to_row(loans, place.row, held);
        }
    }

    /// Records that a place that no reference leads to holds `value` now. A place that the body can't tell from the
    /// places next to it, such as an element of an array, may still hold what it did.
    pub(super) fn write_place(
        &mut self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        projections: &[MirProjection],
        value: &HeldValue,
    ) {
        let Some(place) = loans.rows.place(storage, projections) else {
            return;
        };

        if projections.is_empty() {
            self.replace(loans, storage, value);
        } else if place.is_exact {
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

/// Returns whether projections step through a reference.
pub(in crate::body) fn is_behind_reference(projections: &[MirProjection]) -> bool {
    reference_depth(projections) > 0
}

/// Returns the projections up to the first one that steps through a reference.
fn before_reference(projections: &[MirProjection]) -> &[MirProjection] {
    let reference = projections
        .iter()
        .position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference));

    &projections[..reference.unwrap_or(projections.len())]
}

/// Returns how many references projections step through.
pub(in crate::body) fn reference_depth(projections: &[MirProjection]) -> usize {
    projections
        .iter()
        .filter(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        .count()
}
