use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExecutionSite, BoundExpressionId, BoundStructuredExpression, BoundStructuredExpressionKind,
    CheckedTemplateDispatch, CheckedTemplateLoopBody, CheckedTemplateNodeId, CheckedTemplateOperation,
    IterationSourceMode, SelectedIterationProtocolOperation, SemanticSelection, StorageIdentityId,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::super::build::{SourceTemplateBuilder, index};
use super::super::control::TemplatePath;
use super::state::LoopScope;
use crate::fact::FactQueryError;

impl SourceTemplateBuilder<'_, '_, '_> {
    fn iteration_selection(&self, id: BoundExpressionId) -> &bray_bound_tree::SelectedIterationSource {
        let Some(SemanticSelection::Iteration(selected)) = self.selections.expression(id) else {
            panic!("admitted iteration retains its selected protocol: {id:?}");
        };

        selected
    }

    fn protocol_call(
        &mut self,
        selected: SelectedIterationProtocolOperation,
        argument: CheckedTemplateNodeId,
        result: TypeId,
        changes_input: bool,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let callable = selected.callable();

        let (declaration, substitution) = (callable.definition().symbol(), callable.substitution());

        let dispatch = match selected.witness() {
            Some(witness) => {
                let (key, implementation) = self.implementation_reference(witness);

                CheckedTemplateDispatch::Implementation(key, implementation)
            }
            None => CheckedTemplateDispatch::Requirement(selected.requirement()),
        };

        let operation =
            CheckedTemplateOperation::ordered_call(declaration, substitution, [argument], [0], Some(dispatch))
                .with_state_inputs(changes_input.then_some(0));

        let operation = self.called(operation, result)?;

        Ok(self.push_node(operation, result))
    }

    fn iteration_cursor(&mut self, id: BoundExpressionId) -> Result<StorageIdentityId, FactQueryError> {
        let selected = self.iteration_selection(id);

        let (source, mode, iterable, ty) =
            (selected.source(), selected.mode(), selected.iterable(), selected.cursor_type());

        let primitive = matches!(
            self.context
                .compilation()
                .available_compiler_known_symbols()
                .symbol_implementation(iterable.callable().definition().symbol()),
            Some(
                bray_compiler_known::ImplementationHook::RangeSharedIterate
                    | bray_compiler_known::ImplementationHook::RangeMoveIterate
            )
        );

        let cursor = if primitive {
            let argument = self.operand(source)?;

            self.push_node(CheckedTemplateOperation::Convert { value: argument, target: ty }, ty)
        } else {
            let argument = self.iteration_source(source, mode)?;

            self.protocol_call(iterable, argument, ty, false)?
        };

        let cursor = self.materialize(cursor);
        let cursor = self.record_evaluation(cursor);

        let access = self
            .storage
            .invocation_result(BoundExecutionSite::Iterate(id))
            .expect("checked iteration owns its cursor");

        let root = self
            .storage
            .root_identity(access)
            .expect("iteration cursor has its own storage identity");

        // The cursor of a range is advanced in place. Any other cursor is changed by its `next` through a borrow.
        if primitive {
            self.borrowed.remove(&root);
        } else {
            self.borrowed.insert(root);
        }

        self.introduce_variable(root, cursor)?;

        Ok(root)
    }

    fn iteration_source(
        &mut self,
        source: BoundExpressionId,
        mode: IterationSourceMode,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let kind = match mode {
            IterationSourceMode::Move => return self.expression(source),
            IterationSourceMode::Shared => BorrowKind::Shared,
            IterationSourceMode::Mutable if self.kind.runs_code() => {
                let ty = self.types.expression(source).expect("an iteration source has its type").ty();

                let ty = self.context.semantic_values().unborrowed_type(ty);

                return self.mutable_place(source, ty);
            }
            IterationSourceMode::Mutable => BorrowKind::Mutable,
        };

        let operand = self.operand(source)?;
        let target = self.node_type(operand);
        let ty = self.context.semantic_values().intern_type(TypeData::Borrow { kind, target })?;

        Ok(self.push_node(CheckedTemplateOperation::Borrow { kind, operand }, ty))
    }

    fn iteration_step(
        &mut self,
        id: BoundExpressionId,
        root: StorageIdentityId,
    ) -> Result<(CheckedTemplateNodeId, CheckedTemplateNodeId), FactQueryError> {
        let selected = self.iteration_selection(id);

        let (iterator, cursor_type, element) = (selected.iterator(), selected.cursor_type(), selected.element_type());

        let result_type = self.context.semantic_values().intern_type(TypeData::Nullable(element))?;

        let next = if let Some(place) = self.places.get(&root).copied() {
            self.protocol_call(iterator, place, result_type, false)?
        } else {
            let cursor = self
                .current_state(root)
                .expect("iteration cursor is initialized before its step");

            let (next, state) = if self
                .context
                .compilation()
                .available_compiler_known_symbols()
                .symbol_implementation(iterator.callable().definition().symbol())
                == Some(bray_compiler_known::ImplementationHook::RangeNext)
            {
                self.range_step(cursor, cursor_type, result_type)?
            } else {
                let next = self.protocol_call(iterator, cursor, result_type, true)?;

                let state = self.push_node(
                    CheckedTemplateOperation::StateAfter { operation: next, ordinal: 0 },
                    cursor_type,
                );

                (next, state)
            };

            self.assign_state(root, state);

            next
        };

        let boolean = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let condition = self.nullable_test(next, result_type, true)?;
        let condition = self.push_node(condition, boolean);

        let value = self.push_node(CheckedTemplateOperation::NullableValue { subject: next }, element);

        Ok((condition, value))
    }

    pub(in crate::compilation::template) fn iteration_loop(
        &mut self,
        id: BoundExpressionId,
        pattern: bray_bound_tree::BoundPatternId,
        body: bray_bound_tree::BoundBlockId,
        otherwise: Option<bray_bound_tree::BoundBlockId>,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let root = self.iteration_cursor(id)?;

        self.loop_region(body, otherwise, ty, |builder| {
            let (condition, element) = builder.iteration_step(id, root)?;

            Ok((condition, Some((pattern, element))))
        })
    }

    pub(in crate::compilation::template) fn boolean_fold(
        &mut self,
        id: BoundExpressionId,
        fold: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if let Some(producer) = self.generator_observations.fold(id) {
            return self.generator_fold(id, producer, ty);
        }

        let root = self.iteration_cursor(id)?;
        let path = self.path;
        let evaluation = self.evaluation.take();
        let checkpoint = self.state_changes.len();

        self.loops
            .push(LoopScope::new(CheckedTemplateNodeId::new(index(self.nodes.len())), checkpoint));

        self.path = TemplatePath::Always;

        let (condition, element) = self.iteration_step(id, root)?;

        let condition_updates = self.retained_updates(checkpoint);

        self.path = self.refine_path(TemplatePath::Always, condition, true)?;
        self.evaluation = None;

        let value = element;
        let all = fold.kind() == BoundStructuredExpressionKind::BooleanAllFold;

        let result_type = self.context.semantic_values().intern_type(TypeData::Nullable(ty))?;

        let stopped = self.boolean_constant(!all)?;

        let stopped = self.push_node(
            CheckedTemplateOperation::Convert { value: stopped, target: result_type },
            result_type,
        );

        let absent = self.nullable_absence_node(result_type)?;

        let (when_true, when_false) = if all {
            (absent, stopped)
        } else {
            (stopped, absent)
        };

        let body = self.push_node(
            CheckedTemplateOperation::Conditional {
                condition: value,
                when_true,
                when_false,
                state_outputs: Default::default(),
            },
            result_type,
        );

        let completed = self.boolean_constant(all)?;

        let completed = self.push_node(
            CheckedTemplateOperation::Convert { value: completed, target: result_type },
            result_type,
        );

        let operation = self.retire_loop(
            checkpoint,
            condition,
            CheckedTemplateLoopBody::Return(body),
            completed,
            result_type,
            &condition_updates,
        );

        self.path = path;
        self.evaluation = evaluation;

        let value = self.push_node(CheckedTemplateOperation::NullableValue { subject: operation }, ty);

        Ok(CheckedTemplateOperation::Sequence { before: operation, value })
    }

    /// Advances the range cursor that a call of `next` names.
    pub(in crate::compilation::template) fn advance_range(
        &mut self,
        expression: BoundExpressionId,
        receiver: &bray_bound_tree::SelectedReceiver,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let ty = receiver.input_type(self.context.semantic_values())?;
        let cursor_type = self.mutable_target(ty).expect("a call of `next` changes its cursor");
        let place = self.mutable_place(receiver.expression(), cursor_type)?;

        let result_type = self
            .types
            .expression(expression)
            .expect("range next retains its nullable result")
            .ty();

        let cursor = self.load(place);

        let (result, value) = self.range_step(cursor, cursor_type, result_type)?;

        self.store(place, value);

        Ok(CheckedTemplateOperation::Sequence { before: result, value: result })
    }
}
