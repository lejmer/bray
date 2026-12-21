use bray_binder::BindingQueryContext;

use super::build::SourceTemplateBuilder;
use crate::fact::FactQueryError;
use bray_bound_tree::{
    BoundBlockId, BoundExpression, BoundExpressionId, BoundStructuredExpression, CheckedTemplateNode,
    CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind,
};
use bray_symbols::TypeId;

/// Normal execution remaining after the returns encountered in source order.
#[derive(Clone, Copy)]
pub(super) enum TemplatePath {
    Always,
    When(CheckedTemplateNodeId),
    Unreachable,
}

/// The region that an exit leaves.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ExitTarget {
    /// The callable, or a block with a value.
    Boundary(bray_bound_tree::SelectedPropagationBoundary),
    /// The nearest loop.
    Break,
    /// The current iteration of the nearest loop.
    Continue,
}

/// Where a region starts in the state changes and the recorded exits, with the type of its value.
#[derive(Clone, Copy)]
pub(super) struct RegionStart {
    pub(super) ty: TypeId,
    pub(super) checkpoint: usize,
    pub(super) exits: usize,
}

pub(super) struct TemplateExit {
    pub(super) target: ExitTarget,
    path: TemplatePath,
    pub(super) value: CheckedTemplateNodeId,
    updates: std::collections::BTreeMap<bray_bound_tree::StorageIdentityId, CheckedTemplateNodeId>,
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn push_node(&mut self, operation: CheckedTemplateOperation, ty: TypeId) -> CheckedTemplateNodeId {
        if let CheckedTemplateOperation::Convert { value, target } = &operation
            && self.nodes[usize::try_from(value.raw()).expect("checked conversion input fits host")].ty() == *target
        {
            return *value;
        }

        let id = CheckedTemplateNodeId::new(super::build::index(self.nodes.len()));

        self.nodes.push(CheckedTemplateNode::new(operation, ty));

        id
    }

    pub(super) fn sequence(&mut self, value: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let Some(before) = self.evaluation else {
            return value;
        };

        let node = &self.nodes[usize::try_from(value.raw()).expect("checked sequence value fits host")];

        if before == value || matches!(node.operation(), CheckedTemplateOperation::Unreachable) {
            return value;
        }

        let ty = node.ty();

        self.push_node(CheckedTemplateOperation::Sequence { before, value }, ty)
    }

    pub(super) fn record_evaluation(&mut self, value: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let value = self.sequence(value);

        self.evaluation = Some(value);

        value
    }

    pub(super) fn unreachable_node(&mut self, ty: TypeId) -> CheckedTemplateNodeId {
        self.push_node(CheckedTemplateOperation::Unreachable, ty)
    }

    /// Returns a value adapted to the type that receives it, such as a plain value that a nullable type accepts.
    pub(super) fn converted(&mut self, value: CheckedTemplateNodeId, ty: TypeId) -> CheckedTemplateNodeId {
        if self.nodes[usize::try_from(value.raw()).expect("checked value fits host")].ty() == ty {
            value
        } else {
            self.push_node(CheckedTemplateOperation::Convert { value, target: ty }, ty)
        }
    }

    /// Starts a region that exits can leave. It returns the enclosing region with the same target.
    pub(super) fn open_region(&mut self, target: ExitTarget, ty: TypeId) -> Option<RegionStart> {
        let start = RegionStart {
            ty,
            checkpoint: self.state_changes.len(),
            exits: self.exits.len(),
        };

        self.regions.insert(target, start)
    }

    pub(super) fn record_exit(&mut self, target: ExitTarget, value: CheckedTemplateNodeId) {
        let RegionStart { ty, checkpoint: region, .. } =
            *self.regions.get(&target).expect("source exit has its owning region");

        let value = self.converted(value, ty);
        let value = self.sequence(value);

        // An exit that leaves a loop first gives its state to the loop, which passes it on.
        let checkpoint = self.loops.last().map_or(region, |scope| scope.checkpoint.max(region));
        let updates = self.retained_updates(checkpoint);

        self.exits.push(TemplateExit { target, path: self.path, value, updates });

        self.path = TemplatePath::Unreachable;
    }

    pub(super) fn finish_exit(
        &mut self,
        target: ExitTarget,
        value: CheckedTemplateNodeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let start = self.regions.remove(&target).expect("completed region has its start");

        let (exits, outer) = self
            .exits
            .drain(start.exits..)
            .partition::<Vec<_>, _>(|exit| exit.target == target);

        self.exits.extend(outer);

        self.select_exit(exits, start.checkpoint, value, start.ty)
    }

    /// Chooses between the exits of a region and its normal end, for the value and for the state of each owner.
    pub(super) fn select_exit(
        &mut self,
        exits: Vec<TemplateExit>,
        checkpoint: usize,
        mut value: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        for TemplateExit { path, value: exited, updates, .. } in exits.into_iter().rev() {
            // An owner that changed only after the exit left with the state from the start of the region.
            let mut states = self.states_at(checkpoint);

            states.extend(updates);

            match path {
                TemplatePath::Always => {
                    value = exited;

                    for (root, value) in states {
                        self.assign_state(root, value);
                    }
                }
                TemplatePath::When(condition) => {
                    value = self.commit_choice(condition, exited, value, ty, states, Default::default());
                }
                TemplatePath::Unreachable => {}
            }

            self.path = self.merge_paths(self.path, path)?;
        }

        Ok(value)
    }

    pub(super) fn propagation(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let Some(bray_bound_tree::SemanticSelection::Propagation(selection)) = self.selections.expression(id) else {
            panic!("checked propagation retains its selected result boundary");
        };

        let [operand] = expression.operands() else {
            panic!("checked propagation has one operand");
        };

        let subject = self.expression(*operand)?;

        let boolean = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let (condition, exit, continuation) = match selection {
            bray_bound_tree::SelectedPropagation::Nullable { result_type, .. } => {
                let subject_type = self
                    .types
                    .expression(*operand)
                    .expect("checked propagation operand retains its type")
                    .ty();

                let operation = self.nullable_test(subject, subject_type, true)?;
                let condition = self.push_node(operation, boolean);
                let term = self.nullable_absence_term(*result_type)?;

                let exit = self.push_node(
                    CheckedTemplateOperation::Constant { term, usage: Default::default() },
                    *result_type,
                );

                (condition, exit, CheckedTemplateOperation::NullableValue { subject })
            }
            bray_bound_tree::SelectedPropagation::Result { result_type, error_conversion, error, success, .. } => {
                let condition = self.push_node(
                    CheckedTemplateOperation::VariantTest { subject, variant: success.0.into() },
                    boolean,
                );

                let error_value = self.push_node(
                    CheckedTemplateOperation::Project { subject, member: error.1.into() },
                    error_conversion.source_type(),
                );

                let converted = self.conversion_operation(error_value, error_conversion)?;
                let error_value = self.push_node(converted, error_conversion.target_type());

                let exit = self.push_node(
                    CheckedTemplateOperation::construct(Some(error.0.into()), [(error.1.into(), error_value)]),
                    *result_type,
                );

                (
                    condition,
                    exit,
                    CheckedTemplateOperation::Project { subject, member: success.1.into() },
                )
            }
            bray_bound_tree::SelectedPropagation::CurrentRun { .. } => {
                panic!("run propagation is excluded from constant templates")
            }
        };

        let path = self.path;

        self.path = self.refine_path(path, condition, false)?;

        self.record_exit(
            ExitTarget::Boundary(selection.boundary().expect("constant propagation has a value boundary")),
            exit,
        );

        self.path = self.refine_path(path, condition, true)?;

        Ok(continuation)
    }

    /// Builds the result of a `catch`. The body check proved that its operand doesn't panic.
    pub(super) fn catch(
        &mut self,
        expression: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let ([success, _], result) = self
            .context
            .compilation()
            .available_compiler_known_symbols()
            .result_payloads(self.context.semantic_values(), ty)
            .expect("checked catch has a `Result` type");

        let value = match (expression.operands(), expression.blocks()) {
            ([operand], []) => self.expression(*operand)?,
            ([], [block]) => self.block_value(*block, success)?,
            _ => panic!("checked catch has one operand"),
        };

        let value = self.converted(value, success);

        Ok(CheckedTemplateOperation::construct(
            Some(result.success_variant().into()),
            [(result.success_field().into(), value)],
        ))
    }

    pub(super) fn callable_body(
        &mut self,
        block: BoundBlockId,
        result: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let region = ExitTarget::Boundary(bray_bound_tree::SelectedPropagationBoundary::Callable);

        self.open_region(region, result);

        let value = self.block_value(block, result)?;

        self.finish_exit(region, value)
    }

    pub(super) fn block_value(
        &mut self,
        block: BoundBlockId,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let block = self.unit.view().block(block).expect("checked template block exists");

        let boundary = ExitTarget::Boundary(bray_bound_tree::SelectedPropagationBoundary::YieldRegion(
            block.origin().source_anchor().syntax(),
        ));

        assert!(
            self.open_region(boundary, ty).is_none(),
            "source block has one active exit boundary"
        );

        for item in block.items() {
            if matches!(self.path, TemplatePath::Unreachable) {
                break;
            }

            match item {
                bray_bound_tree::BoundBlockItem::LocalConstant(constant) => {
                    if self.is_callable_value(constant.initializer()) {
                        continue;
                    }

                    let value = self.expression(constant.initializer())?;
                    let value = self.record_evaluation(value);

                    let symbol = constant.symbol().expect("checked local constant has a symbol");

                    self.bindings
                        .insert(bray_bound_tree::BoundReferenceTarget::Local(symbol.into()), value);
                }
                bray_bound_tree::BoundBlockItem::LocalBinding(binding) => {
                    if self.is_callable_value(binding.initializer()) {
                        continue;
                    }

                    if let Some(producer) = self.generator_observations.producer(binding.initializer()) {
                        self.generator_summary(producer)?;
                        continue;
                    }

                    let ty = self
                        .patterns
                        .pattern(binding.pattern())
                        .expect("checked binding pattern retains its semantics")
                        .input_type();

                    if self.bind_mutable_borrow(binding)? {
                        continue;
                    }

                    let value = self.expression(binding.initializer())?;
                    let value = self.converted(value, ty);
                    let value = self.record_evaluation(value);

                    self.bind_pattern_value(binding.pattern(), value)?;
                }
                bray_bound_tree::BoundBlockItem::Expression(id) => {
                    if let Some(producer) = self.generator_observations.producer(*id) {
                        self.generator_summary(producer)?;
                        continue;
                    }

                    let expression = self.unit.view().expression(*id).expect("checked block item exists");

                    if let BoundExpression::ControlTransfer(transfer) = expression {
                        self.control_transfer(transfer)?;

                        continue;
                    }

                    let value = self.expression(*id)?;

                    self.record_evaluation(value);
                }
            }
        }

        let value = if matches!(self.path, TemplatePath::Unreachable) || !self.is_unit(ty) {
            self.unreachable_node(ty)
        } else {
            self.unit_node(ty)
        };

        let value = self.sequence(value);

        self.finish_exit(boundary, value)
    }

    pub(super) fn control_transfer(
        &mut self,
        transfer: &bray_bound_tree::BoundControlTransferExpression,
    ) -> Result<(), FactQueryError> {
        use bray_bound_tree::{BoundControlTransferKind, SelectedPropagationBoundary};

        let target = match transfer.kind() {
            BoundControlTransferKind::Yield => {
                let syntax = transfer.target().expect("checked yield has a selected region");

                if let Some(generator) = self.generator_targets.get(&syntax).copied() {
                    let operand = transfer.operand().expect("checked generator yield has its value");

                    return self.generator_yield(generator, operand);
                }

                ExitTarget::Boundary(SelectedPropagationBoundary::YieldRegion(syntax))
            }
            BoundControlTransferKind::Return => ExitTarget::Boundary(SelectedPropagationBoundary::Callable),
            BoundControlTransferKind::Break => ExitTarget::Break,
            BoundControlTransferKind::Continue => ExitTarget::Continue,
        };

        let value = match transfer.operand() {
            Some(operand) => self.expression(operand)?,
            None => {
                let unit = self.unit_type()?;

                self.unit_node(unit)
            }
        };

        self.record_exit(target, value);

        Ok(())
    }

    pub(super) fn conditional(
        &mut self,
        expression: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let evaluation = self.evaluation;
        let value = self.conditional_case(expression, 0, ty)?;

        self.evaluation = evaluation;

        Ok(CheckedTemplateOperation::Convert { value, target: ty })
    }

    fn conditional_case(
        &mut self,
        expression: &BoundStructuredExpression,
        index: usize,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let Some(condition) = expression.operands().get(index) else {
            return match expression.blocks().get(index) {
                Some(block) => self.block_value(*block, ty),
                None if self.is_unit(ty) => Ok(self.unit_node(ty)),
                None => {
                    // The body check proved that one of the conditions holds.
                    self.path = TemplatePath::Unreachable;

                    Ok(self.unreachable_node(ty))
                }
            };
        };

        let condition = self.expression(*condition)?;
        let condition = self.record_evaluation(condition);
        let remaining = self.path;
        let evaluation = self.evaluation;
        let checkpoint = self.state_changes.len();

        self.path = self.refine_path(remaining, condition, true)?;

        let when_true = self.block_value(expression.blocks()[index], ty)?;
        let true_path = self.path;
        let true_bindings = self.take_state_updates(checkpoint);

        self.path = self.refine_path(remaining, condition, false)?;
        self.evaluation = evaluation;

        let when_false = self.conditional_case(expression, index + 1, ty)?;
        let false_bindings = self.take_state_updates(checkpoint);

        self.path = self.merge_paths(true_path, self.path)?;
        self.evaluation = evaluation;

        Ok(self.commit_choice(condition, when_true, when_false, ty, true_bindings.outer, false_bindings.outer))
    }

    pub(super) fn match_value(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundMatchExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let evaluation = self.evaluation;
        let subject = self.expression(expression.subject())?;
        let subject = self.record_evaluation(subject);

        let exhaustive = self
            .patterns
            .match_coverage(id)
            .is_some_and(|coverage| coverage.is_exhaustive() && !coverage.is_recovered());

        let value = self.match_case(expression.arms(), subject, exhaustive, ty)?;

        self.evaluation = evaluation;

        Ok(CheckedTemplateOperation::Convert { value, target: ty })
    }

    fn match_case(
        &mut self,
        arms: &[bray_bound_tree::BoundMatchArm],
        subject: CheckedTemplateNodeId,
        exhaustive: bool,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let Some((arm, remaining_arms)) = arms.split_first() else {
            if exhaustive {
                self.path = TemplatePath::Unreachable;

                return Ok(self.unreachable_node(ty));
            }

            return Ok(self.unit_node(ty));
        };

        let remaining = self.path;
        let arm_checkpoint = self.state_changes.len();
        let pattern = self.pattern_condition(arm.pattern(), subject)?;

        self.path = self.refine_path(remaining, pattern, true)?;
        self.bind_pattern_value(arm.pattern(), subject)?;

        let mut condition = pattern;

        if let Some(guard) = arm.guard() {
            let evaluation = self.evaluation;
            let guard = self.expression(guard)?;

            self.evaluation = evaluation;

            let updates = self.take_state_updates(arm_checkpoint);
            let mut active = updates.outer;

            active.extend(updates.local);

            let boolean = self.nodes[usize::try_from(pattern.raw()).expect("checked condition fits host")].ty();

            let absent = self.boolean_constant(false)?;

            condition = self.commit_choice(pattern, guard, absent, boolean, active, Default::default());
        }

        let condition = self.record_evaluation(condition);
        let evaluation = self.evaluation;
        let checkpoint = arm_checkpoint;

        self.path = self.refine_path(remaining, condition, true)?;

        let when_true = self.block_value(arm.body(), ty)?;
        let true_path = self.path;
        let true_bindings = self.take_state_updates(checkpoint);

        self.path = self.refine_path(remaining, condition, false)?;
        self.evaluation = evaluation;

        let when_false = self.match_case(remaining_arms, subject, exhaustive, ty)?;
        let false_bindings = self.take_state_updates(checkpoint);

        self.path = self.merge_paths(true_path, self.path)?;
        self.evaluation = evaluation;

        Ok(self.commit_choice(condition, when_true, when_false, ty, true_bindings.outer, false_bindings.outer))
    }

    fn is_callable_value(&self, expression: BoundExpressionId) -> bool {
        self.types.expression(expression).is_some_and(|ty| {
            matches!(
                self.context.semantic_values().type_data(ty.ty()),
                bray_symbols::TypeData::Callable(_)
            )
        })
    }

    pub(super) fn unit_type(&self) -> Result<TypeId, FactQueryError> {
        self.context
            .compilation()
            .compiler_known_type(bray_compiler_known::RepresentationRole::Unit)
    }

    pub(super) fn is_unit(&self, ty: TypeId) -> bool {
        self.context
            .compilation()
            .available_compiler_known_symbols()
            .type_representation(self.context.semantic_values(), ty)
            == Some(bray_compiler_known::RepresentationRole::Unit)
    }

    pub(super) fn boolean_operation(
        &mut self,
        kind: CheckedTemplateShortCircuitKind,
        left: CheckedTemplateNodeId,
        right: CheckedTemplateNodeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let ty = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        Ok(self.push_node(CheckedTemplateOperation::ShortCircuit { kind, left, right }, ty))
    }

    pub(super) fn refine_path(
        &mut self,
        path: TemplatePath,
        condition: CheckedTemplateNodeId,
        holds: bool,
    ) -> Result<TemplatePath, FactQueryError> {
        if matches!(path, TemplatePath::Unreachable) {
            return Ok(path);
        }

        let condition = if holds {
            condition
        } else {
            let ty = self
                .context
                .compilation()
                .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

            self.push_node(
                CheckedTemplateOperation::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::LogicalNot,
                    operand: condition,
                },
                ty,
            )
        };

        Ok(match path {
            TemplatePath::Always => TemplatePath::When(condition),
            TemplatePath::When(previous) => {
                TemplatePath::When(self.boolean_operation(CheckedTemplateShortCircuitKind::And, previous, condition)?)
            }
            TemplatePath::Unreachable => {
                unreachable!("unreachable paths were excluded before refining")
            }
        })
    }

    pub(super) fn merge_paths(
        &mut self,
        left: TemplatePath,
        right: TemplatePath,
    ) -> Result<TemplatePath, FactQueryError> {
        Ok(match (left, right) {
            (TemplatePath::Always, _) | (_, TemplatePath::Always) => TemplatePath::Always,
            (TemplatePath::Unreachable, other) | (other, TemplatePath::Unreachable) => other,
            (TemplatePath::When(left), TemplatePath::When(right)) => {
                TemplatePath::When(self.boolean_operation(CheckedTemplateShortCircuitKind::Or, left, right)?)
            }
        })
    }

    pub(super) fn select_value(
        &mut self,
        condition: CheckedTemplateNodeId,
        when_true: CheckedTemplateNodeId,
        when_false: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> CheckedTemplateNodeId {
        if when_true == when_false
            || [when_true, when_false].iter().all(|node| {
                self.nodes[usize::try_from(node.raw()).expect("checked template node fits host")].operation()
                    == &CheckedTemplateOperation::Unreachable
            })
        {
            return self.push_node(CheckedTemplateOperation::Sequence { before: condition, value: when_true }, ty);
        }

        self.push_node(
            CheckedTemplateOperation::Conditional {
                condition,
                when_true,
                when_false,
                state_outputs: Default::default(),
            },
            ty,
        )
    }

    pub(super) fn boolean_constant(&mut self, value: bool) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let ty = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let value = self
            .context
            .semantic_values()
            .intern_constant_value(bray_symbols::ConstantValueData::new(
                ty,
                bray_symbols::ConstantValueKind::Boolean(value),
            ))?;

        let term = self
            .context
            .semantic_values()
            .intern_constant_term(bray_symbols::ConstantTermData::Value(value))?;

        Ok(self.push_node(CheckedTemplateOperation::Constant { term, usage: Default::default() }, ty))
    }

    pub(super) fn unit_node(&mut self, ty: TypeId) -> CheckedTemplateNodeId {
        assert!(self.is_unit(ty), "checked implicit unit completion has unit type");

        let values = self.context.semantic_values();

        let value = values
            .intern_constant_value(bray_symbols::ConstantValueData::new(ty, bray_symbols::ConstantValueKind::Unit))
            .expect("unit completion satisfies its checked representation");

        let term = values
            .intern_constant_term(bray_symbols::ConstantTermData::Value(value))
            .expect("unit completion belongs to this store");

        self.push_node(CheckedTemplateOperation::Constant { term, usage: Default::default() }, ty)
    }
}
