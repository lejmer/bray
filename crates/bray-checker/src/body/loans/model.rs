use bray_ir::{MirOperationId, MirPlace, MirStorageId, MirValueId};
use bray_symbols::BorrowKind;

use super::super::dense::DenseIndex;
use super::state::is_behind_reference;

/// One loan of a body.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LoanId(u32);

impl DenseIndex for LoanId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("loan ids fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX loans"))
    }
}

/// Where a loan comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoanOrigin {
    /// A borrow operation of the body.
    Borrow(MirOperationId),
    /// The borrow that a call lends to the body through the input at this position.
    Lent(u32),
    /// Any borrow that the input at this position already contained when the call began. For a raw pointer, only those
    /// stored where it points.
    Contents(u32),
    /// Any borrow that the raw pointer in the input at this position was made from.
    Pointer(u32),
    /// Any borrow that a part of a static holds. Nothing changes a static in place, so it always leads to what its
    /// initializer borrowed.
    Static,
    /// Any borrow in the result of an operation that leads to storage outside the program. The place is the storage that
    /// stands for the result's contents.
    Outside {
        /// Whether a declaration says that the result leads there. Otherwise a raw pointer does.
        is_named: bool,
    },
    /// The borrow of an earlier input that the default of the parameter with this storage may have made.
    Default(MirStorageId),
}

/// What one loan borrows and how.
#[derive(Clone, Debug)]
pub struct Loan {
    pub(super) origin: LoanOrigin,
    pub(super) place: MirPlace,
    pub(super) kind: BorrowKind,
    pub(super) carries_borrows: bool,
    pub(super) takes_named: bool,
}

impl Loan {
    /// Returns where the loan comes from.
    pub const fn origin(&self) -> LoanOrigin {
        self.origin
    }

    /// Returns whether the borrow is one of the body's own storage or one that the body makes itself, rather than one that
    /// came from outside the body.
    pub(in crate::body) const fn is_made_by_body(&self) -> bool {
        matches!(self.origin, LoanOrigin::Borrow(_) | LoanOrigin::Default(_))
    }

    /// Returns whether the borrowed storage lies behind a reference in the storage of the loan's place. What an input or a
    /// static leads to always does.
    pub(in crate::body) fn is_behind_reference(&self) -> bool {
        !self.is_made_by_body() || is_behind_reference(self.place.projections())
    }

    /// Returns the borrowed place. For a loan of an input, that is the storage of the input, and for one from outside the
    /// storage that stands for the result it came in with.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns whether the loan shares or excludes access to its place.
    pub const fn kind(&self) -> BorrowKind {
        self.kind
    }

    /// Returns whether the borrowed place can contain borrows itself.
    pub(in crate::body) const fn carries_borrows(&self) -> bool {
        self.carries_borrows
    }

    /// Returns whether the borrowed place can take in a borrow that the body itself can name.
    pub(super) const fn takes_named(&self) -> bool {
        self.takes_named
    }
}

/// A storage or value that can hold borrows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::body) enum Holder {
    Storage(MirStorageId),
    Value(MirValueId),
}
