//! What a location writes through the loans that it gets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_ir::{MirPlace, MirProjectionKind};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::loans::{KeptParts, LoanId, LoanState, Loans, SharedChanges};

/// A loan that a location may write through.
pub(in crate::body) struct WrittenLoan {
    pub(in crate::body) loan: LoanId,
    /// The parts of the borrowed place that no write at the location changes.
    pub(super) kept: Option<Arc<[StorageProjection]>>,
    /// Whether the borrowed value itself stays, so that only what its references reach can change.
    pub(in crate::body) is_settled: bool,
    /// Whether the write goes through a shared borrow, so that it changes only atomic and guarded storage.
    pub(super) is_shared: bool,
    /// Whether the loan is a shared borrow of a reference, so that the write changes what the reference reaches.
    is_reached: bool,
    /// The paths to the parts that the write changes, when the loan is shared and they aren't all of the value. Only
    /// they hold atomic or guarded storage.
    pub(super) changed: Option<SharedChanges>,
}

impl WrittenLoan {
    pub(super) const fn new(loan: LoanId, kept: Option<Arc<[StorageProjection]>>) -> Self {
        Self {
            loan,
            kept,
            is_settled: false,
            is_shared: false,
            is_reached: false,
            changed: None,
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

/// The loans that the code at a location gets, with the type of the value that brings them, when it is known.
pub(super) struct GivenLoans {
    len: usize,
    by_type: Vec<(Option<TypeId>, DenseSet<LoanId>)>,
    /// Whether the code can change what a shared borrow leads to, where its storage allows that.
    passes_shared: bool,
    /// Whether the code can reach storage outside the body, and so other borrows of what the inputs reach.
    outside: bool,
}

impl GivenLoans {
    pub(super) fn new(loans: &Loans<'_>, passes_shared: bool, outside: bool) -> Self {
        Self {
            len: loans.len(),
            by_type: Vec::new(),
            passes_shared,
            outside,
        }
    }

    /// Returns the loans that come with values of a type.
    pub(super) fn with(&mut self, ty: Option<TypeId>) -> &mut DenseSet<LoanId> {
        let position = self.by_type.iter().position(|(given, _)| *given == ty).unwrap_or_else(|| {
            self.by_type.push((ty, DenseSet::empty(self.len)));

            self.by_type.len() - 1
        });

        &mut self.by_type[position].1
    }

    pub(super) fn all(&self) -> DenseSet<LoanId> {
        let mut all = DenseSet::empty(self.len);

        for (_, loans) in &self.by_type {
            all.union_with(loans);
        }

        all
    }

    /// Returns the loans that the code can write through. A part stays the same when no value lets the code change it.
    pub(super) fn written(&self, state: &LoanState, loans: &Loans<'_>) -> Box<[WrittenLoan]> {
        let mut written = BTreeMap::new();
        let mut shared = BTreeSet::new();

        for (ty, given) in &self.by_type {
            for loan in state.writable(loans, given, self.passes_shared) {
                if loans.loan(loan).kind() == BorrowKind::Shared {
                    shared.insert(loan);

                    continue;
                }

                let kept = match ty.and_then(|ty| (loans.rules.kept_parts)(loans.loan(loan).place().ty(), ty)) {
                    // The borrowed value stays, and the code gets the loans of what its references reach separately.
                    Some(KeptParts::Whole) => continue,
                    Some(KeptParts::Fields(fields)) => Some(fields),
                    None => None,
                };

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
            self.by_type
                .iter()
                .flat_map(|(_, given)| given.iter())
                .chain((0..loans.len()).map(LoanId::from_index).filter(|_| self.outside))
                .filter(|loan| self.passes_shared && changes_reached(loans, *loan)),
        );

        written
            .into_iter()
            .map(|(loan, kept)| WrittenLoan::new(loan, kept))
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
