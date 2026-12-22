use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundBlockId, BoundPatternId, BoundStructuredExpression, CheckedTemplateLoopBody, CheckedTemplateNode,
    CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind,
};
use bray_symbols::{TypeData, TypeId};

use super::super::build::{SourceTemplateBuilder, index};
use super::super::control::{ExitTarget, TemplatePath};
use super::super::state::StateOwner;
use super::state::LoopScope;
use crate::fact::FactQueryError;

/// The condition for another iteration, with the pattern and the element that the iteration binds.
type LoopStep = (CheckedTemplateNodeId, Option<(BoundPatternId, CheckedTemplateNodeId)>);

struct LoopBody {
    body: CheckedTemplateLoopBody,
    completed: CheckedTemplateNodeId,
    result_type: TypeId,
    /// The targets outside the iteration that it can leave for, with the type of the value each one takes.
    exits: Vec<(ExitTarget, TypeId)>,
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(in crate::compilation::template) fn while_loop(
        &mut self,
        expression: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let ([condition], [body, otherwise @ ..]) = (expression.operands(), expression.blocks()) else {
            panic!("checked while retains its condition and body");
        };

        self.loop_region(*body, otherwise.first().copied(), ty, |builder| {
            Ok((builder.expression(*condition)?, None))
        })
    }

    pub(in crate::compilation::template) fn endless_loop(
        &mut self,
        expression: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let [body] = expression.blocks() else {
            panic!("checked loop retains its body");
        };

        self.loop_region(*body, None, ty, |builder| Ok((builder.boolean_constant(true)?, None)))
    }

    /// Builds a loop. `step` gives the condition for another iteration, with the element that the iteration binds.
    pub(super) fn loop_region(
        &mut self,
        body: BoundBlockId,
        otherwise: Option<BoundBlockId>,
        ty: TypeId,
        step: impl FnOnce(&mut Self) -> Result<LoopStep, FactQueryError>,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let enclosing = self.open_region(ExitTarget::Break, ty);
        let path = self.path;
        let evaluation = self.evaluation.take();
        let checkpoint = self.state_changes.len();

        self.loops
            .push(LoopScope::new(CheckedTemplateNodeId::new(index(self.nodes.len())), checkpoint));

        self.path = TemplatePath::Always;

        let unit = self.unit_type()?;
        let first_exit = self.exits.len();
        let enclosing_iteration = self.open_region(ExitTarget::Continue, unit);

        let (condition, element) = step(self)?;

        let condition = self.enter_after_exits(condition)?;
        let condition_updates = self.retained_updates(checkpoint);

        if let Some((pattern, element)) = element {
            self.bind_pattern_value(pattern, element)?;
        }

        let LoopBody { body, completed, result_type, exits } = self.loop_body(body, condition, first_exit)?;

        self.regions
            .extend(enclosing_iteration.map(|start| (ExitTarget::Continue, start)));

        let operation = self.retire_loop(checkpoint, condition, body, completed, result_type, &condition_updates);

        self.path = path;
        self.evaluation = evaluation;

        let operation = self.record_evaluation(operation);

        self.pass_on_exits(operation, result_type, &exits)?;

        if let Some(otherwise) = otherwise {
            let completed = self.block_value(otherwise, unit)?;

            self.record_evaluation(completed);
        }

        let value = if self.is_unit(ty) {
            self.unit_node(ty)
        } else {
            self.unreachable_node(ty)
        };

        let value = self.sequence(value);
        let value = self.finish_exit(ExitTarget::Break, value)?;

        self.evaluation = evaluation;
        self.regions.extend(enclosing.map(|start| (ExitTarget::Break, start)));

        Ok(CheckedTemplateOperation::Sequence { before: value, value })
    }

    /// Lets an iteration start when its condition left the loop, so that the body can pass the exit on.
    fn enter_after_exits(&mut self, condition: CheckedTemplateNodeId) -> Result<CheckedTemplateNodeId, FactQueryError> {
        match self.path {
            TemplatePath::Always => Ok(condition),
            TemplatePath::Unreachable => self.boolean_constant(true),
            TemplatePath::When(completed) => {
                let boolean = self.nodes[usize::try_from(completed.raw()).expect("checked path fits host")].ty();
                let entered = self.boolean_constant(true)?;

                Ok(self.select_value(completed, condition, entered, boolean))
            }
        }
    }

    /// Builds one iteration. Its result is absent when the loop goes on. Otherwise it has one nullable value for each
    /// target outside the iteration, of which the one that the iteration left for is present.
    fn loop_body(
        &mut self,
        block: BoundBlockId,
        condition: CheckedTemplateNodeId,
        first_exit: usize,
    ) -> Result<LoopBody, FactQueryError> {
        let unit = self.unit_type()?;

        self.path = self.refine_path(self.path, condition, true)?;
        self.evaluation = None;

        let body = self.block_value(block, unit)?;
        let mut exits = self.exits.split_off(first_exit);

        let checkpoint = self
            .regions
            .remove(&ExitTarget::Continue)
            .expect("an iteration has its start")
            .checkpoint;

        let mut targets = Vec::new();

        for exit in &exits {
            if exit.target != ExitTarget::Continue && !targets.iter().any(|(target, _)| *target == exit.target) {
                targets.push((exit.target, self.regions[&exit.target].ty));
            }
        }

        if targets.is_empty() {
            let body = self.select_exit(exits, checkpoint, body, unit)?;

            return Ok(LoopBody {
                body: CheckedTemplateLoopBody::Repeat(body),
                completed: self.unit_node(unit),
                result_type: unit,
                exits: targets,
            });
        }

        let values = self.context.semantic_values();

        let parts = targets
            .iter()
            .map(|(_, ty)| values.intern_type(TypeData::Nullable(*ty)))
            .collect::<Result<Vec<_>, _>>()?;

        let left = values.intern_type(TypeData::tuple(parts.iter().copied()))?;
        let result_type = values.intern_type(TypeData::Nullable(left))?;
        let absent = self.nullable_absence_node(result_type)?;

        for exit in &mut exits {
            if exit.target == ExitTarget::Continue {
                exit.value = self.push_node(
                    CheckedTemplateOperation::Sequence { before: exit.value, value: absent },
                    result_type,
                );

                continue;
            }

            let mut elements = Vec::with_capacity(parts.len());

            for ((target, _), part) in targets.iter().zip(&parts) {
                elements.push(if *target == exit.target {
                    self.converted(exit.value, *part)?
                } else {
                    self.nullable_absence_node(*part)?
                });
            }

            let value = self.push_node(CheckedTemplateOperation::tuple(elements), left);

            exit.value = self.converted(value, result_type)?;
        }

        let fallback = if matches!(self.path, TemplatePath::Unreachable) {
            self.unreachable_node(result_type)
        } else {
            self.push_node(CheckedTemplateOperation::Sequence { before: body, value: absent }, result_type)
        };

        let body = self.select_exit(exits, checkpoint, fallback, result_type)?;

        Ok(LoopBody {
            body: CheckedTemplateLoopBody::Return(body),
            completed: absent,
            result_type,
            exits: targets,
        })
    }

    /// Continues each exit that left a loop at the point after the loop.
    fn pass_on_exits(
        &mut self,
        operation: CheckedTemplateNodeId,
        result_type: TypeId,
        exits: &[(ExitTarget, TypeId)],
    ) -> Result<(), FactQueryError> {
        if exits.is_empty() {
            return Ok(());
        }

        let TypeData::Nullable(left) = self.context.semantic_values().type_data(result_type) else {
            unreachable!("a loop with exits has a nullable result");
        };

        let left = *left;

        let boolean = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let test = self.nullable_test(operation, result_type, true)?;
        let stopped = self.push_node(test, boolean);
        let values = self.push_node(CheckedTemplateOperation::NullableValue { subject: operation }, left);

        for (ordinal, (target, ty)) in exits.iter().enumerate() {
            let nullable = self.context.semantic_values().intern_type(TypeData::Nullable(*ty))?;

            let part = self.push_node(
                CheckedTemplateOperation::TupleElement {
                    subject: values,
                    index: bray_symbols::SymbolOrdinal::new(index(ordinal)),
                },
                nullable,
            );

            let test = self.nullable_test(part, nullable, true)?;
            let present = self.push_node(test, boolean);
            let condition = self.boolean_operation(CheckedTemplateShortCircuitKind::And, stopped, present)?;
            let remaining = self.path;

            self.path = self.refine_path(remaining, condition, true)?;

            let value = self.push_node(CheckedTemplateOperation::NullableValue { subject: part }, *ty);

            self.record_exit(*target, value)?;
            self.path = self.refine_path(remaining, condition, false)?;
        }

        Ok(())
    }

    pub(super) fn retire_loop(
        &mut self,
        checkpoint: usize,
        condition: CheckedTemplateNodeId,
        body: CheckedTemplateLoopBody,
        completed: CheckedTemplateNodeId,
        result_type: TypeId,
        condition_updates: &std::collections::BTreeMap<StateOwner, CheckedTemplateNodeId>,
    ) -> CheckedTemplateNodeId {
        let scope = self.loops.pop().expect("loop retains its lexical binder scope");

        let start = scope.start;
        let mut bindings = Vec::with_capacity(scope.bindings.len());
        let mut next = Vec::with_capacity(scope.bindings.len());
        let mut outputs = Vec::with_capacity(scope.bindings.len());
        let mut changed = Vec::new();

        for (root, binding) in &scope.bindings {
            let state = self.state_values[root];

            let output = condition_updates.get(root).copied().unwrap_or(binding.value);

            if state != binding.value || output != binding.value {
                changed.push((*root, bindings.len()));
            } else {
                // An immutable observation needs no private copy or mutable loop home.
                let ty = self.nodes[usize::try_from(binding.value.raw()).expect("checked binder fits host")].ty();

                self.nodes[usize::try_from(binding.value.raw()).expect("checked binder fits host")] =
                    CheckedTemplateNode::new(CheckedTemplateOperation::LoopValue { initial: binding.original }, ty);
            }

            bindings.push(binding.value);
            next.push(state);
            outputs.push(output);
        }

        self.take_state_updates(checkpoint);

        for (root, binding) in &scope.bindings {
            let CheckedTemplateOperation::LoopValue { initial } =
                self.nodes[usize::try_from(binding.value.raw()).expect("checked binder fits host")].operation()
            else {
                unreachable!("loop retirement retains its binder's established initial value");
            };

            self.state_values.insert(*root, *initial);
        }

        let operation = self.push_node(
            CheckedTemplateOperation::Loop {
                start,
                bindings: bindings.into(),
                condition,
                body,
                next: next.into(),
                completed,
                outputs: outputs.into(),
            },
            result_type,
        );

        for (root, ordinal) in changed {
            let ty = self.nodes[usize::try_from(self.state_values[&root].raw()).expect("checked state fits host")].ty();

            let state = self.push_node(
                CheckedTemplateOperation::StateAfter {
                    operation,
                    ordinal: u32::try_from(ordinal).expect("checked state ordinal fits u32"),
                },
                ty,
            );

            self.assign_state(root, state);
        }

        operation
    }

    pub(super) fn nullable_absence_node(&mut self, ty: TypeId) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let term = self.nullable_absence_term(ty)?;

        Ok(self.push_node(CheckedTemplateOperation::Constant { term, usage: Default::default() }, ty))
    }
}
