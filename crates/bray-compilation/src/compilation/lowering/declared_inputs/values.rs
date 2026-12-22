//! Calls of callable values: the lambdas of a body, and values that can come from anywhere.

use std::collections::{HashMap, HashSet};

use bray_bound_tree::BoundUnitKey;
use bray_checker::body::DeclaredInputs;
use bray_ir::{
    MirAnonymousCallableReference, MirCallTarget, MirOperand, MirOperationKind, MirPlaceEffect, MirStorageId,
    MirStorageKind, MirUnit, MirValueId, MirValueOrigin,
};
use bray_symbols::{AccessClauses, BorrowKind, CallablePhaseBehavior, CallableTypeData, TypeData, TypeId};

use super::super::borrows::{TypeContents, called};
use super::callable::{CallTerms, CalleeSource};
use crate::compilation::Compilation;
use crate::compilation::binder::ClauseInputs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns what the calls of callable values in a body rely on. A call of a lambda that the body names itself relies
    /// on the lambda, and any other call on the clauses in the type of the value when there are some.
    pub(in crate::compilation::lowering) fn called_values(
        &self,
        mir: &MirUnit,
    ) -> Result<HashMap<MirOperand, CalleeSource>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut called_values = HashMap::new();

        for operation in mir.operations() {
            let Some(value) = indirect_callee(operation.kind()) else {
                continue;
            };

            if let Some(lambda) = called_lambda(mir, value) {
                called_values.insert(value.clone(), CalleeSource::Lambda(lambda.clone()));

                continue;
            }

            let ty = mir.operand_type(value).expect("a called value belongs to its body");

            if let TypeData::Callable(callable) = values.type_data(ty)
                && has_clauses(callable.phase_behaviors().body())
            {
                called_values.insert(value.clone(), CalleeSource::Value(ty));
            }
        }

        Ok(called_values)
    }

    /// Returns what a lambda says about the borrows it gets, like a function with the same declaration, where the clauses
    /// `limit` limit it more.
    pub(in crate::compilation::lowering) fn lambda_inputs(
        &self,
        key: &BoundUnitKey,
        limit: Option<&AccessClauses>,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let ty = self.anonymous_callable_type(key, cancellation)?;
        let clauses = self.value_clauses(ty, limit)?;
        let terms = self.value_terms(ty, &clauses)?;

        self.inputs_of_terms(&terms, &terms, false, places, completions, cancellation)
    }

    /// Returns what the clauses in the type of a callable value say about the borrows that a call gets, where the clauses
    /// `limit` limit it more.
    pub(super) fn value_inputs(
        &self,
        ty: TypeId,
        limit: Option<&AccessClauses>,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let clauses = self.value_clauses(ty, limit)?;
        let terms = self.value_terms(ty, &clauses)?;

        // The declaration behind the value can know the types that type parameters stand for.
        self.inputs_of_terms(
            &terms,
            &terms,
            true,
            &mut TypeContents::borrows(),
            &mut TypeContents::completions(),
            cancellation,
        )
    }

    fn value_clauses(&self, ty: TypeId, limit: Option<&AccessClauses>) -> Result<AccessClauses, FactQueryError> {
        let clauses = self.value_type(ty)?.phase_behaviors().body().clauses();

        Ok(limit.map_or_else(|| clauses.clone(), |limit| clauses.narrowed_by(limit)))
    }

    fn value_terms<'terms>(
        &self,
        ty: TypeId,
        clauses: &'terms AccessClauses,
    ) -> Result<CallTerms<'terms>, FactQueryError> {
        let callable = self.value_type(ty)?;

        Ok(CallTerms {
            inputs: ClauseInputs::of_type(callable),
            result: Some(callable.result()),
            clauses,
            is_call: false,
            ends_receiver: false,
        })
    }

    /// Returns the type of a callable value.
    pub(in crate::compilation::lowering) fn value_type(&self, ty: TypeId) -> Result<&CallableTypeData, FactQueryError> {
        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(ty) else {
            panic!("a callable value has a callable type: {ty:?}");
        };

        Ok(callable)
    }
}

/// Returns what an operation relies on that calls one of the callable values in `called_values`.
pub(in crate::compilation::lowering) fn called_value(
    called_values: &HashMap<MirOperand, CalleeSource>,
    operation: &MirOperationKind,
) -> Option<CalleeSource> {
    called_values.get(indirect_callee(operation)?).cloned()
}

/// Whether a callable type states what a call can keep or change, for every call or where some entry predicates hold.
fn has_clauses(body: &CallablePhaseBehavior) -> bool {
    !body.clauses().is_empty() || body.execution_promises().iter().any(|promise| !promise.clauses().is_empty())
}

/// Returns the callable value that an operation calls, when it calls one.
fn indirect_callee(operation: &MirOperationKind) -> Option<&MirOperand> {
    match called(operation)?.target() {
        MirCallTarget::Indirect { callee, .. } => Some(callee),
        _ => None,
    }
}

/// Returns the lambda that a value always is: one that is called where it is written, or one in a local that gets no
/// other value.
fn called_lambda<'mir>(mir: &'mir MirUnit, value: &'mir MirOperand) -> Option<&'mir BoundUnitKey> {
    let mut value = value;
    let mut seen = HashSet::new();

    loop {
        match value {
            MirOperand::Copy(place) | MirOperand::Move(place)
                if place.projections().is_empty() && seen.insert(place.storage()) =>
            {
                value = only_value(mir, place.storage())?;
            }
            MirOperand::Value(value) => return lambda(mir, *value),
            _ => return None,
        }
    }
}

/// Returns the value that a local always holds, when the body stores only one in it.
fn only_value(mir: &MirUnit, storage: MirStorageId) -> Option<&MirOperand> {
    if !matches!(mir.storage(storage)?.kind(), MirStorageKind::Local | MirStorageKind::Temporary) {
        return None;
    }

    let mut only = None;

    for operation in mir.operations() {
        match operation.kind() {
            MirOperationKind::Store { destination, value, .. } if destination.storage() == storage => {
                if only.replace(value).is_some() {
                    return None;
                }
            }
            kind if changes_elsewhere(kind, storage) => return None,
            _ => {}
        }
    }

    // A terminator can only fill the storage of what a call returns or hands back.
    for block in mir.blocks() {
        let mut is_changed = false;
        let mut see = |changed, effect| is_changed |= changed == storage && is_change(effect);
        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(|changed, _, effect| see(changed, effect));

        terminator.for_each_successor_edge(|successor| {
            successor.for_each_place_effect(|changed, _, effect| see(changed, effect));
        });

        if is_changed {
            return None;
        }
    }

    only
}

fn changes_elsewhere(kind: &MirOperationKind, storage: MirStorageId) -> bool {
    let mut is_changed = false;

    kind.for_each_place_effect(|changed, _, effect| is_changed |= changed == storage && is_change(effect));

    is_changed
}

/// Whether another value can be in the place after an effect.
const fn is_change(effect: MirPlaceEffect) -> bool {
    matches!(
        effect,
        MirPlaceEffect::Initialize
            | MirPlaceEffect::Assign
            | MirPlaceEffect::Update
            | MirPlaceEffect::Borrow(BorrowKind::Mutable)
    )
}

/// Returns the lambda of this package that a computed value is.
fn lambda(mir: &MirUnit, value: MirValueId) -> Option<&BoundUnitKey> {
    let MirValueOrigin::Operation(operation) = mir.value(value)?.origin() else {
        return None;
    };

    match mir.operation(operation)?.kind() {
        MirOperationKind::AnonymousCallable(MirAnonymousCallableReference::Bound(key)) => Some(key),
        _ => None,
    }
}
