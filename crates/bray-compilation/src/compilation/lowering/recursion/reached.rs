//! The bodies of this package that an operation can run.

use std::collections::{BTreeSet, HashSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::ValueEnding;
use bray_checker::semantic_unit_context;
use bray_ir::{
    MirAnonymousCallableReference, MirAsyncOperation, MirCallableSelection, MirEndAction, MirFrameInitializer,
    MirHelperReference, MirOperation, MirOperationKind, MirStorage, MirStorageKind, MirUnit, MirValue, MirValueEnd,
};
use bray_symbols::{
    CallableInstanceData, CallableSymbolId, GenericOwnerId, GenericSubstitutionId, ImplementationInstanceId,
    ImplementationRequirementKey, ImplementationSelection, ImplementationSymbolId, SelfTypeContext,
    TraitCallableMemberSymbolId, TypeData, TypeId,
};

use super::super::super::Compilation;
use super::super::reports::ReachedByEnd;
use crate::compilation::implementation::{
    implementation_callable_instance, implementation_fulfillments, implementation_instance_requirement,
    matching_implementation_witness, witness_callable,
};
use crate::fact::{CancellationToken, FactQueryError};

/// What an operation can run.
#[derive(Default)]
pub(super) struct Reached {
    /// The bodies of this package, and what each one gets.
    bodies: BTreeSet<(BoundUnitKey, Inputs)>,
    /// The implementations whose members have been added.
    witnesses: HashSet<ImplementationInstanceId>,
    /// The types of the values whose ends have been added.
    ended: HashSet<(TypeId, Inputs)>,
}

impl Reached {
    pub(super) fn into_bodies(self) -> impl Iterator<Item = (BoundUnitKey, Inputs)> {
        self.bodies.into_iter()
    }
}

/// What a body gets that an operation runs.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Inputs {
    /// The operands of the operation.
    Operands,
    /// The value that ends.
    Ended,
    /// Something inside of the value that ends.
    EndedPart,
    /// Values that nothing is known about.
    Anything,
}

impl Compilation {
    /// Adds what an operation runs.
    pub(super) fn add_operation(
        &self,
        operation: &MirOperation,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let (call, inputs) = match operation.kind() {
            MirOperationKind::Call(call) => (call.callable_selection(), Inputs::Operands),
            MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => (call.callable_selection(), Inputs::Anything),
            _ => (None, Inputs::Anything),
        };

        if let Some(call) = call {
            self.add_selection(&call, inputs, reached, cancellation)?;
        }

        for helper in operation.kind().helper_references() {
            if let Some(ty) = helper.lifecycle_type() {
                self.add_ended(ty, ValueEnding::Whole, reached, cancellation)?;
            }

            match helper {
                MirHelperReference::AnonymousCallable(MirAnonymousCallableReference::Bound(lambda)) => {
                    reached.bodies.insert((lambda, Inputs::Anything));
                }
                MirHelperReference::DeclaredCallable(callable) => {
                    self.add_callable(callable.instance(), &[], Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::TypeForm(callable) | MirHelperReference::Conversion(callable) => {
                    self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::TraitViewEntry(entry) => {
                    self.add_selection(entry.callable(), Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::DefaultValue(provider) => {
                    let default = self.declared_unit_key(provider.symbol(), BoundUnitKind::RuntimeDefault)?;

                    reached.bodies.extend(default.map(|body| (body, Inputs::Anything)));
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// Adds what the requirements of the traits call that a body relies on.
    pub(super) fn add_relied_requirements(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let context = semantic_unit_context(self.symbol_graph()?, bound.result().value());
        let mut traits = self.requiring_traits(&context, cancellation)?;

        let types = mir
            .storages()
            .iter()
            .map(MirStorage::ty)
            .chain(mir.values().iter().map(MirValue::ty))
            .map(|ty| values.unborrowed_type(ty))
            .collect::<BTreeSet<_>>();

        for ty in types {
            traits.extend(self.viewed_requiring_traits(ty, key, cancellation)?);
        }

        for implemented in traits {
            for callable in self.requirement_calls(implemented, cancellation)? {
                self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?;
            }
        }

        Ok(())
    }

    /// Adds the initializer of the static that a storage is. A body that reads the static can call what the initializer
    /// names, because a static keeps the functions that it holds.
    pub(super) fn add_static(&self, storage: &MirStorage, reached: &mut Reached) -> Result<(), FactQueryError> {
        if let MirStorageKind::Static(selected) | MirStorageKind::NativeStatic(selected) = storage.kind() {
            let initializer = self.static_initializer_key(selected.template().declaration())?;

            reached.bodies.extend(initializer.map(|body| (body, Inputs::Anything)));
        }

        Ok(())
    }

    /// Adds what a planned end of a value runs.
    pub(super) fn add_end(
        &self,
        end: &MirValueEnd,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let ty = end.place().ty();

        let parts = match end.action() {
            MirEndAction::Cleanup => return self.add_ended(ty, ValueEnding::Whole, reached, cancellation),
            MirEndAction::Destroy => return self.add_ended(ty, ValueEnding::Destruction, reached, cancellation),
            MirEndAction::ReleaseStorage => return self.add_ended(ty, ValueEnding::Storage, reached, cancellation),
            MirEndAction::OwnedTarget(ends) => ends,
            MirEndAction::Elements(elements) => elements.ends(),
            MirEndAction::Matched(matched) => matched.ends(),
        };

        let mut inside = Reached::default();

        for part in parts {
            self.add_end(part, &mut inside, cancellation)?;
        }

        reached.bodies.extend(inside.into_bodies().map(|(body, inputs)| {
            let is_part = inputs == Inputs::Ended;

            (
                body,
                if is_part {
                    Inputs::EndedPart
                } else {
                    inputs
                },
            )
        }));

        Ok(())
    }

    /// Adds the declaration that a call selects. A member of a trait leads to the selected implementation.
    fn add_selection(
        &self,
        selection: &MirCallableSelection,
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let callable = selection.reference().instance();
        let available = selection.witnesses();

        let Some(requirement) = selection.trait_dispatch() else {
            return self.add_callable(callable, available, inputs, reached, cancellation);
        };

        let context = self.binding_context(cancellation)?;

        let Some(witness) = matching_implementation_witness(&context, requirement, available)? else {
            // An implementation of the trait can keep both the default body that makes the call and the one it calls.
            return if self.is_about_implementer(requirement)? {
                self.add_callable(callable, available, inputs, reached, cancellation)
            } else {
                Ok(())
            };
        };

        let member = self
            .semantic_value_store()?
            .intern_callable_instance(callable)
            .map_err(FactQueryError::SemanticValueStore)?;

        let selected = witness_callable(&context, member, requirement, witness)?;

        let Some((callable, owner, _)) = selected else {
            return Ok(());
        };

        // A default body can call every member of the implementation.
        if matches!(owner, SelfTypeContext::Trait(_)) {
            self.add_witness(witness, reached, cancellation)?;
        }

        self.add_callable(callable, available, inputs, reached, cancellation)
    }

    /// Whether a trait requires something of the type that implements it.
    fn is_about_implementer(&self, requirement: ImplementationRequirementKey) -> Result<bool, FactQueryError> {
        Ok(matches!(
            self.semantic_value_store()?.type_data(requirement.subject()),
            TypeData::ContextualSelf(SelfTypeContext::Trait(_))
        ))
    }

    /// Adds a declaration, and the implementations that it gets for its constraints.
    fn add_callable(
        &self,
        callable: CallableInstanceData,
        available: &[ImplementationInstanceId],
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let symbol = callable.definition().callable_symbol();

        self.add_body(symbol, inputs, reached)?;

        let symbol = symbol.into_any();

        // A member also uses what the constraints of its implementation require.
        let implementation = self
            .binding_context(cancellation)?
            .symbols()
            .containing_symbol(symbol)
            .and_then(ImplementationSymbolId::try_from_any)
            .map(ImplementationSymbolId::into_any);

        for owner in [Some(symbol), implementation].into_iter().flatten() {
            if let Some(owner) = GenericOwnerId::try_new(owner) {
                self.add_constraints(owner, callable.substitution(), available, reached, cancellation)?;
            }
        }

        Ok(())
    }

    fn add_body(
        &self,
        callable: CallableSymbolId,
        inputs: Inputs,
        reached: &mut Reached,
    ) -> Result<(), FactQueryError> {
        let body = self.declared_unit_key(callable.into_any(), BoundUnitKind::CallableBody)?;

        reached.bodies.extend(body.map(|body| (body, inputs)));

        Ok(())
    }

    /// Adds the members of the implementations that the constraints of a declaration need. The declaration can call them
    /// with anything.
    fn add_constraints(
        &self,
        owner: GenericOwnerId,
        substitution: GenericSubstitutionId,
        available: &[ImplementationInstanceId],
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let requirements = self.constraint_requirements(owner, substitution, cancellation)?;

        if requirements.value().is_empty() {
            return Ok(());
        }

        let context = self.binding_context(cancellation)?;

        for requirement in requirements.value() {
            if let Some(witness) = matching_implementation_witness(&context, *requirement, available)? {
                self.add_witness(witness, reached, cancellation)?;
            } else if self.is_about_implementer(*requirement)? {
                for member in self.trait_members(*requirement, cancellation)? {
                    self.add_body(member.into(), Inputs::Anything, reached)?;
                }
            } else {
                let selection = self.implementation_selection_result_with_cancellation(*requirement, cancellation)?;

                // Otherwise it comes from a constraint of the caller, whose own callers select the implementation.
                if let ImplementationSelection::Selected(witness) = selection.value() {
                    self.add_witness(*witness, reached, cancellation)?;
                }
            }
        }

        Ok(())
    }

    /// Adds every member of an implementation, and of those that its own constraints need.
    fn add_witness(
        &self,
        witness: ImplementationInstanceId,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        if !reached.witnesses.insert(witness) {
            return Ok(());
        }

        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let instance = values.implementation_instance_data(witness);
        let fulfillments = implementation_fulfillments(&context, instance.definition())?;
        let requirement = implementation_instance_requirement(&context, witness)?;
        let application = values.trait_application_data(requirement.trait_application());

        for member in self.trait_members(requirement, cancellation)? {
            let selected = implementation_callable_instance(
                &context,
                fulfillments.callables,
                member,
                application.substitution(),
                instance.substitution(),
            )?;

            if let Some(selected) = selected {
                self.add_body(selected.instance().definition().callable_symbol(), Inputs::Anything, reached)?;
            }
        }

        match GenericOwnerId::try_new(instance.definition().into_any()) {
            Some(owner) => self.add_constraints(owner, instance.substitution(), &[], reached, cancellation),
            None => Ok(()),
        }
    }

    fn trait_members(
        &self,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TraitCallableMemberSymbolId>, FactQueryError> {
        let definition = self
            .semantic_value_store()?
            .trait_application_data(requirement.trait_application())
            .definition();

        let context = self.binding_context(cancellation)?;

        Ok(context
            .symbols()
            .trait_symbol(definition)
            .map_or_else(Vec::new, |symbol| symbol.callable_members().to_vec()))
    }

    /// Adds what the end of a value runs, with the ends of everything that ends with it.
    fn add_ended(
        &self,
        ty: TypeId,
        ending: ValueEnding,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let mut pending = vec![(ty, ending, Inputs::Ended)];

        while let Some((ty, ending, inputs)) = pending.pop() {
            cancellation.check()?;

            if ending == ValueEnding::Whole && !reached.ended.insert((ty, inputs)) {
                continue;
            }

            let mut own = ReachedByEnd::default();

            self.own_end_effects(ty, ending, &mut own, cancellation)?;

            for callable in own.release {
                self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?;
            }

            if ending == ValueEnding::Storage {
                continue;
            }

            for callable in own.lifecycle {
                self.add_callable(callable, &[], inputs, reached, cancellation)?;
            }

            // Its finalizer and its destructor can use what the constraints of the type require.
            if let TypeData::Named { definition, substitution } = self.semantic_value_store()?.type_data(ty)
                && let Some(owner) = GenericOwnerId::try_new((*definition).into_any())
            {
                self.add_constraints(owner, *substitution, &[], reached, cancellation)?;
            }

            let inside = if inputs == Inputs::Ended {
                Inputs::EndedPart
            } else {
                inputs
            };

            pending.extend(own.contents.into_iter().map(|ty| (ty, ValueEnding::Whole, inside)));
            pending.extend(own.results.into_iter().map(|ty| (ty, ValueEnding::Whole, Inputs::Anything)));
        }

        Ok(())
    }
}
