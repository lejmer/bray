use bray_bound_tree::{CheckedTemplateNodeId, CheckedTemplateOperation};
use bray_symbols::{AnySymbolId, ConstantPlaceStep, ConstantValueId, ConstantValueKind, TypeId};

use super::evaluator::TemplateEvaluator;
use super::support::{TemplateEvaluationFailure, template_index};
use crate::CheckerRequestContext;
use crate::constant::memory::{self, ConstantMemory};

impl<C: CheckerRequestContext + ?Sized> TemplateEvaluator<'_, C> {
    /// Returns the value of `subject` with another value for one inline component of it.
    pub(super) fn replace_component(
        &mut self,
        subject: ConstantValueId,
        base: CheckedTemplateNodeId,
        component: CheckedTemplateNodeId,
        replacement: ConstantValueId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let mut path = Vec::new();
        let mut next = component;

        while next != base {
            let operation = self.template().nodes()[template_index(next.raw())].operation();

            path.push(self.part_step(operation)?);

            next = operation
                .inline_projection_subject()
                .expect("checked update retains its inline base");
        }

        path.reverse();

        let mut copied = 0;
        let value = memory::replaced(self.context.semantic_values(), subject, &path, replacement, &mut copied);

        self.charge_elements(copied)?;

        Ok(value)
    }

    /// Returns the step from the subject of an inline projection to its result.
    pub(super) fn part_step(
        &mut self,
        operation: &CheckedTemplateOperation,
    ) -> Result<ConstantPlaceStep, TemplateEvaluationFailure> {
        Ok(match operation {
            CheckedTemplateOperation::Project { member: AnySymbolId::StructField(field), .. } => {
                ConstantPlaceStep::StructField(*field)
            }
            CheckedTemplateOperation::Project { member: AnySymbolId::UnionPayloadField(field), .. } => {
                ConstantPlaceStep::UnionPayloadField(*field)
            }
            CheckedTemplateOperation::TupleElement { index, .. } => ConstantPlaceStep::TupleElement(*index),
            CheckedTemplateOperation::NullableValue { .. } => ConstantPlaceStep::NullableValue,
            CheckedTemplateOperation::Index { index, call: None, .. } => {
                ConstantPlaceStep::Element(position(self.evaluate_index_bound(*index)?))
            }
            operation => panic!("only an inline projection selects a part of a value, not {operation:?}"),
        })
    }

    /// Returns a part of a value, or the place of the part when `subject` is a place.
    pub(super) fn evaluate_part(
        &mut self,
        subject: ConstantValueId,
        step: ConstantPlaceStep,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let values = self.context.semantic_values();

        let outside =
            || TemplateEvaluationFailure::invalid_expression(bray_diagnostics::DiagnosticExpressionCategory::Indexing);

        if let ConstantValueKind::Place { .. } = values.constant_value_data(subject).kind() {
            return memory::part_place(values, subject, step, ty).ok_or_else(outside);
        }

        let data = self.observed_value(subject)?;

        if let (ConstantValueKind::Array(elements), ConstantPlaceStep::Element(index)) = (data.kind(), step)
            && index >= position(elements.len())
        {
            return Err(outside());
        }

        let part = memory::part(values, values.observed_constant_value(subject), step);

        Ok(self.selected_value(part, ty))
    }

    /// Returns consecutive elements of an array or a slice, or their place when `subject` is a place.
    pub(super) fn evaluate_slice(
        &mut self,
        subject: CheckedTemplateNodeId,
        lower: Option<CheckedTemplateNodeId>,
        upper: Option<CheckedTemplateNodeId>,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let subject = self.evaluate_node(subject)?;
        let lower = lower.map(|bound| self.evaluate_index_bound(bound)).transpose()?;
        let upper = upper.map(|bound| self.evaluate_index_bound(bound)).transpose()?;
        let values = self.context.semantic_values();

        let outside =
            || TemplateEvaluationFailure::invalid_expression(bray_diagnostics::DiagnosticExpressionCategory::Indexing);

        if let ConstantValueKind::Place { .. } = values.constant_value_data(subject).kind() {
            let start = lower.map_or(0, position);
            let end = upper.map_or_else(|| memory::place_length(values, subject), position);
            let count = end.checked_sub(start).ok_or_else(outside)?;

            return memory::part_place(values, subject, ConstantPlaceStep::Elements { start, count }, ty)
                .ok_or_else(outside);
        }

        let subject = self.observed_value(subject)?;

        let ConstantValueKind::Array(elements) = subject.kind() else {
            panic!("constant slice must receive an array, actual: {subject:?}");
        };

        let elements = crate::constant::array::slice_elements(elements, lower, upper).ok_or_else(outside)?;

        self.charge_elements(elements.len())?;

        let values = self.context.semantic_values();

        let slice = memory::mutable_target(values, ty).unwrap_or(ty);
        let slice = self.intern_value(slice, ConstantValueKind::array(elements.iter().copied()));

        Ok(self.selected_value(slice, ty))
    }

    /// Returns a selected part as a value of type `ty`. A template that observes a mutable borrow gets a borrow of the
    /// value that the part has.
    fn selected_value(&self, part: ConstantValueId, ty: TypeId) -> ConstantValueId {
        let values = self.context.semantic_values();
        let part_type = values.constant_value_data(part).ty();

        if part_type == ty {
            return part;
        }

        assert_eq!(
            memory::mutable_target(values, ty),
            Some(part_type),
            "a projection gives a value of its own type"
        );

        self.intern_value(ty, ConstantValueKind::Borrowed(part))
    }

    /// Returns the memory at the start of the template: the variables of the callers, then `cells` new ones.
    pub(super) fn initial_memory(&self, cells: u32) -> ConstantValueId {
        let count = usize::try_from(cells).expect("the number of variables of a template fits the host");

        self.caller_memory().with_new_variables(count).id()
    }

    /// Returns the variables of the callers.
    pub(super) fn caller_memory(&self) -> ConstantMemory<'_> {
        let values = self.context.semantic_values();

        self.memory
            .map_or_else(|| ConstantMemory::of(values, []), |memory| ConstantMemory::new(values, memory))
    }

    /// Returns the variables of the callers after the code of the template ran.
    pub(super) fn evaluate_final_memory(
        &mut self,
        memory: CheckedTemplateNodeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let memory = self.evaluate_node(memory)?;
        let count = self.caller_memory().variables().len();

        Ok(ConstantMemory::new(self.context.semantic_values(), memory)
            .truncated(count)
            .id())
    }

    /// Reads the value at a place.
    pub(super) fn evaluate_load(
        &mut self,
        memory: CheckedTemplateNodeId,
        place: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let place = self.evaluate_node(place)?;
        let memory = self.evaluate_node(memory)?;
        let values = self.context.semantic_values();

        match values.constant_value_data(place).kind() {
            ConstantValueKind::Place { .. } => Ok(ConstantMemory::new(values, memory).load(place, ty)),
            ConstantValueKind::Borrowed(value) => Ok(*value),
            _ => Err(TemplateEvaluationFailure::invalid_expression(
                bray_diagnostics::DiagnosticExpressionCategory::MemberAccess,
            )),
        }
    }

    /// Returns the memory after the value at a place is replaced.
    pub(super) fn evaluate_store(
        &mut self,
        memory: CheckedTemplateNodeId,
        place: CheckedTemplateNodeId,
        value: CheckedTemplateNodeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let place = self.evaluate_node(place)?;
        let value = self.evaluate_node(value)?;
        let memory = self.evaluate_node(memory)?;
        let values = self.context.semantic_values();

        if !matches!(values.constant_value_data(place).kind(), ConstantValueKind::Place { .. }) {
            return Err(TemplateEvaluationFailure::invalid_expression(
                bray_diagnostics::DiagnosticExpressionCategory::Assignment,
            ));
        }

        let (memory, copied) = ConstantMemory::new(values, memory).store(place, value);

        self.charge_elements(copied)?;

        Ok(memory.id())
    }

    pub(super) fn charge_elements(&mut self, count: usize) -> Result<(), TemplateEvaluationFailure> {
        self.budget
            .try_charge_elements(count)
            .map_err(TemplateEvaluationFailure::Diagnostic)
    }
}

fn position(index: usize) -> u64 {
    u64::try_from(index).expect("the index of an element fits u64")
}
