use bray_bound_tree::{
    AsyncCleanupPhases, AsyncStorageCleanupRequirement, BoundCallableTarget, BoundExpressionId, SelectedArgument,
    StorageIdentityId,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirCleanupPhase, MirOperand,
    MirOperationKind, MirPlace, MirSourceAnchor,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::Lowerer;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct InputTemporary {
    pub(super) place: MirPlace,
    source: MirSourceAnchor,
    pub(super) scope_depth: usize,
    catch_depth: usize,
    action: InputCleanup,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum InputCleanup {
    Value(Option<AsyncCleanupPhases>),
    Array {
        phases: Option<AsyncCleanupPhases>,
        element: TypeId,
        first: MirOperand,
        end: MirOperand,
    },
    ScopeAdmission(BoundExpressionId),
    ScopedUse(BoundExpressionId),
}

impl InputTemporary {
    /// Whether the temporary holds one whole value, whose cleanup the flow checker decides.
    pub(super) const fn is_value(&self) -> bool {
        matches!(self.action, InputCleanup::Value(_))
    }

    pub(super) const fn requires_cleanup(&self, phase: MirCleanupPhase) -> bool {
        let Some(phases) = self.action.phases() else {
            return false;
        };

        match phase {
            MirCleanupPhase::TaskCancellation => phases.includes_cancellation(),
            MirCleanupPhase::LifecycleResolution => phases.includes_lifecycle(),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum InputExit {
    Scope(usize),
    Catch(usize),
    All,
}

impl InputExit {
    pub(super) fn crosses(self, temporary: &InputTemporary) -> bool {
        match self {
            Self::Scope(depth) => temporary.scope_depth > depth,
            Self::Catch(depth) => temporary.catch_depth >= depth,
            Self::All => true,
        }
    }
}

impl Lowerer<'_> {
    pub(super) fn lower_default_call_input(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
        selection: &bray_bound_tree::SelectedCall,
        argument: &SelectedArgument,
        arguments: &mut Vec<MirCallArgument>,
    ) -> Result<MirBlockId, LoweringError> {
        let SelectedArgument::Default { parameter, ordinal, provider, ty } = argument else {
            panic!("selected default input retains its provider and parameter");
        };

        let callable = match selection.target() {
            BoundCallableTarget::Declaration(callable) | BoundCallableTarget::TraitView { member: callable, .. } => {
                MirCallableReference::new(callable, selection.abi())
            }
            _ => panic!("selected defaults retain their declaration owner at {id:?}"),
        };

        // A default borrows each input as its parameter declares it, so a borrowed receiver stays a borrow. Only a condition
        // reads the value behind it.
        let mut preceding = self.borrow_staged_inputs(
            id,
            current,
            source,
            None,
            arguments.iter().filter_map(|argument| match argument {
                MirCallArgument::Receiver { value, .. } => Some((None, value)),
                MirCallArgument::Explicit { ordinal: previous, value, .. } if previous < ordinal => {
                    Some((Some(*previous), value))
                }
                MirCallArgument::Explicit { .. } => None,
            }),
        )?;

        let default_target = if self.is_trait_view_call(selection) {
            let Some(MirCallArgument::Receiver { value, .. }) = arguments.first() else {
                panic!("view default retains its checked receiver")
            };

            // The call itself still needs the view, so the lookup of the default leaves it where it is.
            let view = match value {
                MirOperand::Move(place) => MirOperand::Copy(Self::retained_place(place)),
                value => Self::retained_operand(value),
            };

            self.lower_trait_view_default_target(id, current, source, selection, *ordinal, *ty, view, &mut preceding)?
        } else {
            MirCallTarget::DefaultValue {
                owner: Self::default_callable_owner(selection, callable),
                provider: bray_symbols::DefaultValueProvider::CallableParameter(*provider),
            }
        };

        let default =
            MirCall::protocol(default_target, bray_bound_tree::BoundCallResult::Immediate(*ty), preceding, []);

        let input = selection.parameter_ordinal(*ordinal);

        let site = bray_bound_tree::BoundExecutionSite::CallInput { expression: id, ordinal: input };

        let (current, value) = self.lower_default_value(site, current, source, default, *ty)?;

        arguments.push(MirCallArgument::Explicit {
            parameter: Some(*parameter),
            ordinal: *ordinal,
            value,
        });

        Ok(current)
    }

    pub(super) fn lower_default_value(
        &mut self,
        site: bray_bound_tree::BoundExecutionSite,
        current: MirBlockId,
        source: &MirSourceAnchor,
        call: MirCall,
        ty: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let expression = site.expression().expect("a call input belongs to its call");

        let (current, value) = self.push_checked_value_operation(
            expression,
            current,
            Self::retained_source(source),
            MirOperationKind::Call(Box::new(call)),
            ty,
        )?;

        let ty = self.builder.operand_type(&value);
        let value = self.materialize_call_input(site, expression, current, source, value, ty)?;

        Ok((current, value))
    }

    fn default_callable_owner(
        selection: &bray_bound_tree::SelectedCall,
        callable: MirCallableReference,
    ) -> bray_ir::MirDefaultOwner {
        bray_ir::MirDefaultOwner::Callable(bray_ir::MirCallableSelection::new(
            callable,
            selection.resolution().trait_dispatch(),
            None,
            selection
                .resolution()
                .implementation_witnesses()
                .iter()
                .copied()
                .chain(selection.witnesses().iter().map(|selection| selection.witness())),
        ))
    }

    pub(super) fn borrow_staged_inputs<'input>(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        receiver: Option<bray_symbols::ReceiverMode>,
        inputs: impl IntoIterator<Item = (Option<u32>, &'input MirOperand)>,
    ) -> Result<Vec<MirOperand>, LoweringError> {
        let mut inputs = inputs.into_iter().collect::<Vec<_>>();

        inputs.sort_by_key(|(ordinal, _)| *ordinal);

        inputs
            .into_iter()
            .map(|(ordinal, input)| {
                let MirOperand::Move(place) = input else {
                    panic!(
                        "lowering contract violation: MissingOperationResult {value:?}",
                        value = expression
                    );
                };

                let place = self.condition_input_place(ordinal, receiver, place);
                let kind = bray_symbols::BorrowKind::Shared;

                let ty = self
                    .input
                    .semantic_values()
                    .intern_type(bray_symbols::TypeData::Borrow { kind, target: place.ty() })?;

                self.push_typed_value_operation(
                    expression,
                    block,
                    Self::retained_source(source),
                    MirOperationKind::Borrow { kind, place },
                    ty,
                )
            })
            .collect()
    }

    /// Returns what a condition of a call reads of one staged input. It reads the value behind a borrowed receiver.
    pub(super) fn condition_input_place(
        &self,
        ordinal: Option<u32>,
        receiver: Option<bray_symbols::ReceiverMode>,
        place: &MirPlace,
    ) -> MirPlace {
        let place = Self::retained_place(place);

        if ordinal.is_some()
            || !matches!(
                receiver,
                Some(bray_symbols::ReceiverMode::Shared | bray_symbols::ReceiverMode::Mutable)
            )
        {
            return place;
        }

        let data = self.input.semantic_values().type_data(place.ty());

        let bray_symbols::TypeData::Borrow { target, .. } = data else {
            panic!("checked receiver input retains its selected borrow");
        };

        place.project(bray_ir::MirProjectionKind::Dereference, *target)
    }

    /// Consume the checked source before conversions can invoke another callable.
    /// Staged inputs have a separate transfer occurrence from their preparatory read.
    /// A republished destructor receiver admits a fresh allowance.
    pub(super) fn consume_staged_input(
        &mut self,
        input: bray_bound_tree::BoundExecutionSite,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        use bray_bound_tree::StorageAccessPurpose;

        let Some(plan) = self.find_storage_plan_matching(input, |plan| {
            matches!(
                plan.purpose(),
                StorageAccessPurpose::ValueTransfer | StorageAccessPurpose::Move | StorageAccessPurpose::Copy,
            )
        }) else {
            return Ok((block, value));
        };

        let MirOperand::Copy(place) = value else {
            return Ok((block, value));
        };

        if self.input.storage_plan().effective_purpose(plan) != StorageAccessPurpose::Move
            || matches!(
                self.input.semantic_values().type_data(place.ty()),
                TypeData::Borrow { kind: BorrowKind::Shared, .. }
            )
        {
            return Ok((block, MirOperand::Copy(place)));
        }

        let block = if self.moves_destructor_receiver(plan.access()) {
            self.admit_outgoing_owner(block, source, place.ty())?
        } else {
            block
        };

        Ok((block, self.taken_operand(place, block, Self::retained_source(source))?))
    }

    /// Whether an access moves the whole receiver of the executing destructor.
    fn moves_destructor_receiver(&self, access: bray_bound_tree::StorageAccessId) -> bool {
        let plan = self.input.storage_plan();

        plan.resolved_projections(access) == Some(&[])
            && plan.root_identity(access).is_some_and(|identity| {
                bray_bound_tree::storage_identity_is_destructor_receiver(self.input.unit(), plan, identity)
            })
    }

    /// Moves an evaluated input of a call into its private storage. `written` is the expression that gives the input.
    pub(super) fn materialize_call_input(
        &mut self,
        input: bray_bound_tree::BoundExecutionSite,
        written: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let bray_bound_tree::BoundExecutionSite::CallInput { expression, ordinal } = input else {
            panic!("selected input materialization has its exact occurrence");
        };

        let stages = self
            .input
            .semantic_selections()
            .expression(expression)
            .expect("selected input materialization retains its checked selection")
            .stages_inputs();

        if !stages {
            // Intrinsic aggregate construction without defaults captures fields
            // directly, rather than admitting an executing callee.
            return self.materialize_owned_input(block, source, value, ty);
        }

        let access = self
            .input
            .storage_plan()
            .invocation_input(expression, ordinal)
            .expect("staged selected input retains its planned private storage");

        let identity = self
            .input
            .storage_plan()
            .root_identity(access)
            .expect("staged input owns a storage root");

        let origin = self
            .input
            .unit()
            .view()
            .expression(written)
            .expect("selected input retains its source")
            .origin();

        let place = self.place_for_identity(identity, ty, origin)?;

        self.builder.push_operation(
            block,
            Self::retained_source(source),
            bray_ir::MirOperationKind::Store {
                kind: bray_ir::MirStoreKind::Initialize,
                destination: Self::retained_place(&place),
                value,
            },
            None,
        )?;

        // The staged slot owns the checked input's duty. An inline assembly input
        // stores only its runtime operands, which carry no additional cleanup.
        let planned = self
            .input
            .storage_plan()
            .identity_type(identity)
            .expect("staged input retains its planned type");

        let phases = self.input_cleanup_phases(planned);

        self.track_input(source, Self::retained_place(&place), InputCleanup::Value(phases));

        self.initialized_temporaries.insert(identity);

        Ok(MirOperand::Move(place))
    }

    /// Whether a pending input ends the value in the storage of `identity`.
    pub(super) fn input_cleanup_owns(
        &self,
        identity: StorageIdentityId,
        phase: MirCleanupPhase,
        temporaries: &[InputTemporary],
    ) -> bool {
        self.storages.get(&identity).is_some_and(|storage| {
            temporaries.iter().any(|temporary| {
                temporary.requires_cleanup(phase)
                    && temporary.place.storage() == *storage
                    && temporary.place.projections().is_empty()
            })
        })
    }

    pub(super) fn materialize_owned_input(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let place = self.materialize_synthetic_place(block, Self::retained_source(source), value, ty)?;

        let phases = self.input_cleanup_phases(ty);

        self.track_input(source, Self::retained_place(&place), InputCleanup::Value(phases));

        Ok(MirOperand::Move(place))
    }

    /// Moves a completed result `value` of type `ty` into a slot of the trait member's `T?`. Returns the value in the slot
    /// and the whole slot.
    pub(super) fn materialize_present_result(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<(MirOperand, MirOperand), LoweringError> {
        let result = self
            .returned_result_type()?
            .expect("a body that presents a result has a result type");

        let value = self.present_result(block, source, value)?;
        let slot = self.materialize_synthetic_place(block, Self::retained_source(source), value, result)?;

        // The value in the slot is always present, so its cleanup is that of a `T`.
        let value = Self::retained_place(&slot).project(bray_ir::MirProjectionKind::NullableValue, ty);
        let phases = self.input_cleanup_phases(ty);

        self.track_input(source, Self::retained_place(&value), InputCleanup::Value(phases));

        Ok((MirOperand::Move(value), MirOperand::Move(slot)))
    }

    pub(super) fn track_array_input(
        &mut self,
        source: &MirSourceAnchor,
        place: MirPlace,
        element: TypeId,
        range: [MirOperand; 2],
    ) {
        let [first, end] = range;

        let phases = self.input_cleanup_phases(place.ty());

        self.track_input(source, place, InputCleanup::Array { phases, element, first, end });
    }

    pub(super) fn track_generator_input(
        &mut self,
        source: &MirSourceAnchor,
        place: MirPlace,
        range: Option<(TypeId, [MirOperand; 2])>,
    ) {
        let phases = self.input_cleanup_phases(place.ty());

        let action = match range {
            Some((element, [first, end])) => InputCleanup::Array { phases, element, first, end },
            None => InputCleanup::Value(phases),
        };

        self.track_input(source, place, action);
    }

    fn track_input(&mut self, source: &MirSourceAnchor, place: MirPlace, action: InputCleanup) {
        self.input_temporaries.push(InputTemporary {
            place,
            source: Self::retained_source(source),
            scope_depth: self.active_scopes.len(),
            catch_depth: self.catch_targets.len(),
            action,
        });
    }

    pub(super) fn track_scope_admission(
        &mut self,
        expression: BoundExpressionId,
        source: &MirSourceAnchor,
        admitted: MirPlace,
    ) {
        self.input_temporaries.push(InputTemporary {
            place: admitted,
            source: Self::retained_source(source),
            scope_depth: self.active_scopes.len() + 1,
            catch_depth: self.catch_targets.len(),
            action: InputCleanup::ScopeAdmission(expression),
        });
    }

    pub(super) fn mark_scope_entered(&mut self, expression: BoundExpressionId) {
        let temporary = self
            .input_temporaries
            .iter_mut()
            .rev()
            .find(|temporary| temporary.action == InputCleanup::ScopeAdmission(expression))
            .expect("successful entry owns its admitted exit duty");

        temporary.action = InputCleanup::ScopedUse(expression);
    }

    #[track_caller]
    pub(super) fn input_cleanup_phases(&self, ty: TypeId) -> Option<AsyncCleanupPhases> {
        let Some(shape) = self.input.cleanup_type(ty) else {
            panic!(
                "checked temporary {ty:?} ({:?}) retains its cleanup shape in {:?}",
                self.input.semantic_values().type_data(ty),
                self.input.unit().key()
            )
        };

        let cleanup = shape.cleanup();

        match cleanup {
            AsyncStorageCleanupRequirement::None => None,
            AsyncStorageCleanupRequirement::Cleanup(phases) => Some(phases),
            AsyncStorageCleanupRequirement::Recovered(_) => {
                panic!("checked temporary type {ty:?} has unrecovered cleanup")
            }
        }
    }

    pub(super) fn input_cleanup(&self, exit: InputExit) -> Vec<InputTemporary> {
        self.input_temporaries
            .iter()
            .filter(|temporary| {
                if !exit.crosses(temporary) {
                    return false;
                }

                match temporary.action {
                    InputCleanup::Value(_) | InputCleanup::Array { .. } => temporary.action.phases().is_some(),
                    InputCleanup::ScopeAdmission(_) => true,
                    InputCleanup::ScopedUse(expression) => {
                        let bray_bound_tree::BoundExpression::Structured(bound) = self
                            .input
                            .unit()
                            .tree()
                            .expression(expression)
                            .expect("scope temporary has its bound expression")
                        else {
                            panic!("scoped cleanup retains its with expression");
                        };

                        // The checked body plan owns exit once the body scope is active.
                        !self.active_scopes.contains(&bound.blocks()[0].into())
                    }
                }
            })
            // Cleanup mutates the builder while retaining these shallow storage paths.
            .cloned()
            .collect()
    }

    pub(super) fn push_input_cleanup_temporary(
        &mut self,
        block: MirBlockId,
        phase: MirCleanupPhase,
        temporary: &InputTemporary,
    ) -> Result<MirBlockId, LoweringError> {
        match temporary.action {
            InputCleanup::ScopeAdmission(expression) => self
                .discharge_scoped_exit(block, &temporary.source, expression, None)
                .map(|(block, _)| block),
            InputCleanup::ScopedUse(expression) => {
                self.push_scope_exit(block, &temporary.source, expression, None, None)
            }
            InputCleanup::Array { element, ref first, ref end, .. } => {
                self.push_array_input_cleanup(block, phase, temporary, element, [first, end])
            }
            InputCleanup::Value(_) => panic!("the flow checker decides the cleanup of {:?}", temporary.place),
        }
    }

    /// Ends the elements that a partial array holds, the last one first.
    fn push_array_input_cleanup(
        &mut self,
        block: MirBlockId,
        phase: MirCleanupPhase,
        temporary: &InputTemporary,
        element: TypeId,
        range: [&MirOperand; 2],
    ) -> Result<MirBlockId, LoweringError> {
        let source = &temporary.source;
        let place = &temporary.place;
        let integer = self.builder.operand_type(range[1]);
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;
        let one = crate::operand::integer_constant(self.input.semantic_values(), integer, 1)?;

        let cleanup = bray_ir::MirReverseLoop::new(
            &mut self.builder,
            block,
            source,
            Self::retained_operand(range[1]),
            boolean,
            [Self::retained_operand(range[0]), one],
            None,
        )?;

        let cursor = MirOperand::Copy(Self::retained_place(&cleanup.counter));
        let projected = place.project(bray_ir::MirProjectionKind::Index(cursor), element);

        let completed = self.push_cleanup_action(cleanup.body, source, phase, projected)?;

        cleanup.close(&mut self.builder, completed, source, None);

        Ok(cleanup.continuation)
    }
}

impl InputCleanup {
    const fn phases(&self) -> Option<AsyncCleanupPhases> {
        match self {
            Self::Value(phases) | Self::Array { phases, .. } => *phases,
            Self::ScopeAdmission(_) | Self::ScopedUse(_) => Some(AsyncCleanupPhases::Lifecycle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InputCleanup, InputExit, InputTemporary};
    use bray_bound_tree::AsyncCleanupPhases;
    use bray_ir::{MirPlace, MirStorageId, MirUnitId};
    use bray_symbols::{SemanticValueStore, TypeData};

    #[test]
    fn crossed_boundaries_preserve_inputs_outside_an_inner_catch_or_scope() {
        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = values.intern_type(TypeData::tuple([])).expect("fixture type must be interned");

        let temporary = InputTemporary {
            place: MirPlace::new(MirStorageId::from_slot(MirUnitId::new(1), 0), [], ty),
            source: bray_ir::MirSourceAnchor::from(bray_testing::test_bound_unit(1).key().source()),
            scope_depth: 2,
            catch_depth: 1,
            action: InputCleanup::Value(Some(AsyncCleanupPhases::Lifecycle)),
        };

        assert!(!InputExit::Scope(2).crosses(&temporary));
        assert!(InputExit::Scope(1).crosses(&temporary));
        assert!(!InputExit::Catch(2).crosses(&temporary));
        assert!(InputExit::Catch(1).crosses(&temporary));
        assert!(InputExit::All.crosses(&temporary));
    }
}
