use std::borrow::Cow;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Origin, Place, ReachedAccess, Source, Target};
use crate::analysis::storage_flow::model::StorageFlowState;
use bray_bound_tree::{BoundExpressionId, StorageAddressValue};
use bray_symbols::DependencySubjectRoot;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn captured_memory_operand<'entry>(
        &self,
        execution: &'entry crate::analysis::guarantee::ExecutionState,
        operation: &bray_bound_tree::CheckedMemoryOperation,
        argument: BoundExpressionId,
    ) -> Option<&'entry bray_bound_tree::StorageCapturedValue> {
        let invocation = operation.expression().into();
        let selection = self.execution.semantics.selections().expression(operation.expression())?;
        let input = selection.inputs().find(|input| input.expression() == Some(argument))?;
        let ordinal = selection.invocation_input_ordinal(invocation, input.root())?;

        execution.admitted_call(invocation)?.argument_storage(ordinal)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn memory_uninit_address(
        &self,
        execution: &crate::analysis::guarantee::ExecutionState,
        operation: &bray_bound_tree::CheckedMemoryOperation,
        argument: BoundExpressionId,
    ) -> Option<StorageAddressValue> {
        let selection = self.execution.semantics.selections().expression(operation.expression())?;
        let input = selection.inputs().find(|input| input.expression() == Some(argument))?;
        let values = self.request.semantic_values();
        let captured = self.captured_memory_operand(execution, operation, argument);

        let address = if matches!(values.type_data(input.ty(values)), bray_symbols::TypeData::Borrow { .. }) {
            captured
                .and_then(bray_bound_tree::StorageCapturedValue::binding)
                .and_then(bray_bound_tree::StorageValueBinding::captured_reference)
                .unwrap_or_else(StorageAddressValue::unknown)
        } else {
            let coordinate = captured?.storage_coordinate()?;

            StorageAddressValue::one(Target::storage(coordinate.clone()))
        };

        Some(address.project(&[bray_bound_tree::StorageProjection::UninitPayload]))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn nullable_is_absent(
        &self,
        execution: &crate::analysis::guarantee::ExecutionState,
        expression: BoundExpressionId,
        ty: bray_symbols::TypeId,
    ) -> bool {
        matches!(
            self.request.semantic_values().type_data(ty),
            bray_symbols::TypeData::Nullable(_)
        ) && matches!((self.execution.operand_value(execution, expression)).kind(), crate::ExecutionConditionKind::Literal(value)
                if matches!(value.kind(), bray_symbols::ConstantValueKind::NullableAbsent))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn assignment_destination<'memory>(
        &self,
        memory: &'memory crate::analysis::storage_flow::memory::State,
        expression: BoundExpressionId,
        access: bray_bound_tree::StorageAccessId,
    ) -> Option<Cow<'memory, ReachedAccess>> {
        if let Some(target) = self.input.direct_reference_target(self.storage, access) {
            return Some(Cow::Owned(ReachedAccess {
                address: bray_bound_tree::StorageAddressValue::one(target),
                loan: None,
            }));
        }

        let address = memory.assignment_destination(expression)?;

        (!address.address.is_unknown()).then_some(Cow::Borrowed(address))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn expression_is_borrowed(
        &self,
        expression: BoundExpressionId,
    ) -> bool {
        self.execution.semantics.types().expression(expression).is_some_and(|ty| {
            matches!(
                self.request.semantic_values().type_data(ty.ty()),
                bray_symbols::TypeData::Borrow { .. }
            )
        })
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn argument_storage(
        &self,
        expression: BoundExpressionId,
    ) -> Option<Place> {
        self.expression_result_storage(expression)
            .or_else(|| self.input.expression_places(expression).first().cloned())
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn expression_result_storage(
        &self,
        expression: BoundExpressionId,
    ) -> Option<Place> {
        self.storage.value_slot(expression).map(Place::root)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn expression_reference(
        &self,
        state: &StorageFlowState,
        expression: BoundExpressionId,
    ) -> Option<Source> {
        if let Some(slot) = self.expression_result_storage(expression) {
            // Completed evaluated operands use their produced slot, never the consumed source.
            return state
                .memory
                .has_stored_value(&slot)
                .then(|| Source::Value(Target::storage(slot)));
        }

        let borrowed = self.expression_is_borrowed(expression);

        if borrowed
            && let Some(capability) = self
                .storage
                .node_plans(expression.into())
                .filter_map(|plan| self.storage.borrow_for_plan(plan))
                .find(|capability| state.memory.has_borrow(*capability))
        {
            // A newly formed borrow names the aggregate, not a reference stored inside it.
            return Some(Source::Borrow(capability));
        }

        if let Some(mut targets) = self.storage.node_plans(expression.into()).find_map(|plan| {
            let targets = self.input.reference_sources(
                self.request.semantic_values(),
                &state.memory,
                self.storage,
                plan.access(),
            )?;

            (!targets.is_empty() && targets.iter().all(|target| state.memory.has_value(target))).then_some(targets)
        }) {
            // A reference with several address alternatives reads the join of their values.
            return Some(if targets.len() == 1 {
                Source::Value(targets.pop().expect("one reached location"))
            } else {
                Source::Captured(state.memory.capture_reached_alternatives(&targets))
            });
        }

        if let Some(slot) = self
            .argument_storage(expression)
            .filter(|storage| state.memory.has_stored_value(storage))
        {
            return Some(Source::Value(Target::storage(slot)));
        }

        if !borrowed {
            return None;
        }

        self.storage
            .node_plans(expression.into())
            .filter_map(|plan| self.storage.access(plan.access())?.root().borrow_capability())
            .find(|capability| state.memory.has_borrow(*capability))
            .map(Source::Borrow)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn static_location(
        &self,
        subject: &bray_symbols::DependencySubject,
    ) -> Option<Target> {
        self.static_target(subject, false)
    }

    fn static_target(&self, subject: &bray_symbols::DependencySubject, owned_region: bool) -> Option<Target> {
        let root = subject.subject_root();

        if !root.is_static() {
            return None;
        }

        let values = self.request.semantic_values();

        let selection = if let DependencySubjectRoot::StaticInstance(id, _) = root {
            Some(values.shared_static_reference(id))
        } else {
            None
        };

        let planned = selection.as_deref().and_then(|selection| self.storage.static_slot(selection));

        let target = planned.map_or_else(
            || Target {
                previous: false,
                origin: Origin::Static { root, selection, projections: [].into() },
            },
            |slot| Target::storage(Place::root(slot)),
        );

        if subject.projections().iter().any(|projection| {
            *projection == bray_symbols::DependencyProjection::AddressTarget
                || (*projection == bray_symbols::DependencyProjection::OwnedTarget && !owned_region)
        }) {
            return None;
        }

        let projections = crate::storage::storage_projections(self.request.semantic_values(), subject.projections())?;

        Some(target.project(&projections))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn static_effect_targets(
        &self,
        subject: &bray_symbols::DependencySubject,
        owned_region: bool,
    ) -> Option<Vec<bray_bound_tree::StorageMutationTarget>> {
        // The checked static owner names its backing region even when this
        // body has no evaluated descriptor for the allocation.
        let target = self.static_target(subject, owned_region)?;

        if matches!(subject.subject_root(), DependencySubjectRoot::StaticInstance(..)) {
            let target = if owned_region {
                bray_bound_tree::StorageMutationTarget::bounded(target)
            } else {
                bray_bound_tree::StorageMutationTarget::location(target)
            };

            return Some(vec![target]);
        }

        let declaration = subject.subject_root().static_declaration(self.request.semantic_values())?;

        let projections = target.projections().to_vec();

        let selected = self
            .storage
            .static_slots(declaration)
            .map(|slot| Target::storage(Place::root(slot)).project(&projections));

        Some(
            selected
                .chain([target])
                .map(bray_bound_tree::StorageMutationTarget::bounded)
                .collect(),
        )
    }
}
