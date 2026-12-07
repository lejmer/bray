use std::collections::{BTreeMap, BTreeSet};

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use super::dependencies::{address_value, carry_address_guarantee};
use super::guarantees::WitnessInputs;
use crate::execution_guarantees::AddressDependencies;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionPlace, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn complete_trusted_cleanup(
        &self,
        state: &mut ExecutionState,
        place: Option<crate::ExecutionPlace>,
        lifecycle: &super::super::cleanup::Lifecycle,
        entry: &crate::ExecutionCallEvidence,
        completion: Option<&bray_bound_tree::StorageCompletion>,
    ) {
        let Some(place) = place else {
            return;
        };

        let contract = &lifecycle.contract;

        if contract.guarantees.is_empty() && contract.postconditions.is_empty() {
            return;
        }

        let root = place.value_in(&state.current).unwrap_or_else(ExecutionCondition::unknown);

        let receiver = ValueName::from(lifecycle.receiver);
        let arguments = BTreeMap::from([(receiver.clone(), root.clone())]);

        let direct_owners = completion
            .map(|completion| {
                self.completion_owners(
                    state,
                    [
                        (place.clone(), receiver.clone()),
                        (place.clone(), ValueName::argument(bray_symbols::SymbolOrdinal::new(0))),
                    ],
                    completion.references(),
                    contract.witness_subjects.iter().map(|witness| &witness.subject),
                )
            })
            .unwrap_or_default();

        let bind = |condition: &ExecutionCondition| {
            condition.substitute(
                &|input| input.value_in(&arguments).unwrap_or_else(ExecutionCondition::unknown),
                &ExecutionCondition::unknown(),
            )
        };

        let instantiate =
            |condition: &ExecutionCondition| bind(condition).pointer_observations(&self.pointer_predicates);

        let context =
            if crate::representation::borrow_target_type(self.request.semantic_values(), lifecycle.call.receiver)
                .is_some()
            {
                std::borrow::Cow::Owned(BTreeMap::from([(receiver, root.borrowed())]))
            } else {
                std::borrow::Cow::Borrowed(&arguments)
            };

        let mut support = BTreeMap::<_, AddressDependencies>::new();
        let mut unsupported = BTreeSet::new();
        let mut access_subjects = Vec::new();

        // A finalizer can publish an address derived from storage its receiver references.
        // Without a tracked origin, that referenced storage supports the published address.
        let referenced = completion
            .into_iter()
            .flat_map(|completion| completion.references())
            .filter_map(|(path, target)| {
                let source = self.storage_place(path)?;

                place.contains(&source).then_some(())?;

                self.storage_place(&target.target.value_observation_path()?)
            })
            .collect::<BTreeSet<_>>();

        for subject in &contract.address_subjects {
            if subject.subject.observes_completion_result() {
                continue;
            }

            let value = bind(&subject.subject);
            let address = address_value(value.clone());

            if address.is_unknown() {
                unsupported.insert(&subject.condition);

                continue;
            }

            let Some(owners) = self
                .cleanup_address_owners(state, entry, &value, &address)
                .or_else(|| (!referenced.is_empty()).then(|| referenced.clone()))
            else {
                unsupported.insert(&subject.condition);

                continue;
            };

            support
                .entry(&subject.condition)
                .or_default()
                .entry(address.clone())
                .or_default()
                .extend(owners);

            if !subject.owning {
                access_subjects.push((&subject.condition, address));
            }
        }

        support.retain(|condition, _| !unsupported.contains(condition));

        let witness_inputs = WitnessInputs {
            entry,
            arguments: &context,
            addresses: &contract.address_subjects,
            direct_owners: &direct_owners,
        };

        for crate::TrustedWitnessSubject { condition: template, subject } in &contract.witness_subjects {
            let guarantee = instantiate(&entry.capture_condition(template));
            let subject_value = instantiate(subject);

            if guarantee.prove_ordinary(&state.assumptions, Some(&state.proofs)) == Some(true) {
                continue;
            }

            let observes_address = contract
                .address_subjects
                .iter()
                .any(|address| &address.condition == template && !address.subject.observes_completion_result());

            if observes_address && !support.contains_key(template) {
                continue;
            }

            self.carry_input_witnesses(
                state,
                &witness_inputs,
                (template, subject),
                (&guarantee, &subject_value),
                |_| support.get(template).cloned().unwrap_or_default(),
            );
        }

        for (template, address) in access_subjects {
            let Some(support) = support.get(template) else {
                continue;
            };

            let guarantee = instantiate(&entry.capture_condition(template));

            carry_address_guarantee(state, &address, &guarantee, support);
        }

        for condition in &contract.guarantees {
            state.assume_contract_condition(instantiate(&entry.capture_condition(condition)));
        }

        for condition in &contract.postconditions {
            instantiate(&entry.capture_condition(condition)).assume(true, &mut state.assumptions);
        }
    }

    fn cleanup_address_owners(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        value: &ExecutionCondition,
        address: &ExecutionCondition,
    ) -> Option<BTreeSet<ExecutionPlace>> {
        let mut owners = state.address_dependencies(value).remove(address);

        for retained in entry.addresses.values().filter_map(|addresses| addresses.get(address)) {
            if retained.iter().all(|owner| state.current.live_value(owner).is_some()) {
                owners.get_or_insert_default().extend(retained.iter().cloned());
            }
        }

        owners
    }

    pub(in crate::analysis::guarantee) fn expire_trusted_scope(
        &self,
        state: &mut ExecutionState,
        scope: bray_bound_tree::StorageScope,
    ) {
        use bray_bound_tree::{StorageIdentity, StorageScope};

        let abandoned;

        let expired = if let StorageScope::AbandonedTransfer { value, .. } = scope {
            let Some(place) = crate::ExecutionPlace::storage_identity(self.storage, value) else {
                return;
            };

            if let Some(bray_bound_tree::AnyBoundNodeId::Expression(expression)) =
                self.storage.identity(value).and_then(|identity| identity.definition_node())
                && self.storage.value_slot(expression) == Some(value)
            {
                state.pending_results.remove(&expression);
            }

            abandoned = [(place, value)];

            abandoned.as_slice()
        } else {
            let Some(expired) = self.scope_places.get(&scope) else {
                return;
            };

            expired.as_slice()
        };

        let values = expired
            .iter()
            .filter(|(_, identity)| {
                // Ending a borrow binding does not destroy the reached storage. The
                // retained physical owner below still retires every dependent view.
                !self.storage.identity_type(*identity).is_some_and(|ty| {
                    matches!(
                        self.request.semantic_values().type_data(ty),
                        bray_symbols::TypeData::Borrow { .. }
                    )
                })
            })
            .filter(|(place, _)| state.current.availability(place) != super::super::current::ValueAvailability::Absent)
            .filter_map(|(place, _)| place.value_in(&state.current))
            .collect::<Vec<_>>();

        let expired_roots = expired.iter().map(|(place, _)| place.root.clone()).collect::<BTreeSet<_>>();

        let external = expired
            .iter()
            .flat_map(|(place, _)| state.current.entry_borrows_under(place))
            .collect::<Vec<_>>();

        state.invalidate_trusted_roots(&expired_roots);

        let lexical = matches!(scope, StorageScope::Block(_) | StorageScope::Iteration(_));

        for (place, identity) in expired {
            if lexical
                && matches!(
                    self.storage.identity(*identity),
                    Some(
                        StorageIdentity::LocalOwned(_)
                            | StorageIdentity::Temporary(_)
                            | StorageIdentity::Evaluated(_)
                            | StorageIdentity::InvocationInput { .. }
                            | StorageIdentity::InvocationResult(_)
                    )
                )
                && state.current.clear_planned_root(place)
            {
                continue;
            }

            // Completion can still use formal data or a retained outcome's
            // explicit absence after the storage and its authority end.
            state.current.retire(place);
        }

        if values.is_empty() {
            return;
        }

        // Retirement and unchanged-value checks use the same retained tree.
        // Borrowed inputs describe caller-owned pointees. Ending their local
        // carriers does not retire those pointees.
        let retained = state
            .current
            .live_values()
            .chain(match self.request.unit().root() {
                bray_bound_tree::BoundUnitRoot::Expression(root) => Some(self.value(state, root)),
                _ => None,
            })
            .chain(state.pending_results.values().cloned())
            .chain(
                self.borrowed_inputs
                    .iter()
                    .map(|input| ExecutionPlace::from(*input))
                    .filter(|place| expired_roots.contains(&place.root))
                    .filter_map(|place| place.value_in(&state.current)),
            )
            .chain(external)
            .collect::<crate::execution_guarantees::RetainedSnapshots>();

        let retired = values
            .into_iter()
            .filter(|value| !retained.retains_owned_snapshot(value))
            .collect::<Vec<_>>();

        // An input aggregate can retire after one of its complete children moved
        // into the result. The child's value survives, but dependencies on the
        // expired storage were invalidated above and cannot be restored here.
        state.retire_trusted_values(retired, retained);
    }
}
