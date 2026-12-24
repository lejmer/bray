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
    pub(super) fn changeable_static(&self, loan: LoanId) -> Option<&StaticReferenceSelection> {
        let reference = self.static_of(loan)?;

        (self.rules.changes_shared)(self.loan(loan).place().ty()).then_some(reference)
    }

    /// Returns whether what a loan borrows is a part of a static, or is stored in one.
    pub(super) fn is_in_static(&self, loan: LoanId) -> bool {
        self.static_of(loan).is_some()
    }

    /// Returns whether a loan leads to storage outside the program because a declaration says so.
    pub(super) fn is_external(&self, loan: LoanId) -> bool {
        matches!(self.loan(loan).origin(), LoanOrigin::Outside { is_named: true })
    }

    /// Returns whether a declaration says that some result in the body leads outside the program.
    pub(in crate::flow) fn names_external(&self) -> bool {
        self.outside.values().any(|loan| self.is_external(*loan))
    }

    /// Returns whether a loan leads to a static or outside the program, where callers count on it that a call stores no
    /// borrow through which code can change that in what the loan `target` borrows.
    pub(super) fn stays_out_of(&self, loan: LoanId, target: LoanId) -> bool {
        let taker = self.loan(target);

        if self.is_in_static(target) {
            return false;
        }

        let leads_there = if self.is_external(loan) {
            !matches!(taker.origin(), LoanOrigin::Outside { .. })
        } else {
            self.changeable_static(loan).is_some()
        };

        leads_there && taker.takes_named() && self.can_change(loan, taker.place().ty())
    }

    /// Returns whether a value of a type has a place for a borrow through which code can change what a loan leads to. For a
    /// static, a raw pointer counts too.
    pub(in crate::flow) fn can_change(&self, loan: LoanId, ty: TypeId) -> bool {
        if self.is_external(loan) {
            (self.rules.changes_borrowed)(ty)
        } else {
            (self.rules.leads_to_changes)(ty)
        }
    }

    /// Returns whether a loan leads to a static that has one instance for each thread.
    pub(in crate::flow) fn stays_on_thread(&self, loan: LoanId) -> bool {
        let Some(selection) = self.static_of(loan) else {
            return false;
        };

        let declaration = selection.template().declaration();

        if self.loan(loan).is_behind_reference() {
            (self.rules.contents_stay_on_thread)(declaration)
        } else {
            (self.rules.stays_on_thread)(declaration)
        }
    }

    fn static_of(&self, loan: LoanId) -> Option<&StaticReferenceSelection> {
        let storage = self
            .unit
            .storage(self.loan(loan).place().storage())
            .expect("a borrowed storage belongs to its body");

        match storage.kind() {
            MirStorageKind::Static(reference) => Some(reference),
            _ => None,
        }
    }

    /// Returns whether a result of a type can lead to a loan only when the body's declaration has an entry that it doesn't
    /// have: for a static, or for the storage outside the program, that code can change through the result.
    pub(in crate::flow) fn leads_to_unnamed_storage(&self, loan: LoanId, result: TypeId) -> bool {
        let Some(declared) = self.rules.body else {
            return false;
        };

        if self.is_external(loan) {
            return self.can_change(loan, result)
                && declared.outside.iter().all(|entry| *entry.root() != AccessPathRoot::External);
        }

        let Some(reference) = self.changeable_static(loan) else {
            return false;
        };

        if !self.can_change(loan, result) {
            return false;
        }

        let borrow = self.loan(loan);
        let part = borrow.place().projections();

        !declared.outside.iter().any(|entry| {
            names_static(entry, reference, part)
                // The value of a part stands for the borrows in it, not for a borrow of it.
                && (entry.borrow().is_some()
                    || borrow.origin() == LoanOrigin::Static
                    || is_behind_reference(part))
        })
    }

    /// Returns the entry of a `borrows(...)` clause that names what a loan leads to: storage outside the program, or a
    /// static when code can change what it finds there.
    pub(in crate::flow) fn outside_entry(&self, loan: LoanId) -> Option<AccessPath> {
        if self.is_external(loan) {
            return Some(AccessPath::new(AccessPathRoot::External, []));
        }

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
    /// Adds what the result of an operation holds because it leads to statics or outside the program.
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
        if let Some(loan) = self.loans.outside.get(&operation)
            && (self.loans.is_external(*loan) || given.result.is_empty())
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

/// Adds a loan for each operation whose result can lead to storage outside the program.
pub(super) fn add_outside(
    unit: &MirUnit,
    values: &SemanticValueStore,
    rules: &BorrowRules<'_>,
    loans: &mut Vec<Loan>,
) -> BTreeMap<MirOperationId, LoanId> {
    let mut outside = BTreeMap::new();

    for (operation, result) in rules.outside {
        let ty = unit
            .storage(result.storage)
            .expect("a body has the storage that its calls reach")
            .ty();

        outside.insert(*operation, LoanId::from_index(loans.len()));

        loans.push(Loan {
            origin: LoanOrigin::Outside { is_named: result.is_named },
            place: MirPlace::new(result.storage, [], ty),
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
