//! The bodies of this package that an operation can run.

use std::collections::{BTreeSet, HashSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::flow::{ConstantCallee, ValueEnding, condition_callees};
use bray_checker::semantic_unit_context;
use bray_codegen::{child_constants, demanded_constants};
use bray_ir::{
    MirAnonymousCallableReference, MirAsyncOperation, MirCallableSelection, MirEndAction, MirFrameInitializer,
    MirHelperReference, MirOperation, MirOperationKind, MirStorage, MirStorageKind, MirUnit, MirValue, MirValueEnd,
};
use bray_lowering::TypeFormPart;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableSymbolId, ConstantCallable, ConstantCode, ConstantTermData,
    ConstantValueKind, DefaultValueProvider, ExactSymbolId, GenericOwnerId, GenericSubstitutionId,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection, ImplementationSymbolId,
    SelfTypeContext, TraitCallableMemberSymbolId, TypeData, TypeId,
};

use super::super::super::Compilation;
use super::super::super::operation::trait_declaration;
use super::super::reports::ReachedByEnd;
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::{
    ConstraintRequirement, implementation_callable_instance, implementation_fulfillments,
    implementation_instance_requirement, matching_implementation_witness, witness_callable,
};
use crate::fact::{CancellationToken, FactQueryError};

/// What an operation can run.
#[derive(Default)]
pub(super) struct Reached {
    /// The bodies of this package, also those that generic code could run because of what its constraints get.
    bodies: BTreeSet<BoundUnitKey>,
    pub(super) calls: Vec<ReachedCall>,
    /// The implementations whose members have been added to the bodies.
    witnesses: HashSet<ImplementationInstanceId>,
    /// The types of the values whose ends have been added.
    ended: HashSet<(TypeId, Inputs)>,
}

impl Reached {
    pub(super) fn into_bodies(self) -> BTreeSet<BoundUnitKey> {
        self.bodies
    }

    fn add_body(&mut self, body: BoundUnitKey, inputs: Inputs) {
        self.bodies.insert(body.clone());

        self.calls.push(ReachedCall {
            callee: Callee::Code(Code::Body(body)),
            inputs,
            evidence: Vec::new(),
        });
    }
}

/// A call that an operation makes.
#[derive(Clone)]
pub(super) struct ReachedCall {
    pub(super) callee: Callee,
    pub(super) inputs: Inputs,
    /// What each constraint of the called declaration gets.
    pub(super) evidence: Vec<ConstraintEvidence>,
}

#[derive(Clone)]
pub(super) enum Callee {
    Code(Code),
    /// A member of the trait that a constraint of the caller requires.
    Member {
        requirement: ImplementationRequirementKey,
        member: TraitCallableMemberSymbolId,
    },
}

/// The code of a declaration.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Code {
    /// A body of this package.
    Body(BoundUnitKey),
    /// What another package or the language itself has for a callable. Only its interface says something about it.
    Unseen(CallableSymbolId),
}

impl Code {
    pub(super) const fn body(&self) -> Option<&BoundUnitKey> {
        match self {
            Self::Body(body) => Some(body),
            Self::Unseen(_) => None,
        }
    }
}

/// What a constraint gets where something uses the declaration that has it.
#[derive(Clone)]
pub(super) struct ConstraintEvidence {
    /// What the constraint asks for, in terms of the declaration's own generic parameters.
    pub(super) constraint: ImplementationRequirementKey,
    pub(super) source: EvidenceSource,
}

#[derive(Clone)]
pub(super) enum EvidenceSource {
    /// A selected implementation, with what its own constraints get.
    Implementation {
        witness: ImplementationInstanceId,
        evidence: Vec<ConstraintEvidence>,
    },
    /// An implementation that needs itself again for its own constraints.
    Repeated,
    /// What a constraint of the caller gets.
    Constraint(ImplementationRequirementKey),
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
    /// Something inside of the operands, each in its own position.
    OperandParts,
    /// Values that nothing is known about.
    Anything,
}

impl Inputs {
    /// Returns what code gets that gets a part of these inputs.
    pub(super) const fn part(self) -> Self {
        match self {
            Self::Operands | Self::OperandParts => Self::OperandParts,
            Self::Ended | Self::EndedPart => Self::EndedPart,
            Self::Anything => Self::Anything,
        }
    }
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
                    reached.add_body(lambda, Inputs::Anything);
                }
                MirHelperReference::DeclaredCallable(callable) => {
                    self.add_selection(&callable, Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::TypeForm(callable) | MirHelperReference::Conversion(callable) => {
                    self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::TraitViewEntry(entry) => {
                    self.add_selection(entry.callable(), Inputs::Anything, reached, cancellation)?;
                }
                MirHelperReference::DefaultValue(provider) => self.add_default(provider, reached)?,
                _ => {}
            }
        }

        Ok(())
    }

    /// Adds the value that a call uses for an argument it omits.
    fn add_default(&self, provider: DefaultValueProvider, reached: &mut Reached) -> Result<(), FactQueryError> {
        if let Some(default) = self.declared_unit_key(provider.symbol(), BoundUnitKind::RuntimeDefault)? {
            reached.add_body(default, Inputs::Anything);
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
            for callee in self.requirement_calls(implemented, cancellation)? {
                self.add_constant_callee(callee, reached, cancellation)?;
            }
        }

        Ok(())
    }

    /// Adds the functions that the constants of a body hold.
    pub(super) fn add_constants(
        &self,
        mir: &MirUnit,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut pending = demanded_constants([mir]).values().iter().copied().collect::<Vec<_>>();
        let mut visited = HashSet::new();

        while let Some(value) = pending.pop() {
            if !visited.insert(value) {
                continue;
            }

            let data = values.constant_value_data(value);

            if let ConstantValueKind::Callable(callable) = data.kind() {
                match callable {
                    ConstantCallable::Declaration { callable, implementation } => {
                        let callable = *values.callable_instance_data(*callable);

                        match implementation {
                            Some(witness) => {
                                self.add_member(*witness, callable, &[], Inputs::Anything, reached, cancellation)?;
                            }
                            None => self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?,
                        }
                    }
                    ConstantCallable::Code(code) => self.add_constant_code(code, reached),
                }
            }

            pending.extend(child_constants(data.kind()));
        }

        // A constant that depends on a generic argument has no value yet.
        for term in mir.referenced_constant_terms().into_keys() {
            for callee in condition_callees(values, term).map_err(FactQueryError::SemanticValueStore)? {
                self.add_constant_callee(callee, reached, cancellation)?;
            }
        }

        Ok(())
    }

    fn add_constant_callee(
        &self,
        callee: ConstantCallee,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        match callee {
            ConstantCallee::Function(function, _) => {
                self.add_callable(function, &[], Inputs::Anything, reached, cancellation)
            }
            ConstantCallee::Default(provider, ..) => self.add_default(provider, reached),
            // What a constraint gets covers the constants of its trait.
            ConstantCallee::Constant(constant) => match self.semantic_value_store()?.constant_term_data(constant) {
                ConstantTermData::DefinitionApplication { definition, .. } => {
                    self.add_constant_initializer((*definition).into_any(), reached)
                }
                ConstantTermData::Code(code) => {
                    self.add_constant_code(code, reached);

                    Ok(())
                }
                _ => Ok(()),
            },
            // A predicate has no body that runs here.
            ConstantCallee::Predicate(_) => Ok(()),
        }
    }

    fn add_constant_code(&self, code: &ConstantCode, reached: &mut Reached) {
        if let Some(unit) = self.constant_code_unit(code) {
            reached.add_body(unit, Inputs::Anything);
        }
    }

    /// Adds the initializer of a constant. A body that uses the constant can call what the initializer names.
    fn add_constant_initializer(&self, constant: AnySymbolId, reached: &mut Reached) -> Result<(), FactQueryError> {
        if let Some(initializer) = self.declared_unit_key(constant, BoundUnitKind::ConstantTemplate)? {
            reached.add_body(initializer, Inputs::Anything);
        }

        Ok(())
    }

    /// Adds the initializer of the static that a storage is. A body that reads the static can call what the initializer
    /// names, because a static keeps the functions that it holds.
    pub(super) fn add_static(&self, storage: &MirStorage, reached: &mut Reached) -> Result<(), FactQueryError> {
        if let MirStorageKind::Static(selected) | MirStorageKind::NativeStatic(selected) = storage.kind() {
            let initializer = self.static_initializer_key(selected.template().declaration())?;

            if let Some(initializer) = initializer {
                reached.add_body(initializer, Inputs::Anything);
            }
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

        reached.bodies.extend(inside.bodies);

        reached.calls.extend(
            inside
                .calls
                .into_iter()
                .map(|call| ReachedCall { inputs: call.inputs.part(), ..call }),
        );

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
            if self.is_about_implementer(requirement)? {
                return self.add_callable(callable, available, inputs, reached, cancellation);
            }

            // Otherwise a constraint of the caller says that there is an implementation.
            return self.add_dispatched(requirement, callable, available, inputs, reached, cancellation);
        };

        self.add_member(witness, callable, available, inputs, reached, cancellation)
    }

    /// Adds a call of a member of a trait that a constraint of the caller requires.
    fn add_dispatched(
        &self,
        requirement: ImplementationRequirementKey,
        callable: CallableInstanceData,
        available: &[ImplementationInstanceId],
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let member = TraitCallableMemberSymbolId::try_from_any(callable.definition().symbol())
            .unwrap_or_else(|| panic!("a constraint has the members of its trait, not {callable:?}"));

        let owner = GenericOwnerId::try_new(member.into()).expect("a member of a trait can be generic");

        let evidence = self.evidence(
            (owner, callable.substitution()),
            available,
            reached,
            &mut Vec::new(),
            cancellation,
        )?;

        reached.calls.push(ReachedCall {
            callee: Callee::Member { requirement, member },
            inputs,
            evidence,
        });

        Ok(())
    }

    /// Adds what an implementation has for a member of its trait.
    fn add_member(
        &self,
        witness: ImplementationInstanceId,
        member: CallableInstanceData,
        available: &[ImplementationInstanceId],
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let requirement = implementation_instance_requirement(&context, witness)?;

        let member = self
            .semantic_value_store()?
            .intern_callable_instance(member)
            .map_err(FactQueryError::SemanticValueStore)?;

        let Some((callable, owner, _)) = witness_callable(&context, member, requirement, witness)? else {
            return Ok(());
        };

        // A default body can call every member of the implementation.
        if matches!(owner, SelfTypeContext::Trait(_)) {
            for (_, code) in self.members_of(witness, cancellation)? {
                if let Some(Code::Body(body)) = code {
                    reached.add_body(body, Inputs::Anything);
                }
            }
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

    /// Adds a declaration, with what its constraints get.
    fn add_callable(
        &self,
        callable: CallableInstanceData,
        available: &[ImplementationInstanceId],
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        self.add_callable_of(callable, None, available, inputs, reached, cancellation)
    }

    /// Adds a declaration, with what its constraints get and those of the type that it belongs to.
    fn add_callable_of(
        &self,
        callable: CallableInstanceData,
        ty: Option<(GenericOwnerId, GenericSubstitutionId)>,
        available: &[ImplementationInstanceId],
        inputs: Inputs,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let context = self.binding_context(cancellation)?;

        // A built-in comparison of a type form only compares the parts of its operands.
        if let Some(parts) = self.type_form_parts(&context, callable)? {
            for TypeFormPart { member, requirement } in parts.value().iter().copied() {
                match self.selected_witness(requirement, available, cancellation)? {
                    Some(witness) => {
                        self.add_member(witness, member, available, inputs.part(), reached, cancellation)?;
                    }
                    None => {
                        self.add_dispatched(requirement, member, available, inputs.part(), reached, cancellation)?;
                    }
                }
            }

            return Ok(());
        }

        let code = self.code_of(callable.definition().callable_symbol())?;
        let symbol = callable.definition().symbol();

        // A member also uses what the constraints of its implementation require.
        let implementation = context
            .containing_symbol(symbol)
            .map_err(binding_query_error)?
            .and_then(ImplementationSymbolId::try_from_any)
            .map(ImplementationSymbolId::into_any);

        let owners = [Some(symbol), implementation]
            .into_iter()
            .flatten()
            .filter_map(GenericOwnerId::try_new)
            .map(|owner| (owner, callable.substitution()));

        let mut evidence = Vec::new();

        for owner in owners.chain(ty) {
            evidence.extend(self.evidence(owner, available, reached, &mut Vec::new(), cancellation)?);
        }

        reached.bodies.extend(code.body().cloned());

        reached.calls.push(ReachedCall { callee: Callee::Code(code), inputs, evidence });

        Ok(())
    }

    /// Returns the implementation that a requirement needs, or `None` when that depends on what a constraint of the
    /// caller gets.
    fn selected_witness(
        &self,
        requirement: ImplementationRequirementKey,
        available: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<Option<ImplementationInstanceId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(witness) = matching_implementation_witness(&context, requirement, available)? {
            return Ok(Some(witness));
        }

        let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

        Ok(match selection.value() {
            ImplementationSelection::Selected(witness) => Some(*witness),
            _ => None,
        })
    }

    /// Returns what the constraints of a declaration get for some generic arguments, and adds the members of every
    /// implementation among that to the bodies. `inside` has the implementations whose constraints lead here.
    fn evidence(
        &self,
        (owner, substitution): (GenericOwnerId, GenericSubstitutionId),
        available: &[ImplementationInstanceId],
        reached: &mut Reached,
        inside: &mut Vec<ImplementationInstanceId>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstraintEvidence>, FactQueryError> {
        let mut found = Vec::new();

        for requirement in self.constraint_requirements(owner, substitution, cancellation)?.value() {
            let ConstraintRequirement { constraint, required, .. } = *requirement;

            let source = match self.selected_witness(required, available, cancellation)? {
                Some(witness) if inside.contains(&witness) => EvidenceSource::Repeated,
                Some(witness) => {
                    if reached.witnesses.insert(witness) {
                        let members = self.members_of(witness, cancellation)?;

                        let codes = members.iter().filter_map(|(_, code)| code.as_ref());

                        reached.bodies.extend(codes.filter_map(Code::body).cloned());

                        self.add_constant_members(witness, reached, cancellation)?;
                    }

                    let instance = self.semantic_value_store()?.implementation_instance_data(witness);
                    let owner = GenericOwnerId::try_new(instance.definition().into_any());

                    inside.push(witness);

                    let evidence = match owner {
                        Some(owner) => {
                            self.evidence((owner, instance.substitution()), &[], reached, inside, cancellation)?
                        }
                        None => Vec::new(),
                    };

                    inside.pop();

                    EvidenceSource::Implementation { witness, evidence }
                }
                None if self.is_about_implementer(required)? => {
                    for member in self.trait_members(required, cancellation)? {
                        if let Some(body) = self.declared_unit_key(member.into(), BoundUnitKind::CallableBody)? {
                            reached.add_body(body, Inputs::Anything);
                        }
                    }

                    continue;
                }
                None => EvidenceSource::Constraint(required),
            };

            found.push(ConstraintEvidence { constraint, source });
        }

        Ok(found)
    }

    /// Adds what an implementation has for the constants of its trait.
    fn add_constant_members(
        &self,
        witness: ImplementationInstanceId,
        reached: &mut Reached,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let instance = self.semantic_value_store()?.implementation_instance_data(witness);

        for constant in implementation_fulfillments(&context, instance.definition())?.constants {
            self.add_constant_initializer((*constant).into(), reached)?;
        }

        Ok(())
    }

    /// Returns the code of a callable.
    pub(super) fn code_of(&self, callable: CallableSymbolId) -> Result<Code, FactQueryError> {
        let body = self.declared_unit_key(callable.into_any(), BoundUnitKind::CallableBody)?;

        Ok(body.map_or(Code::Unseen(callable), Code::Body))
    }

    /// Returns the members of the trait that an implementation is for, each with the code that the implementation has for
    /// it.
    pub(super) fn members_of(
        &self,
        witness: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(TraitCallableMemberSymbolId, Option<Code>)>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let instance = values.implementation_instance_data(witness);
        let fulfillments = implementation_fulfillments(&context, instance.definition())?;
        let requirement = implementation_instance_requirement(&context, witness)?;
        let application = values.trait_application_data(requirement.trait_application());

        self.trait_members(requirement, cancellation)?
            .into_iter()
            .map(|member| {
                let selected = implementation_callable_instance(
                    &context,
                    fulfillments.callables,
                    member,
                    application.substitution(),
                    instance.substitution(),
                )?;

                let code = selected
                    .map(|selected| self.code_of(selected.instance().definition().callable_symbol()))
                    .transpose()?;

                Ok((member, code))
            })
            .collect()
    }

    /// Whether an implementation is a built-in comparison of a type form.
    pub(super) fn compares_type_form(
        &self,
        witness: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let instance = self.semantic_value_store()?.implementation_instance_data(witness);
        let symbols = self.available_compiler_known_symbols();

        Ok(implementation_fulfillments(&context, instance.definition())?
            .callables
            .iter()
            .filter_map(|callable| symbols.symbol_implementation(AnySymbolId::from(*callable)))
            .any(bray_compiler_known::ImplementationHook::is_type_form_comparison))
    }

    pub(super) fn trait_members(
        &self,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TraitCallableMemberSymbolId>, FactQueryError> {
        let definition = self
            .semantic_value_store()?
            .trait_application_data(requirement.trait_application())
            .definition();

        let context = self.binding_context(cancellation)?;

        Ok(trait_declaration(&context, definition)?.callable_members().to_vec())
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

            self.own_end_effects(ty, ending, &mut own, &KnownConditions::default(), cancellation)?;

            for callable in own.release {
                self.add_callable(callable, &[], Inputs::Anything, reached, cancellation)?;
            }

            if ending == ValueEnding::Storage {
                continue;
            }

            // The finalizer and the destructor can use what the constraints of the type require.
            let owner = match self.semantic_value_store()?.type_data(ty) {
                TypeData::Named { definition, substitution } => {
                    GenericOwnerId::try_new((*definition).into_any()).map(|owner| (owner, *substitution))
                }
                _ => None,
            };

            for callable in own.lifecycle {
                self.add_callable_of(callable, owner, &[], inputs, reached, cancellation)?;
            }

            pending.extend(own.contents.into_iter().map(|ty| (ty, ValueEnding::Whole, inputs.part())));
            pending.extend(own.results.into_iter().map(|ty| (ty, ValueEnding::Whole, Inputs::Anything)));
        }

        Ok(())
    }
}
