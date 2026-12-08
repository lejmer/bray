use std::collections::BTreeSet;

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use crate::{CheckerRequestContext, ExecutionCondition, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn complete_returned_carriers(
        &self,
        state: &mut ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        value: &ExecutionCondition,
        carriers: &[bray_symbols::DependencyWitnessCarrier<bray_bound_tree::StorageProjection>],
        (selected, output): (
            Option<(
                &bray_bound_tree::BoundCallStorage,
                impl Fn(bray_symbols::DependencySubjectRoot) -> Option<bray_symbols::SymbolOrdinal>,
            )>,
            Option<&crate::ExecutionPlace>,
        ),
        (instantiate, bind_declared): (
            &impl Fn(&ExecutionCondition) -> ExecutionCondition,
            &impl Fn(
                &ExecutionCondition,
            ) -> Option<(
                BTreeSet<crate::ExecutionPlace>,
                crate::execution_guarantees::AddressDependencies,
            )>,
        ),
    ) -> BTreeSet<ExecutionCondition> {
        use crate::execution_guarantees::ExecutionObservationKind;

        let mut installed = BTreeSet::new();

        for carrier in carriers {
            let owner = carrier.path().iter().copied().fold(value.clone(), ExecutionCondition::project);

            if !matches!(owner.ownership_identity(), Some((ExecutionObservationKind::Owned, _))) {
                continue;
            }

            let formal = entry.formal_condition(self.request.semantic_values(), carrier.guarantee());

            let condition = instantiate(&entry.capture_condition(&formal));

            if !condition.contains_trusted()
                || condition.contains_unknown()
                || condition.prove_ordinary(&state.assumptions, Some(&state.proofs)) == Some(true)
            {
                continue;
            }

            let support = match carrier.support() {
                Some(support) => self.bind_returned_witness_support(
                    state,
                    entry,
                    (value, &condition),
                    support,
                    selected.as_ref(),
                    output,
                ),
                None => bind_declared(&condition),
            };

            let Some(support) = support else {
                continue;
            };

            self.carry_result_guarantee(state, &owner, &condition, false, true, support);
            installed.insert(condition);
        }

        for condition in &installed {
            state.assume_contract_condition(condition.clone());
        }

        installed
    }

    fn bind_returned_witness_support(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        (result, condition): (&ExecutionCondition, &ExecutionCondition),
        support: &bray_symbols::DependencyWitnessSupport,
        selected: Option<&(
            &bray_bound_tree::BoundCallStorage,
            impl Fn(bray_symbols::DependencySubjectRoot) -> Option<bray_symbols::SymbolOrdinal>,
        )>,
        output: Option<&crate::ExecutionPlace>,
    ) -> Option<(
        BTreeSet<crate::ExecutionPlace>,
        crate::execution_guarantees::AddressDependencies,
    )> {
        use bray_symbols::DependencySubjectRoot;

        let values = self.request.semantic_values();

        let bind_owner = |subject: &bray_symbols::DependencySubject| -> Option<BTreeSet<crate::ExecutionPlace>> {
            let root = subject.subject_root();

            if let DependencySubjectRoot::StaticInstance(id, _) = root {
                let path = crate::storage::storage_projections(values, subject.projections())?;

                let place =
                    crate::ExecutionPlace::static_instance(values.static_reference(id).clone()).project(&path)?;

                return Some([place].into());
            }

            if root == DependencySubjectRoot::Result {
                let path = crate::storage::storage_projections(values, subject.projections())?;

                let value = path.iter().copied().fold(result.clone(), ExecutionCondition::project);

                if value.is_unknown() {
                    return None;
                }

                return Some([output?.clone().project(&path)?].into());
            }

            let (storage, input_ordinal) = selected?;

            let (_, route) = storage.subject(subject)?;

            let ordinal = input_ordinal(root)?;

            let argument = entry.arguments.get(&ValueName::argument(ordinal))?;

            // An owned argument is held by this frame. It cannot supply the
            // caller's original storage lifetime after admission.
            if !argument.is_reference()
                || !bray_bound_tree::StoragePath::inline_projections(route.projections())
                || route.steps().len() > 1
                || route.steps().first().is_some_and(|step| {
                    !matches!(step, bray_bound_tree::StorageReferenceStep::ReadBorrow { index: 0, .. })
                })
            {
                return None;
            }

            let retained = entry.borrow_owners.get(&ordinal).into_iter().flat_map(|owners| owners.iter());

            let mut owners = BTreeSet::new();

            for place in retained {
                state.current.live_value(place)?;

                owners.insert(place.clone());
            }

            let address = entry.argument_storage(ordinal)?.known_address()?.project(route.projections());

            let place = crate::ExecutionPlace::storage_path(self.storage, &address.value_observation_path()?)?;

            state.current.live_value(&place)?;

            owners.insert(place);

            Some(owners)
        };

        let bind_owners = |subjects: &BTreeSet<bray_symbols::DependencySubject>| {
            let mut owners = BTreeSet::new();

            for subject in subjects {
                owners.extend(bind_owner(subject)?);
            }

            Some(owners)
        };

        let owners = bind_owners(support.owners())?;
        let mut addresses = crate::execution_guarantees::AddressDependencies::new();

        let bind_address = |subject: &bray_symbols::DependencySubject| -> Option<BTreeSet<crate::ExecutionPlace>> {
            use bray_bound_tree::{StorageProjection, StorageReferenceStep};
            use bray_symbols::DependencyProjection;

            if subject.projections().last() != Some(&DependencyProjection::AddressTarget) {
                return bind_owner(subject);
            }

            let (storage, input_ordinal) = selected?;

            let (_, route) = storage.subject(subject)?;

            let (StorageProjection::AddressTarget, path) = route.projections().split_last()? else {
                return None;
            };

            let (StorageReferenceStep::ReadAddress { index, .. }, prior) = route.steps().split_last()? else {
                return None;
            };

            if *index != path.len() || !prior.iter().all(|step| matches!(step, StorageReferenceStep::ReadBorrow { .. }))
            {
                return None;
            }

            let input = ValueName::argument(input_ordinal(subject.subject_root())?);
            let argument = entry.arguments.get(&input)?;

            let descriptor = path
                .iter()
                .copied()
                .fold(argument.clone(), ExecutionCondition::project)
                .into_referent();

            entry.addresses.get(&input)?.get(descriptor.descriptor_identity()).cloned()
        };

        // The portable witness may observe an address through a formal receiver.
        // Admission already has the address and the storage that actually bounds it.
        for (address, places) in entry
            .addresses
            .values()
            .flatten()
            .filter(|(address, _)| condition.observes_trusted(address))
        {
            addresses.entry(address.clone()).or_default().extend(places.iter().cloned());
        }

        for (term, sources) in support.addresses() {
            let descriptor = entry.bind_term(values, *term, result);

            if descriptor.contains_unknown() {
                return None;
            }

            let address = descriptor.descriptor_identity();

            if let std::collections::btree_map::Entry::Vacant(entry) = addresses.entry(address.clone()) {
                let mut bound = BTreeSet::new();

                for source in sources {
                    bound.extend(bind_address(source)?);
                }

                entry.insert(bound);
            }
        }

        Some((owners, addresses))
    }
}
