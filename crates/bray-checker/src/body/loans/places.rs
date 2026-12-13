use bray_ir::{
    MirOperand, MirOperationId, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId, MirUnit,
    MirValueId,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData, TypeId};
use hashbrown::{HashMap, HashSet};

use super::super::dense::DenseIndex;
use super::super::facts::BodyFacts;
use super::super::terms::value_id;
use super::declared::BorrowRules;

/// One loan of a body: the borrow that one borrow operation creates.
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

/// What one loan borrows and how.
#[derive(Clone, Debug)]
pub struct Loan {
    operation: MirOperationId,
    place: MirPlace,
    kind: BorrowKind,
    carries_borrows: bool,
}

impl Loan {
    /// Returns the borrow operation that creates the loan.
    pub const fn operation(&self) -> MirOperationId {
        self.operation
    }

    /// Returns the borrowed place.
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
}

/// A storage or value that can hold borrows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::body) enum Holder {
    Storage(MirStorageId),
    Value(MirValueId),
}

/// The loans of one body, one for each borrow of the program, and what can hold them.
///
/// A pointer that lowering makes to reach a place is no borrow of the program. An access through it is an access to the
/// place it addresses, so such a pointer creates no loan and holds none. A borrow of a place behind a shared reference
/// creates no loan either. Nothing can change that place while the reference's own borrow lasts, and the new borrow
/// holds that one too.
#[derive(Clone)]
pub struct Loans<'body> {
    unit: &'body MirUnit,
    pub(super) values: &'body SemanticValueStore,
    pub(super) rules: BorrowRules<'body>,
    pub(super) loans: Box<[Loan]>,
    created: HashMap<MirValueId, LoanId>,
    borrowed: HashMap<MirStorageId, Box<[LoanId]>>,
    pub(super) holders: Box<[Holder]>,
    /// The row of what is inside each holder, for a holder whose references can lead to further borrows.
    pub(super) inside_rows: Box<[Option<usize>]>,
    /// The position in `holders` of each storage and value that can hold a borrow.
    storage_rows: Box<[Option<usize>]>,
    value_rows: Box<[Option<usize>]>,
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
        let carries_borrows = rules.carries_borrows;
        let addresses = |storage| unit.storage(storage).is_some_and(|storage| storage.addresses().is_some());

        let pointers = unit
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::Store { destination, value: MirOperand::Value(value), .. }
                    if destination.projections().is_empty() && addresses(destination.storage()) =>
                {
                    Some(*value)
                }
                _ => None,
            })
            .collect::<HashSet<_>>();

        let is_shared_reference = |projection: &MirProjection| {
            matches!(projection.kind(), MirProjectionKind::Dereference)
                && matches!(
                    values.type_data(projection.source_type()),
                    TypeData::Borrow { kind: BorrowKind::Shared, .. }
                )
        };

        let mut loans = Vec::new();
        let mut created = HashMap::new();
        let mut borrowed = HashMap::<_, Vec<_>>::new();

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

            let (storage, projections) = facts.move_paths().named(place.storage(), place.projections());

            if projections.iter().any(is_shared_reference) {
                continue;
            }

            let loan = LoanId::from_index(loans.len());

            created.insert(result, loan);
            borrowed.entry(storage).or_default().push(loan);

            loans.push(Loan {
                operation: operation_id,
                place: MirPlace::new(storage, projections.iter().cloned(), place.ty()),
                kind: *kind,
                carries_borrows: carries_borrows(place.ty()),
            });
        }

        let mut holders = Vec::new();
        let mut inside_rows = Vec::new();
        let mut inside = 0..;

        let mut row = |holder, ty, holds: bool| {
            (holds && carries_borrows(ty)).then(|| {
                let leads_further = match values.type_data(ty) {
                    TypeData::Borrow { target, .. } => carries_borrows(*target),
                    _ => true,
                };

                holders.push(holder);
                inside_rows.push(leads_further.then(|| inside.next().expect("rows are unlimited")));

                holders.len() - 1
            })
        };

        let storage_rows = unit
            .storages_with_ids()
            .map(|(id, storage)| row(Holder::Storage(id), storage.ty(), storage.addresses().is_none()))
            .collect();

        let value_rows = unit
            .values()
            .iter()
            .enumerate()
            .map(|(index, value)| row(Holder::Value(value_id(unit.unit(), index)), value.ty(), true))
            .collect();

        Self {
            unit,
            values,
            rules,
            loans: loans.into_boxed_slice(),
            created,
            borrowed: borrowed
                .into_iter()
                .map(|(storage, loans)| (storage, loans.into_boxed_slice()))
                .collect(),
            holders: holders.into_boxed_slice(),
            inside_rows: inside_rows.into_boxed_slice(),
            storage_rows,
            value_rows,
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

    /// Returns one loan.
    pub fn loan(&self, loan: LoanId) -> &Loan {
        &self.loans[loan.index()]
    }

    /// Returns the loan that a borrow operation creates, from its result.
    pub(in crate::body) fn created_by(&self, value: MirValueId) -> Option<LoanId> {
        self.created.get(&value).copied()
    }

    /// Returns the loans of a storage and its parts, including what is behind references in it.
    pub(in crate::body) fn borrowing(&self, storage: MirStorageId) -> &[LoanId] {
        self.borrowed.get(&storage).map_or(&[], |loans| loans)
    }

    /// Returns whether a value of a type can contain a borrow.
    pub(in crate::body) fn carries_borrows(&self, ty: TypeId) -> bool {
        (self.rules.carries_borrows)(ty)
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

    pub(super) fn storage_row(&self, storage: MirStorageId) -> Option<usize> {
        self.storage_rows[slot(storage.slot())]
    }

    pub(super) fn value_row(&self, value: MirValueId) -> Option<usize> {
        self.value_rows[slot(value.slot())]
    }
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
