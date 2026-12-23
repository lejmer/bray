use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::super::dense::DenseSet;
use super::model::LoanId;
use super::places::Loans;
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
    /// Returns what a raw pointer that holds this leads to, without what the pointer itself depends on.
    pub(super) fn behind_pointer(self) -> DenseSet<LoanId> {
        let Self { own, mut inside } = self;

        inside.subtract(&own);

        inside
    }

    /// Adds the loans through which code that gets a value of a type, which holds this, may write. It can't write through
    /// a shared borrow unless it `passes_shared` borrows to change what they reach, but it may through what lies inside
    /// the borrowed value.
    pub(super) fn add_written(
        &self,
        loans: &Loans<'_>,
        ty: Option<TypeId>,
        passes_shared: bool,
        into: &mut DenseSet<LoanId>,
    ) {
        let keeps_target = ty.is_some_and(|ty| {
            matches!(
                loans.values().type_data(ty),
                TypeData::Borrow { kind: BorrowKind::Shared, target }
                    if !(passes_shared && (loans.rules.changes_shared)(*target))
            )
        });

        if !keeps_target {
            into.union_with(&self.own);
        }

        into.union_with(&self.inside);
    }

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

    /// Changes each set of loans that the value or a part of it holds.
    pub(super) fn change_sets(&mut self, change: &mut impl FnMut(&mut DenseSet<LoanId>)) {
        change(&mut self.anywhere.own);
        change(&mut self.anywhere.inside);

        for (_, part) in &mut self.parts {
            part.change_sets(change);
        }
    }

    /// Returns the loans that more than one part of the value holds.
    pub(super) fn repeated(&self, loans: &Loans<'_>) -> DenseSet<LoanId> {
        let mut seen = DenseSet::empty(loans.len());
        let mut repeated = DenseSet::empty(loans.len());

        for (_, part) in &self.parts {
            let held = part.clone().flat().own;

            repeated.union_with(&part.repeated(loans));

            for loan in held.iter().filter(|loan| seen.contains(*loan)) {
                repeated.insert(loan);
            }

            seen.union_with(&held);
        }

        repeated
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
