use bray_declarations::SyntaxAnchor;
use bray_ir::{MirOperand, MirOperationId, MirOperationKind};
use bray_symbols::{SemanticValueStoreError, TypeId};

use super::temporaries::HandedOn;
use crate::body::accesses::BodyOwnership;
use crate::body::dataflow::{BodyLocation, body_block, body_operation};
use crate::body::dense::DenseSet;
use crate::body::known::ContractCall;
use crate::body::loans::{LoanAnalysis, LoanId, LoanOrigin};
use crate::body::obligations::Obligations;
use crate::body::terms::{BodyTerms, BodyValueName};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A value that a body moves out through a raw pointer whose place it doesn't know exactly, and never puts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnrestoredMove {
    /// The raw read, or the call that got the pointer.
    pub moved: SyntaxAnchor,
    /// Where the body needs the value again. A body that returns or fails without it has no source for that.
    pub needed: Option<SyntaxAnchor>,
    /// The type of the value.
    pub ty: TypeId,
}

/// What the types of the moved values say.
pub struct MovedTypes<'types, E> {
    /// Whether a value of a type stays in its storage when a raw read or a call takes it out.
    pub is_copyable: &'types dyn Fn(TypeId) -> Result<bool, E>,
    /// Whether storage of the first type may hold a value of the second, or be a part of one.
    pub may_store: &'types dyn Fn(TypeId, TypeId) -> Result<bool, E>,
    /// Whether the end of a value may run code or release memory.
    pub needs_cleanup: &'types dyn Fn(TypeId) -> bool,
}

/// An operation that may move a value out of storage that the body can't name exactly.
pub(super) struct RawMove {
    pub(super) operation: MirOperationId,
    pub(super) pointer: ExecutionCondition,
    pub(super) ty: TypeId,
    /// The borrows that the pointer may have been made from.
    pub(super) loans: Vec<LoanId>,
    /// The borrow that names exactly the place of the value.
    pub(super) exact: Option<LoanId>,
}

/// Finds the raw moves of a body whose place the analyses of its own storage don't see.
pub(super) fn raw_moves<E>(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
    terms: &BodyTerms<'_>,
    types: &MovedTypes<'_, E>,
    handed_on: &HandedOn,
) -> Result<Vec<RawMove>, E>
where
    E: From<SemanticValueStoreError>,
{
    let BodyOwnership { unit, facts, loans, .. } = ownership;
    let analysis = LoanAnalysis::new(unit, facts, &loans.loans);
    let mut moves = Vec::new();

    for block in facts.order() {
        let mut moving = Vec::new();

        for id in body_block(unit, *block).operations() {
            for (pointer, ty) in moved_out(ownership, obligations, terms, types, *id)? {
                moving.push((*id, pointer, ty));
            }
        }

        if moving.is_empty() {
            continue;
        }

        let mut held = Vec::new();

        loans.held.replay(&analysis, unit, *block, |location, state| {
            for (id, pointer, ty) in &moving {
                if location == BodyLocation::Operation(*id) {
                    held.push((*id, *pointer, *ty, analysis.operand(state, pointer)));
                }
            }
        });

        for (operation, pointer, ty, held) in held {
            let location = BodyLocation::Operation(operation);
            let term = terms.operand_at(location, pointer);
            let borrow = handed_on.addressed_borrow(unit, &term);

            // A pointer that still has the type of the place that it was made from addresses exactly that place.
            let is_exact = matches!(term.kind(), ExecutionConditionKind::BodyValue(name, made)
                if Some(*made) == unit.operand_type(pointer)
                    && (matches!(name, BodyValueName::Address(_)) || borrow.is_some()));

            let loans = owning_loans(ownership, is_exact, ty, &held, types.may_store)?;

            if !loans.is_empty() {
                let exact = loans.iter().copied().find(|id| {
                    borrow.is_some_and(|it| ownership.loans.loans.loan(*id).origin() == LoanOrigin::Borrow(it))
                });

                moves.push(RawMove { operation, pointer: term, ty, loans, exact });
            }
        }
    }

    Ok(moves)
}

/// Returns the pointers through which an operation may move a value out of storage, with the type of the value.
fn moved_out<'body, E>(
    ownership: &BodyOwnership<'body>,
    obligations: &Obligations<'_>,
    terms: &BodyTerms<'_>,
    types: &MovedTypes<'_, E>,
    id: MirOperationId,
) -> Result<Vec<(&'body MirOperand, TypeId)>, E>
where
    E: From<SemanticValueStoreError>,
{
    let BodyOwnership { unit, loans, .. } = ownership;
    let operation = body_operation(unit, id);

    if let MirOperationKind::Memory(memory) = operation.kind() {
        let moved = memory.kind().moving_read_type().filter(|_| memory.accessed().is_none());

        return Ok(moved.map(|ty| (&memory.operands()[0], ty)).into_iter().collect());
    }

    let Some(call) = ContractCall::of(operation).filter(|_| !terms.other_code(id).is_nothing()) else {
        return Ok(Vec::new());
    };

    let pointee = |argument: &MirOperand| {
        unit.operand_type(argument)
            .and_then(|ty| (loans.loans.rules.raw_pointer_target)(ty))
    };

    let arguments = call.arguments();

    if !arguments.iter().flatten().any(|argument| pointee(argument).is_some()) {
        return Ok(Vec::new());
    }

    // What a call needs and doesn't promise to leave in its place may be gone afterwards.
    let values = obligations.premises.addressed_values(&call)?;
    let mut moved = Vec::new();

    for (position, argument) in arguments.into_iter().enumerate() {
        if let Some((argument, ty)) = argument.and_then(|argument| Some((argument, pointee(argument)?)))
            && values.required[position]
            && !values.ensured[position]
            && !(types.is_copyable)(ty)?
        {
            moved.push((argument, ty));
        }
    }

    Ok(moved)
}

/// Returns the borrows behind which the value that a pointer addresses may have its owner.
fn owning_loans<E>(
    ownership: &BodyOwnership<'_>,
    is_exact: bool,
    moved: TypeId,
    held: &DenseSet<LoanId>,
    may_store: &dyn Fn(TypeId, TypeId) -> Result<bool, E>,
) -> Result<Vec<LoanId>, E> {
    let loans = &ownership.loans.loans;

    let mut found = Vec::new();
    let mut is_behind_reference = false;

    for id in held.iter() {
        let loan = loans.loan(id);

        let is_owner = match loan.origin() {
            LoanOrigin::Borrow(_) if is_exact => true,
            LoanOrigin::Borrow(_) | LoanOrigin::Default(_) | LoanOrigin::Static => may_store(loan.place().ty(), moved)?,
            LoanOrigin::Lent(_) => may_store(loans.values().unborrowed_type(loan.place().ty()), moved)?,
            LoanOrigin::Contents(_) | LoanOrigin::Pointer(_) | LoanOrigin::Outside { .. } => false,
        };

        if is_owner {
            is_behind_reference |= loan.is_made_by_body() && loan.is_behind_reference();
            found.push(id);
        }
    }

    // The storage behind a reference belongs to whatever the reference was made from.
    if is_behind_reference {
        found = held
            .iter()
            .filter(|id| match loans.loan(*id).origin() {
                // An input that has only raw pointers leads to no owner that a reference reaches.
                LoanOrigin::Contents(_) | LoanOrigin::Outside { .. } => {
                    loans.carries_references(loans.loan(*id).place().ty())
                }
                LoanOrigin::Pointer(_) => false,
                LoanOrigin::Borrow(_) | LoanOrigin::Default(_) | LoanOrigin::Static | LoanOrigin::Lent(_) => true,
            })
            .collect();
    }

    Ok(found)
}
