use std::collections::BTreeMap;

use hashbrown::HashMap;

use bray_ir::{
    MirFieldReference, MirOperationId, MirPlace, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind,
    MirUnit,
};
use bray_symbols::{
    AccessPath, AccessPathRoot, AccessPathStep, BorrowKind, SemanticValueStore, StaticReferenceSelection,
    SymbolOrdinal, TypeData, TypeId,
};

use super::super::dense::DenseIndex;
use super::super::writes::names_static;
use super::analysis::LoanAnalysis;
use super::declared::{BorrowRules, StaticPart};
use super::handed::Given;
use super::model::{Loan, LoanId, LoanOrigin};
use super::places::{Loans, is_shared_reference};
use super::state::{LoanState, is_behind_reference};

/// A part of a static that the result of an operation can lead to.
#[derive(Clone, Debug)]
pub(super) struct CallStatic {
    pub(super) place: MirPlace,
    /// The loan of the part, when the result can hold a borrow of it.
    pub(super) loan: Option<LoanId>,
    /// Whether a reference in the result can lead to where a borrow of the part is stored.
    pub(super) is_behind: bool,
}

impl Loans<'_> {
    /// Returns the static that a loan leads to when code can change what it finds there, also with only a shared borrow.
    fn changeable_static(&self, loan: LoanId) -> Option<&StaticReferenceSelection> {
        let loan = self.loan(loan);

        let storage = self
            .unit
            .storage(loan.place().storage())
            .expect("a borrowed storage belongs to its body");

        let MirStorageKind::Static(reference) = storage.kind() else {
            return None;
        };

        (self.rules.changes_shared)(loan.place().ty()).then_some(reference)
    }

    /// Returns whether a result of a type can lead to a loan only when the body's declaration names a static that it
    /// doesn't name: one that code can change through the result.
    pub(in crate::body) fn leads_to_unnamed_static(&self, loan: LoanId, result: TypeId) -> bool {
        let Some(declared) = self.rules.body else {
            return false;
        };

        let Some(reference) = self.changeable_static(loan) else {
            return false;
        };

        if !(self.rules.changes_shared)(result) && !(self.rules.changes_target)(result) {
            return false;
        }

        let borrow = self.loan(loan);
        let part = borrow.place().projections();

        !declared.statics.iter().any(|entry| {
            names_static(entry, reference, part)
                // The value of a part stands for the borrows in it, not for a borrow of it.
                && (entry.borrow().is_some()
                    || borrow.origin() == LoanOrigin::Static
                    || is_behind_reference(part))
        })
    }

    /// Returns the entry of a `borrows(...)` clause that names the static that a loan leads to, when code can change what it
    /// finds there.
    pub(in crate::body) fn static_entry(&self, loan: LoanId) -> Option<AccessPath> {
        let reference = self.changeable_static(loan)?;
        let loan = self.loan(loan);

        let substitution = reference.substitution();
        let is_generic = !self.values.generic_substitution_data(substitution).bindings().is_empty();
        let root = AccessPathRoot::Static(reference.template().declaration(), is_generic.then_some(substitution));

        let projections = loan.place().projections();
        let path = AccessPath::new(root, entry_steps(projections));

        Some(if loan.origin() == LoanOrigin::Static || is_behind_reference(projections) {
            path
        } else {
            path.borrowed(BorrowKind::Shared)
        })
    }

    /// Returns the parts of statics that the result of an operation can lead to.
    pub(super) fn call_statics(&self, operation: MirOperationId) -> &[CallStatic] {
        self.call_statics.get(&operation).map_or(&[], |parts| parts)
    }
}

impl LoanAnalysis<'_> {
    /// Adds what the result of an operation holds because it leads to statics or to other storage outside the body.
    pub(super) fn add_statics(&self, state: &LoanState, operation: MirOperationId, given: &mut Given) {
        let mut held = self.nothing();
        let mut behind = self.nothing().own;

        for part in self.loans.call_statics(operation) {
            let (storage, projections) = (part.place.storage(), part.place.projections());

            let borrows = if part.loan.is_some() {
                self.borrow(state, &part.place, part.loan)
            } else if self.loans.can_hold(storage, projections) {
                self.copy(state, storage, projections).flat()
            } else {
                continue;
            };

            if part.is_behind {
                behind.union_with(&borrows.own);
            }

            held.add(&borrows);
        }

        // A raw pointer that the operation got can have led to something in the body.
        if given.result.is_empty()
            && let Some(loan) = self.loans.outside.get(&operation)
        {
            held.own.insert(*loan);
            held.inside.insert(*loan);
        }

        given.result.union_with(&held.own);
        given.result_leads_to.union_with(&held.inside);
        given.result_leads_to.union_with(&behind);
    }
}

/// Adds the loans of the parts of statics that the results of operations can borrow, and returns the parts.
pub(super) fn add_call_statics(
    values: &SemanticValueStore,
    rules: &BorrowRules<'_>,
    loans: &mut Vec<Loan>,
    borrowed: &mut HashMap<MirStorageId, Vec<LoanId>>,
) -> HashMap<MirOperationId, Box<[CallStatic]>> {
    let mut add = |operation, part: &StaticPart| {
        let place = &part.place;
        let is_shared = |projection| is_shared_reference(values, projection);

        // A borrow of what lies behind a stored reference is a copy of that reference.
        if let Some(index) = place.projections().iter().position(is_shared) {
            let reference = place.projections()[index].source_type();
            let way = place.projections()[..index].iter().cloned();

            return CallStatic {
                place: MirPlace::new(place.storage(), way, reference),
                loan: None,
                is_behind: part.is_behind,
            };
        }

        let loan = part.is_borrowed.then(|| {
            let loan = LoanId::from_index(loans.len());

            borrowed.entry(place.storage()).or_default().push(loan);

            loans.push(Loan {
                origin: LoanOrigin::Borrow(operation),
                place: place.clone(),
                kind: BorrowKind::Shared,
                carries_borrows: (rules.carries_borrows)(place.ty()),
                takes_named: (rules.names_borrows)(place.ty()),
            });

            loan
        });

        CallStatic {
            place: place.clone(),
            loan,
            is_behind: part.is_behind,
        }
    };

    rules
        .call_statics
        .iter()
        .map(|(operation, parts)| (*operation, parts.iter().map(|part| add(*operation, part)).collect()))
        .collect()
}

/// Adds a loan for each operation whose result can lead to storage outside the body that no declaration names.
pub(super) fn add_outside(
    unit: &MirUnit,
    values: &SemanticValueStore,
    rules: &BorrowRules<'_>,
    loans: &mut Vec<Loan>,
) -> BTreeMap<MirOperationId, LoanId> {
    let mut outside = BTreeMap::new();

    for (operation, storage) in rules.outside {
        let ty = unit
            .storage(*storage)
            .expect("a body has the storage that its calls reach")
            .ty();

        outside.insert(*operation, LoanId::from_index(loans.len()));

        loans.push(Loan {
            origin: LoanOrigin::Outside,
            place: MirPlace::new(*storage, [], ty),
            kind: BorrowKind::Mutable,
            carries_borrows: true,
            takes_named: (rules.names_borrows)(match values.type_data(ty) {
                TypeData::Borrow { target, .. } => *target,
                _ => ty,
            }),
        });
    }

    outside
}

/// Returns the steps of a clause entry that select a part, as far as entries can name it. An entry goes through a borrow
/// without a step for it.
fn entry_steps(part: &[MirProjection]) -> Vec<AccessPathStep> {
    part.iter()
        .filter(|projection| !matches!(projection.kind(), MirProjectionKind::Dereference))
        .map_while(|projection| match projection.kind() {
            MirProjectionKind::Field(MirFieldReference::Struct(field)) => Some(AccessPathStep::Field(*field)),
            MirProjectionKind::TupleField(index) => Some(AccessPathStep::TupleElement(SymbolOrdinal::new(*index))),
            _ => None,
        })
        .collect()
}
