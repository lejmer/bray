use bray_bound_tree::BoundExecutionSite;

use super::super::super::state::ExecutionState;
use super::super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn bind_entry_values(
        &self,
        state: &ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: &mut crate::ExecutionCallEvidence,
        captures: &[bray_bound_tree::StorageValueCapture],
    ) {
        let selection = invocation
            .expression()
            .and_then(|expression| self.semantics.selections().expression(expression));

        for capture in captures {
            let input = ValueName::argument(capture.input);

            let Some(mut value) = input.value_in(&entry.arguments) else {
                continue;
            };

            if let Some(kind) = capture.borrow_kind {
                entry.retain_argument_borrow_kind(capture.input, kind);
            }

            value = self.bind_captured_input(state, value, capture);

            if let Some((pointer, bounds)) = &capture.element_bounds {
                let attach = |value: ExecutionCondition| {
                    let prefix = ExecutionCondition::storage_value(
                        bray_symbols::CapturedValueOperation::Select(bray_bound_tree::StorageProjection::OwnedTarget),
                        vec![value.clone()].into(),
                    );

                    let prefix = match prefix.computed_value().kind() {
                        crate::ExecutionConditionKind::StorageValue(
                            bray_symbols::CapturedValueOperation::OwningStorage(field),
                            contents,
                        ) => {
                            assert_eq!(field, pointer, "owning prefix retains its checked backing field");

                            contents[0].clone()
                        }
                        _ => prefix,
                    }
                    .captured_value(bounds.clone());

                    value.with_component(
                        &[bray_bound_tree::StorageProjection::OwnedTarget],
                        ExecutionCondition::storage_value(
                            bray_symbols::CapturedValueOperation::OwningStorage(*pointer),
                            vec![prefix].into(),
                        ),
                    )
                };

                value = if value.is_reference() {
                    let contents = value.clone().into_referent();

                    value.with_referent(attach(contents))
                } else {
                    attach(value)
                };
            }

            let named = match invocation {
                BoundExecutionSite::Iterate(_)
                | BoundExecutionSite::Next(_)
                | BoundExecutionSite::ScopedEnter(_)
                | BoundExecutionSite::ScopedExit(_) => self
                    .request
                    .trusted_contracts()
                    .and_then(|contracts| contracts.calls.get(&invocation))
                    .and_then(|contract| contract.arguments.keys().next().copied()),
                _ => selection
                    .and_then(|selection| selection.input(capture.input))
                    .and_then(bray_bound_tree::SelectedInput::reference),
            };

            if let Some(named) = named
                && let Some(alias) = entry.arguments.get_mut(&ValueName::from(named))
            {
                *alias = value.clone();
            }

            entry.arguments.insert(input, value);
        }

        self.admit_buffer_relocation(invocation, captures, entry);
    }

    pub(in crate::analysis::guarantee::flow) fn bind_captured_input(
        &self,
        state: &ExecutionState,
        value: ExecutionCondition,
        capture: &bray_bound_tree::StorageValueCapture,
    ) -> ExecutionCondition {
        let value = if let Some((ty, snapshot)) = &capture.referent {
            let reached = capture
                .value
                .known_address()
                .and_then(|target| {
                    self.current_captured_target_value(state, target, *ty, capture.value.enclosing_view(*ty))
                })
                .or_else(|| value.current_referent().cloned())
                .unwrap_or_else(|| value.clone().into_referent());

            let reached = reached.captured_value(std::sync::Arc::clone(snapshot));

            if value.is_reference() {
                value.with_referent(reached)
            } else {
                ExecutionCondition::reference_value(value.borrowed(), reached)
            }
        } else {
            value
        };

        // The outer input capture identifies the passed descriptor even when
        // the reached referent contains another exact descriptor of its own.
        value.captured_value(capture.value.clone())
    }

    fn admit_buffer_relocation(
        &self,
        invocation: BoundExecutionSite,
        captures: &[bray_bound_tree::StorageValueCapture],
        entry: &mut crate::ExecutionCallEvidence,
    ) {
        use crate::ExecutionConditionKind as K;
        use bray_bound_tree::CheckedMemoryOperationKind;

        if !invocation
            .expression()
            .and_then(|expression| self.memory.operation(expression))
            .is_some_and(|operation| matches!(operation.kind(), CheckedMemoryOperationKind::RawBufferRelocate { .. }))
        {
            return;
        }

        let [source, destination] = captures else {
            return;
        };

        let pointer = |capture: &bray_bound_tree::StorageValueCapture| {
            let (pointer, _) = capture.element_bounds.as_ref()?;

            let (_, owner) = capture.referent.as_ref()?;

            Some(owner.project(*pointer))
        };

        let (Some(source), Some(destination)) = (pointer(source), pointer(destination)) else {
            return;
        };

        let (Some(source), Some(destination)) = (source.known_address(), destination.known_address()) else {
            return;
        };

        if !crate::storage::buffer_backings_disjoint(self.request.semantic_values(), self.storage, source, destination)
        {
            return;
        }

        let Some(contract) = self
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation))
        else {
            return;
        };

        let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("NonOverlapping")
            .expect("closed memory predicate key must be valid");

        let predicate = self
            .request
            .context()
            .available_compiler_known_symbols()
            .provider()
            .declaration_symbol::<bray_symbols::PredicateSymbolId>(&key)
            .map(bray_symbols::PredicateDefinitionSymbolId::from);

        for requirement in &contract.requirements {
            if matches!(requirement.kind(), K::Trusted(condition)
                if matches!(condition.kind(), K::Predicate(identity, _, _) if Some(*identity) == predicate))
            {
                entry
                    .bind_condition(requirement, &ExecutionCondition::unknown())
                    .pointer_observations(&self.pointer_predicates)
                    .assume(true, &mut entry.trusted_assumptions);
            }
        }
    }

    pub(in crate::analysis) fn invocation_capture<'entry>(
        &self,
        entry: &'entry crate::ExecutionCallEvidence,
        invocation: BoundExecutionSite,
        root: bray_symbols::DependencySubjectRoot,
    ) -> Option<&'entry bray_bound_tree::StorageCapturedValue> {
        let selection = self.semantics.selections().expression(invocation.expression()?)?;

        entry.argument_storage(selection.invocation_input_ordinal(invocation, root)?)
    }
}
