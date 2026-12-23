//! The finalizers and destructors that the ends of values run and that a proof has something to say about.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, LifecycleCallable};
use bray_checker::body::{EndChanges, TypeRequirements, ValueEnding, changed_types};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirAsyncOperation, MirCleanupPlan, MirCleanupScalars, MirEndAction, MirFrameInitializer, MirOperationKind, MirUnit,
};
use bray_lowering::{EndCall, EndCalls, EndedPart, TypeEndCalls};
use bray_symbols::{BorrowKind, CallablePhaseBehaviors, TypeAssociatedLifecycleSlot, TypeData, TypeId};

use super::super::Compilation;
use super::borrow_types::BodyBorrowTypes;
use super::callees::called;
use super::declared_inputs::{Callee, CalleeInputs};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns a body that makes the finalizers and destructors that its cleanup runs as calls of their own, so the proofs
    /// about calls cover them, and returns those calls with it. Returns `None` when no contract of theirs matters to a
    /// proof.
    pub(super) fn exposed_end_calls(
        &self,
        mir: &MirUnit,
        plan: &MirCleanupPlan,
        scalars: &MirCleanupScalars,
        storage: &bray_bound_tree::StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Option<(MirUnit, EndCalls)>, FactQueryError> {
        let changed = changed_types(mir, self.semantic_value_store()?);
        let required = self.type_requirements(changed, cancellation)?;
        let calls = self.end_calls(ended_values(plan), &required, cancellation)?;

        if calls.is_empty() {
            return Ok(None);
        }

        let exposed =
            bray_lowering::expose_end_calls(mir, plan, scalars, self.semantic_value_store()?, storage, &calls)
                .map_err(FactQueryError::MirCapacity)?;

        Ok(Some((exposed, calls)))
    }

    /// Returns what the ends of the values in a body may change besides `calls`, which the body makes itself. This covers
    /// the arguments that the futures which the body makes hold, because ending such a future ends them, and values of
    /// the types in `others`.
    pub(super) fn end_changes(
        &self,
        mir: &MirUnit,
        calls: &EndCalls,
        others: BTreeSet<TypeId>,
        key: &BoundUnitKey,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<TypeId, EndChanges>, FactQueryError> {
        let mut changes = BTreeMap::new();
        let cleanup = self.storage_cleanup_with_cancellation(key.clone(), cancellation)?;
        let checked = cleanup.result().value();

        let captured = mir.operations().iter().flat_map(|operation| match operation.kind() {
            MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => call.arguments(),
            _ => &[],
        });

        let captured =
            captured.map(|argument| mir.operand_type(argument.value()).expect("a captured argument has a type"));

        for ty in mir
            .operations()
            .iter()
            .filter_map(|operation| operation.kind().ended_type())
            .chain(captured)
            .chain(others)
        {
            if let Entry::Vacant(entry) = changes.entry(ty) {
                let effects = self.end_effects_besides(calls, ty, ValueEnding::Whole, checked, known, cancellation)?;

                entry.insert(if effects.changes_outside {
                    EndChanges::Anything
                } else if effects.releases_memory {
                    EndChanges::OwnedMemory
                } else {
                    EndChanges::Nothing
                });
            }
        }

        Ok(changes)
    }

    /// Returns what the ends of values of some types run. Only code whose contract says something to a proof counts, and
    /// code that gets a value of a type in `required`, which has to satisfy what its type requires.
    fn end_calls(
        &self,
        types: BTreeSet<TypeId>,
        required: &TypeRequirements,
        cancellation: &CancellationToken,
    ) -> Result<EndCalls, FactQueryError> {
        let mut pending = types.into_iter().collect::<Vec<_>>();
        let mut calls = BTreeMap::new();

        while let Some(ty) = pending.pop() {
            if calls.contains_key(&ty) {
                continue;
            }

            cancellation.check()?;

            let own = self.own_end_calls(ty, cancellation)?;

            pending.extend(own.parts.iter().map(EndedPart::ty));
            pending.extend(own.finalizer.iter().map(|finalizer| finalizer.callable.result.ty()));
            calls.insert(ty, own);
        }

        let says_something = |call: &EndCall| {
            let behaviors = &call.callable.phase_behaviors;

            !behaviors.invocation().predicate_requirements().is_empty()
                || !behaviors.body().predicate_guarantees().is_empty()
        };

        let mut speaking = BTreeSet::new();

        loop {
            let before = speaking.len();

            for (ty, own) in &calls {
                let mut own_calls = own.finalizer.iter().chain(&own.destructor);

                if own_calls.any(|call| required.contains_key(ty) || says_something(call))
                    || own.parts.iter().any(|part| speaking.contains(&part.ty()))
                    || own
                        .finalizer
                        .as_ref()
                        .is_some_and(|finalizer| speaking.contains(&finalizer.callable.result.ty()))
                {
                    speaking.insert(*ty);
                }
            }

            if speaking.len() == before {
                break;
            }
        }

        calls.retain(|ty, own| {
            own.parts.retain(|part| speaking.contains(&part.ty()));

            speaking.contains(ty)
        });

        Ok(calls)
    }

    /// Returns what the end of a value of a type runs itself, and the parts that end with it. What only runs for a value
    /// whose type isn't known here, or for one behind a pointer, isn't part of it.
    fn own_end_calls(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<TypeEndCalls, FactQueryError> {
        let values = self.semantic_value_store()?;

        let parts = match values.type_data(ty) {
            TypeData::Array { element, length } => vec![EndedPart::Elements {
                element: *element,
                length: values.constant_term_integer(*length).and_then(|length| length.to_u64()),
            }],
            TypeData::OwnedIndirection { target, .. } => vec![EndedPart::Target {
                target: *target,
                pointer: values
                    .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target: *target })
                    .map_err(FactQueryError::SemanticValueStore)?,
            }],
            TypeData::Tuple(_) | TypeData::Nullable(_) => self.ended_parts(ty)?,
            TypeData::Named { definition, substitution } => {
                let representation = self.available_compiler_known_symbols().type_representation(values, ty);

                let has_parts = matches!(
                    representation,
                    None | Some(
                        RepresentationRole::Result
                            | RepresentationRole::RunResult
                            | RepresentationRole::ConversionError
                    )
                );

                if !has_parts || self.raw_buffer_element(*definition, *substitution, cancellation)?.is_some() {
                    return Ok(TypeEndCalls::default());
                }

                let [finalizer, destructor] = [
                    TypeAssociatedLifecycleSlot::Finalizer,
                    TypeAssociatedLifecycleSlot::Destructor,
                ]
                .map(|slot| self.end_call(ty, slot, cancellation));

                let (finalizer, destructor) = (finalizer?, destructor?);

                // The check of the destructor's own body covers the ends of the parts that it leaves.
                let parts = if destructor.is_some() {
                    Vec::new()
                } else {
                    self.ended_parts(ty)?
                };

                return Ok(TypeEndCalls { finalizer, destructor, parts });
            }
            _ => Vec::new(),
        };

        Ok(TypeEndCalls { parts, ..TypeEndCalls::default() })
    }

    /// Returns the parts of a value that end with it, with the last declared one first.
    fn ended_parts(&self, ty: TypeId) -> Result<Vec<EndedPart>, FactQueryError> {
        let parts = self.cleanup_parts(ty)?;

        Ok(parts.into_iter().rev().map(EndedPart::Projection).collect())
    }

    /// Returns the finalizer or the destructor of a declared type, if it has one.
    fn end_call(
        &self,
        ty: TypeId,
        slot: TypeAssociatedLifecycleSlot,
        cancellation: &CancellationToken,
    ) -> Result<Option<EndCall>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.available_compiler_known_symbols();
        let selected = self.selected_lifecycle_signature(ty, slot, &KnownConditions::default(), cancellation)?;

        let Some((callable, signature)) = selected.value() else {
            return Ok(None);
        };

        let mut callable = LifecycleCallable::from_signature(values, symbols, *callable, signature)
            .map_err(FactQueryError::SemanticValueStore)?;

        callable.phase_behaviors = Arc::new(provable(&callable.phase_behaviors));

        let receiver = match values.type_data(callable.receiver) {
            TypeData::Borrow { kind, .. } => (callable.receiver, *kind),
            // A destructor gets the value where it is.
            _ => {
                let target = callable.receiver;

                let borrow = values
                    .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target })
                    .map_err(FactQueryError::SemanticValueStore)?;

                (borrow, BorrowKind::Mutable)
            }
        };

        Ok(Some(EndCall { callable, receiver }))
    }
}

/// Returns the types of the values that a cleanup plan ends whole.
fn ended_values(plan: &MirCleanupPlan) -> BTreeSet<TypeId> {
    let mut types = BTreeSet::new();
    let mut pending = plan.exits().iter().flat_map(|exit| exit.ends()).collect::<Vec<_>>();

    while let Some(end) = pending.pop() {
        match end.action() {
            MirEndAction::Elements(elements) => pending.extend(elements.ends()),
            MirEndAction::OwnedTarget(ends) => pending.extend(ends),
            MirEndAction::Matched(matched) => pending.extend(matched.ends()),
            MirEndAction::Cleanup | MirEndAction::Destroy => {
                types.insert(end.place().ty());
            }
            MirEndAction::ReleaseStorage => {}
        }
    }

    types
}

/// Returns what a type's own finalizer or destructor declares that a proof about its call can use. What it requires
/// follows from what the type requires of every value, which the value satisfies wherever it ends.
fn provable(behaviors: &CallablePhaseBehaviors) -> CallablePhaseBehaviors {
    let guarantees = behaviors.body().predicate_guarantees().iter().copied();

    behaviors.clone().with_predicates(Vec::new(), guarantees)
}

/// Returns the types of the values that calls get through inputs whose type their declaration hides, when code can store
/// a borrow behind the borrows in the value. A call can end such a value.
pub(super) fn hidden_ends(
    mir: &MirUnit,
    callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
    declared: &CalleeInputs,
    types: &BodyBorrowTypes,
) -> impl Iterator<Item = TypeId> {
    mir.operations()
        .iter()
        .filter_map(move |operation| Some((called(operation.kind())?, &declared[&callee(operation.kind())?])))
        .flat_map(|(call, declared)| {
            call.arguments()
                .iter()
                .filter(move |argument| !declared.stores_behind(call.input_position(argument)))
        })
        .map(move |argument| {
            mir.operand_type(argument.value())
                .expect("an input of a call belongs to its body")
        })
        .filter(|ty| types.stored_known.known(*ty))
}
