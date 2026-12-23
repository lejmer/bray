//! What a location writes through the loans that it gets.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirPlace, MirPlaceEffect, MirProjectionKind, MirStorageId, MirStorageKind,
    MirUnit,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::indices::indices;
use super::reach::changes;
use super::renaming::Route;
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::liveness::LivenessAnalysis;
use crate::body::loans::{BodyLoans, KeptParts, LoanId, LoanOrigin, LoanState, Loans, SharedChanges};

/// A loan that a location may write through.
pub(in crate::body) struct WrittenLoan {
    pub(in crate::body) loan: LoanId,
    /// The parts of the borrowed place that no write at the location changes.
    pub(super) kept: Option<Arc<[StorageProjection]>>,
    /// Whether the borrowed value itself stays, so that only what its references reach can change.
    pub(in crate::body) is_settled: bool,
    /// Whether the write goes through a shared borrow, so that it changes only atomic and guarded storage.
    pub(super) is_shared: bool,
    /// Whether the code can't replace the whole borrowed value, because it only gets something in it or behind it.
    pub(super) is_inside: bool,
    /// Whether the types don't tell if the code gets the loan, or only another one that goes through it.
    pub(super) is_unclear: bool,
    /// Whether the loan is of a reference, and the write changes what the reference reaches.
    is_reached: bool,
    /// The paths to the parts that the write changes, when the loan is shared and they aren't all of the value. Only
    /// they hold atomic or guarded storage.
    pub(super) changed: Option<SharedChanges>,
    pub(super) route: Route,
}

impl WrittenLoan {
    pub(super) const fn new(loan: LoanId, kept: Option<Arc<[StorageProjection]>>) -> Self {
        Self {
            loan,
            kept,
            is_settled: false,
            is_shared: false,
            is_inside: false,
            is_unclear: false,
            is_reached: false,
            changed: None,
            route: Route::Borrowed,
        }
    }

    /// Returns the write through a mutable loan. The loan of an input is of its storage, and the write changes what the
    /// input reaches.
    fn exclusive(loans: &Loans<'_>, loan: LoanId, kept: Option<Arc<[StorageProjection]>>) -> Self {
        Self {
            is_reached: !loans.loan(loan).is_made_by_body(),
            ..Self::new(loan, kept)
        }
    }

    /// Returns the write through a shared loan, which changes only the atomic and guarded storage that it reaches.
    fn shared(loans: &Loans<'_>, loan: LoanId) -> Self {
        let (is_reached, changed) = loans.shared_changes(loan);

        Self {
            is_shared: true,
            is_reached,
            changed,
            ..Self::new(loan, None)
        }
    }

    /// Returns the place that the location writes to.
    pub(in crate::body) fn place(&self, loans: &Loans<'_>) -> MirPlace {
        let place = loans.loan(self.loan).place();

        match loans.values().type_data(place.ty()) {
            TypeData::Borrow { target, .. } if self.is_reached => {
                place.project(MirProjectionKind::Dereference, *target)
            }
            _ => place.clone(),
        }
    }
}

/// What brings loans to the code at a location.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Giver {
    /// The type of the value that brings them, when it is known.
    pub(super) ty: Option<TypeId>,
    /// The call that gets them, when its declaration names the parts that it changes. It writes only through the borrows
    /// of those parts, and all the others lead to them.
    pub(super) call: Option<MirOperationId>,
}

/// The loans that the code at a location gets.
pub(super) struct GivenLoans {
    len: usize,
    by_giver: Vec<(Giver, DenseSet<LoanId>)>,
    /// Whether the code can change what a shared borrow leads to, where its storage allows that.
    pub(super) passes_shared: bool,
    /// Whether the code can reach storage outside the body, and so other borrows of what the inputs reach.
    outside: bool,
}

impl GivenLoans {
    pub(super) fn new(loans: &Loans<'_>, passes_shared: bool, outside: bool) -> Self {
        Self {
            len: loans.len(),
            by_giver: Vec::new(),
            passes_shared,
            outside,
        }
    }

    /// Returns the loans that come with values of a type.
    pub(super) fn with(&mut self, ty: Option<TypeId>) -> &mut DenseSet<LoanId> {
        self.by(Giver { ty, call: None })
    }

    /// Returns the loans that something brings.
    pub(super) fn by(&mut self, giver: Giver) -> &mut DenseSet<LoanId> {
        let position = self.by_giver.iter().position(|(given, _)| *given == giver).unwrap_or_else(|| {
            self.by_giver.push((giver, DenseSet::empty(self.len)));

            self.by_giver.len() - 1
        });

        &mut self.by_giver[position].1
    }

    /// Returns the loans that the code can write through, also those of the `inputs` that the body moved. A part stays the
    /// same when no value lets the code change it.
    pub(super) fn written(
        &self,
        state: &LoanState,
        loans: &Loans<'_>,
        inputs: impl Fn(&DenseSet<LoanId>) -> Vec<LoanId>,
    ) -> Box<[WrittenLoan]> {
        let changed_type = |loan| WrittenLoan::exclusive(loans, loan, None).place(loans).ty();

        let mut written = BTreeMap::new();
        let mut whole = BTreeSet::new();
        let mut shared = BTreeSet::new();

        for (Giver { ty, call }, given) in &self.by_giver {
            for loan in state
                .writable(loans, given, self.passes_shared)
                .into_iter()
                .chain(inputs(given))
            {
                if loans.loan(loan).kind() == BorrowKind::Shared {
                    shared.insert(loan);

                    continue;
                }

                let kept = match ty.and_then(|ty| (loans.rules.kept_parts)(changed_type(loan), ty)) {
                    // The borrowed value stays, and the code gets the loans of what its references reach separately.
                    Some(KeptParts::Whole) => continue,
                    Some(KeptParts::Fields(fields)) => Some(fields),
                    None => None,
                };

                if kept.is_none() && call.is_none_or(|call| loans.loan(loan).origin() == LoanOrigin::Borrow(call)) {
                    whole.insert(loan);
                }

                written
                    .entry(loan)
                    .and_modify(|others| {
                        if kept.is_none() {
                            *others = None;
                        }
                    })
                    .or_insert(kept);
            }
        }

        // Code can change what an input reaches behind a shared borrow, where its storage allows that. Code that reaches
        // outside the body can do it through other borrows of the same storage, so it needn't get the input.
        shared.extend(
            self.by_giver
                .iter()
                .flat_map(|(_, given)| given.iter())
                .chain((0..loans.len()).map(LoanId::from_index).filter(|_| self.outside))
                .filter(|loan| self.passes_shared && changes_reached(loans, *loan)),
        );

        // Two borrows of places with the same type are borrows of the same place when one goes through the other.
        let mut unclear = BTreeSet::new();
        let mut through = DenseSet::empty(self.len);

        if whole.len() > 1 {
            for loan in whole.iter().filter(|loan| loans.loan(**loan).is_behind_reference()) {
                state.referent_loans(loans, *loan, &mut through);

                unclear.extend(
                    through
                        .iter()
                        .filter(|other| whole.contains(other) && changed_type(*other) != changed_type(*loan)),
                );
            }
        }

        written
            .into_iter()
            .map(|(loan, kept)| WrittenLoan {
                is_inside: !whole.contains(&loan),
                is_unclear: unclear.contains(&loan),
                ..WrittenLoan::exclusive(loans, loan, kept)
            })
            .chain(shared.into_iter().map(|loan| WrittenLoan::shared(loans, loan)))
            .collect()
    }
}

/// Whether a loan is a whole input that is a shared borrow of storage that code can change through it. A part of an input
/// that a declaration names lies within the whole one.
fn changes_reached(loans: &Loans<'_>, loan: LoanId) -> bool {
    let loan = loans.loan(loan);

    !loan.is_made_by_body()
        && loan.place().projections().is_empty()
        && matches!(loans.values().type_data(loan.place().ty()), TypeData::Borrow { kind: BorrowKind::Shared, target }
            if (loans.rules.changes_shared)(*target))
}

/// Marks the loans whose indices still have the values that they had when the body made the borrow, wherever something
/// writes through it.
pub(super) fn find_routes(
    unit: &MirUnit,
    facts: &BodyFacts,
    body: &BodyLoans<'_>,
    written: &mut HashMap<BodyLocation, Box<[WrittenLoan]>>,
) {
    let loans = &body.loans;

    let chosen = written
        .values()
        .flatten()
        .map(|written| written.loan)
        .filter(|loan| indices(loans.loan(*loan).place().projections()).next().is_some())
        .collect::<BTreeSet<_>>();

    if chosen.is_empty() {
        return;
    }

    let written_once = blocks_of_single_writes(unit, facts);
    let live = solve_backward(unit, facts, &LivenessAnalysis::new(unit, loans, &|_| true));

    // An index gets another value only where the body writes it again. No borrow that it chose before is in use there.
    let is_current = |loan: LoanId, index: &MirOperand| {
        let written = match index {
            MirOperand::Copy(place) | MirOperand::Move(place) => match written_once.get(&place.storage()) {
                Some(block) if place.projections().is_empty() => *block,
                _ => return false,
            },
            MirOperand::Value(value) => facts.definition(unit, *value).expect("an index is a value of its body"),
            _ => return true,
        };

        !body
            .held
            .entry(written)
            .holders(loans, loan)
            .iter()
            .any(|holder| live.entry(written).is_live(holder))
    };

    let current = chosen
        .into_iter()
        .filter(|loan| indices(loans.loan(*loan).place().projections()).all(|index| is_current(*loan, index)))
        .collect::<HashSet<_>>();

    for written in written.values_mut().flatten() {
        if current.contains(&written.loan) {
            written.route = Route::Direct;
        }
    }
}

/// Returns the block that writes each storage which gets a value in only one place. An input gets its value where the body
/// starts. The end of a value is no write, because nothing reads the storage after it.
fn blocks_of_single_writes(unit: &MirUnit, facts: &BodyFacts) -> HashMap<MirStorageId, MirBlockId> {
    let mut found = unit
        .storages_with_ids()
        .filter(|(_, storage)| matches!(storage.kind(), MirStorageKind::Parameter(_)))
        .map(|(storage, _)| (storage, Some(unit.entry())))
        .collect::<HashMap<_, _>>();

    let mut add = |block: MirBlockId, storage, effect| {
        if matches!(effect, MirPlaceEffect::Borrow(BorrowKind::Mutable))
            || changes(effect) && !matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End)
        {
            found
                .entry(storage)
                .and_modify(|written| *written = None)
                .or_insert(Some(block));
        }
    };

    for block in facts.order() {
        let data = unit.block(*block).expect("an ordered block belongs to its body");

        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block lists operations of its body");

            operation
                .kind()
                .for_each_place_effect(|storage, _, effect| add(*block, storage, effect));
        }

        let terminator = data.terminator().kind();

        terminator.for_each_place_effect(|storage, _, effect| add(*block, storage, effect));

        terminator.for_each_successor_edge(|successor| {
            successor.for_each_place_effect(|storage, _, effect| add(*block, storage, effect));
        });
    }

    found
        .into_iter()
        .filter_map(|(storage, block)| Some((storage, block?)))
        .collect()
}
