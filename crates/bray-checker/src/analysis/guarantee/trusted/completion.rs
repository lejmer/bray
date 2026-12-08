use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use super::guarantees::{CompletionGuarantees, GuaranteePublication, TrustedCall};
use crate::execution_guarantees::ExecutionOutput;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionPlace, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    fn call_completion_owners(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        references: &BTreeMap<bray_bound_tree::StoragePath, bray_bound_tree::StorageObservedTarget>,
        guarantees: &CompletionGuarantees<'_>,
    ) -> BTreeMap<ValueName, ExecutionCondition> {
        let mut inputs = BTreeSet::new();

        for ordinal in entry.input_borrow_kinds.keys() {
            let positional = ValueName::argument(*ordinal);
            let actual = entry.actual_input_place(self.storage, &positional);

            if let Some(actual) = actual {
                inputs.insert((actual.clone(), positional));

                for (formal, formal_ordinal) in &entry.input_ordinals {
                    if formal_ordinal == ordinal {
                        let actual = entry
                            .actual_input_place(self.storage, formal)
                            .expect("an admitted formal alias retains its positional storage");

                        inputs.insert((actual, formal.clone()));
                    }
                }
            }
        }

        self.completion_owners(state, inputs, references, guarantees.witness_subjects())
    }

    pub(super) fn completion_owners<'subject>(
        &self,
        state: &ExecutionState,
        inputs: impl IntoIterator<Item = (ExecutionPlace, ValueName)>,
        references: &BTreeMap<bray_bound_tree::StoragePath, bray_bound_tree::StorageObservedTarget>,
        subjects: impl IntoIterator<Item = &'subject ExecutionCondition>,
    ) -> BTreeMap<ValueName, ExecutionCondition> {
        let inputs = inputs.into_iter().collect::<Vec<_>>();

        let references = references
            .iter()
            .filter_map(|(path, target)| Some((self.storage_place(path)?, target)))
            .collect::<BTreeMap<_, _>>();

        let mut owners = BTreeMap::<ValueName, BTreeSet<ExecutionCondition>>::new();

        for subject in subjects {
            let Some((root, path)) = subject.observation_path() else {
                continue;
            };

            let crate::ExecutionConditionKind::Input(formal_root) = root.kind() else {
                continue;
            };

            let mut formal = formal_root.clone();

            formal.projections = path.into();

            for (actual_root, input_root) in &inputs {
                if !input_root.contains(&formal) {
                    continue;
                }

                let actual = formal.projections[input_root.projections.len()..]
                    .iter()
                    .copied()
                    .fold(actual_root.clone(), ExecutionPlace::component);

                let owner = if let Some(target) = references.get(&actual) {
                    self.current_target_value(state, &target.target, target.pointee)
                } else {
                    state.current.live_value(&actual).filter(|value| !value.is_reference())
                };

                let Some(owner) = owner else {
                    continue;
                };

                owners.entry(formal.clone()).or_default().insert(owner.clone());
            }
        }

        owners
            .into_iter()
            .filter_map(|(formal, owners)| {
                let mut owners = owners.into_iter();
                let owner = owners.next()?;

                owners.next().is_none().then_some((formal, owner))
            })
            .collect()
    }

    pub(in crate::analysis::guarantee) fn complete_trusted_call(
        &self,
        state: &mut ExecutionState,
        (invocation, publication): (bray_bound_tree::BoundExecutionSite, bray_bound_tree::BoundExecutionSite),
        frame: Option<&Arc<crate::ExecutionCallEvidence>>,
        output: Option<&crate::ExecutionPlace>,
        result: ExecutionCondition,
        observations: &bray_bound_tree::StorageCompletion,
    ) -> ExecutionCondition {
        // Calls without trusted clauses still establish checked result identities.
        // An empty contract contributes no authority or preservation guarantees.
        let ordinary = crate::TrustedCallContract { completes: true, ..Default::default() };

        let contract = self
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation))
            .unwrap_or(&ordinary);

        let Some(entry) = self.completed_entry(state, invocation, frame, &result, contract) else {
            return result;
        };

        let (row_guarantees, published_guarantees) = CompletionGuarantees::prepare(contract, &entry);

        let admission = frame.is_none().then_some(invocation);

        let call = TrustedCall {
            invocation,
            publication,
            output,
            contract,
            entry: &entry,
            observations,
        };

        let completed = self.complete_entry_outputs(
            state,
            (Some(invocation), publication),
            &result,
            &entry,
            |state, value, row| {
                if let Some(admission) = admission {
                    let completed = state
                        .entries
                        .get_mut(&admission)
                        .expect("ordinary completion retains its admitted entry");

                    if completed.assumptions != entry.assumptions
                        || completed.trusted_assumptions != entry.trusted_assumptions
                    {
                        let completed = Arc::make_mut(completed);

                        completed.assumptions.clone_from(&entry.assumptions);

                        completed.trusted_assumptions.clone_from(&entry.trusted_assumptions);
                    }
                }

                self.complete_admitted_call(state, &call, &row_guarantees, &result, value, row)
            },
        );

        let Some(result) = completed else {
            return result;
        };

        self.publish_reached_contract(state, &call, &published_guarantees, admission, &result);

        result
    }

    fn publish_reached_contract(
        &self,
        state: &mut ExecutionState,
        call: &TrustedCall<'_>,
        guarantees: &CompletionGuarantees<'_>,
        admission: Option<bray_bound_tree::BoundExecutionSite>,
        result: &ExecutionCondition,
    ) {
        let TrustedCall {
            invocation,
            publication,
            contract,
            entry,
            observations,
            ..
        } = *call;

        let expression = match invocation {
            bray_bound_tree::BoundExecutionSite::Node(bray_bound_tree::AnyBoundNodeId::Expression(expression)) => {
                Some(expression)
            }
            _ => None,
        };

        if guarantees.is_empty()
            && contract.postconditions.is_empty()
            && expression.is_none_or(|expression| !self.contracts.contains_key(&expression))
        {
            return;
        }

        // Binding a result guard on a single row can erase it. These declarations
        // observe the published result and current borrowed contents together.
        let mutation = bray_bound_tree::StorageMutation::Operation(publication);

        let (arguments, owners) =
            self.completed_call_observations(state, invocation, mutation, entry, !guarantees.is_empty());

        let instantiate = self.completion_instantiator(invocation, entry, &arguments, result);

        if !guarantees.is_empty() {
            let direct_owners = self.call_completion_owners(state, entry, observations.references(), guarantees);

            let references = self.dependencies.calls().get(&invocation).map_or_else(Vec::new, |call| {
                let completed = admission.and_then(|site| state.admitted_call(site)).unwrap_or(entry);

                call.storage().reference_outputs(
                    call.captured_values()
                        .iter()
                        .enumerate()
                        .filter_map(|(index, row)| completed.outputs.is_admitted(index).then_some(row)),
                )
            });

            let publication = GuaranteePublication {
                call,
                references: &references,
                guarantees,
                owners: &owners,
                instantiate: &instantiate,
            };

            self.publish_call_guarantees(state, &publication, result, &arguments, &direct_owners, &BTreeSet::new());
        }

        for condition in &contract.postconditions {
            let condition = instantiate(&entry.capture_condition(condition));

            condition.assume(true, &mut state.assumptions);
        }

        if let Some(expression) = expression {
            self.assume_call_postconditions(state, expression, entry, result, &arguments);
        }
    }

    fn complete_admitted_call(
        &self,
        state: &mut ExecutionState,
        call: &TrustedCall<'_>,
        guarantees: &CompletionGuarantees<'_>,
        producer: &ExecutionCondition,
        result: ExecutionCondition,
        row: Option<&ExecutionOutput>,
    ) -> ExecutionCondition {
        let TrustedCall {
            invocation,
            publication,
            output,
            contract,
            entry,
            observations,
        } = *call;

        let selection = invocation
            .expression()
            .and_then(|expression| self.semantics.selections().expression(expression));

        let ordinal = |root| selection?.invocation_input_ordinal(invocation, root);
        let checked = self.dependencies.calls().get(&invocation);

        let references = checked.map_or_else(Vec::new, |call| {
            ExecutionOutput::reference_relations(row, call.storage(), call.captured_values())
        });

        let preserved = self.preserved_borrowed_inputs(&references, &entry.arguments, &ordinal);
        let empty_ownership = bray_symbols::DependencyOwnedResult::default();
        let ownership = row.map_or(&empty_ownership, |row| &row.ownership);
        let carriers = row.map_or(&[][..], |row| row.carriers.as_ref());

        let result = self.complete_transferred_ownership(
            state,
            publication,
            checked.map(|call| call.storage()),
            entry,
            result,
            (ownership, preserved),
        );

        state.invalidate_trusted_values(contract.transferred_inputs.iter().map(|input| {
            // The transferred owner values retain their immutable entry observations.
            entry
                .arguments
                .get(&ValueName::from(*input))
                .expect("selected storage formation retains its transferred input")
                .clone()
        }));

        let mutation = bray_bound_tree::StorageMutation::Operation(publication);

        let result = match self.dependencies.calls().get(&invocation).and_then(|contract| {
            contract
                .storage()
                .subject(&bray_symbols::DependencySubject::root(
                    bray_symbols::DependencySubjectRoot::Result,
                ))
                .map(|(ty, _)| ty)
        }) {
            Some(ty) => result.coerce(self.request.semantic_values(), ty, ty),
            None => result,
        };

        let result = self.complete_returned_references(state, mutation, output, (producer, result), observations);

        if guarantees.is_empty() && carriers.is_empty() {
            return result;
        }

        {
            let (arguments, owners) = self.completed_call_observations(state, invocation, mutation, entry, true);

            let instantiate = self.completion_instantiator(invocation, entry, &arguments, &result);
            let selected = checked.map(|call| (call.storage(), ordinal));

            let publication = GuaranteePublication {
                call,
                references: &references,
                guarantees,
                owners: &owners,
                instantiate: &instantiate,
            };

            let bind_declared = |condition: &ExecutionCondition| {
                contract
                    .guarantees
                    .iter()
                    .flat_map(ExecutionCondition::conjuncts)
                    .filter(|template| template.observes_completion_result())
                    .map(|template| entry.capture_condition(template))
                    .find(|template| instantiate(template).implies(condition))
                    .map(|template| self.result_guarantee_owners(&publication, &template, true))
            };

            let supported = self.complete_returned_carriers(
                state,
                entry,
                &result,
                carriers,
                (selected, output),
                (&instantiate, &bind_declared),
            );

            let direct_owners = self.call_completion_owners(state, entry, observations.references(), guarantees);

            self.publish_call_guarantees(state, &publication, &result, &arguments, &direct_owners, &supported);
        }

        result
    }

    fn completion_instantiator<'a>(
        &'a self,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: &crate::ExecutionCallEvidence,
        arguments: &'a BTreeMap<ValueName, ExecutionCondition>,
        result: &'a ExecutionCondition,
    ) -> impl Fn(&ExecutionCondition) -> ExecutionCondition + 'a {
        let transfer_equalities = self.completion_transfer_equalities(invocation, entry);

        move |condition: &ExecutionCondition| {
            let condition = condition.substitute(
                &|name| name.value_in(arguments).unwrap_or_else(ExecutionCondition::unknown),
                result,
            );

            match &transfer_equalities {
                Some(equalities) => condition.with_equalities(equalities),
                None => condition,
            }
            .pointer_observations(&self.pointer_predicates)
        }
    }

    fn completion_transfer_equalities(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: &crate::ExecutionCallEvidence,
    ) -> Option<Arc<BTreeMap<ExecutionCondition, ExecutionCondition>>> {
        match invocation {
            bray_bound_tree::BoundExecutionSite::ScopedExit(expression) => {
                Some(self.proofs.equalities(&entry.assumptions, Some(expression)))
            }
            _ => None,
        }
    }

    fn completed_entry(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        frame: Option<&Arc<crate::ExecutionCallEvidence>>,
        result: &ExecutionCondition,
        contract: &crate::TrustedCallContract,
    ) -> Option<Arc<crate::ExecutionCallEvidence>> {
        let mut entry = frame
            .or_else(|| state.entries.get(&invocation))
            .filter(|entry| {
                // Normal completion establishes ordinary requirements, including runtime
                // checks. Trusted requirements still need authority at the call boundary.
                entry.trusted_boundary || self.prove_trusted_requirements(entry, &contract.requirements).is_ok()
            })
            .cloned()?;

        if (frame.is_none() && entry.pending_execution)
            || !contract.completes
                && matches!(result.kind(), crate::ExecutionConditionKind::Expression(expression) if invocation == (*expression).into())
        {
            return None;
        }

        let preconditions =
            assume_normal_entry(&mut entry, &contract.preconditions, &contract.requirements, &state.proofs)?;

        for (condition, domain) in preconditions.into_iter().filter(|_| frame.is_none()) {
            // A completed runtime check establishes its captured value, not a new
            // capability or a claim about mutable borrowed storage after the call.
            if domain == bray_symbols::PredicateDomain::Value
                && condition != ExecutionCondition::unknown()
                && !condition.observes_live(None)
            {
                condition.assume(true, &mut state.assumptions);
            }
        }

        Some(entry)
    }
}

fn assume_normal_entry(
    entry: &mut Arc<crate::ExecutionCallEvidence>,
    preconditions: &[(ExecutionCondition, bray_symbols::PredicateDomain)],
    requirements: &[ExecutionCondition],
    cache: &crate::execution_guarantees::ExecutionProofCache,
) -> Option<Vec<(ExecutionCondition, bray_symbols::PredicateDomain)>> {
    if preconditions.is_empty() && requirements.is_empty() {
        return Some(Vec::new());
    }

    let preconditions = preconditions
        .iter()
        .map(|(condition, domain)| (condition, *domain))
        .chain(
            requirements
                .iter()
                .map(|condition| (condition, bray_symbols::PredicateDomain::Trusted)),
        )
        .map(|(condition, domain)| (entry.bind_condition(condition, &ExecutionCondition::unknown()), domain))
        .collect::<Vec<_>>();

    // A disproven entry cannot complete normally. Unknown ordinary requirements
    // can pass their runtime checks; capture that entry evidence for completion guards.
    if preconditions
        .iter()
        .any(|(condition, _)| condition.prove_ordinary(&entry.assumptions, Some(cache)) == Some(false))
    {
        return None;
    }

    for (condition, domain) in &preconditions {
        // The caller has already established or acknowledged trusted requirements.
        // Preserve that admission in the immutable entry, independently of live storage.
        if *domain == bray_symbols::PredicateDomain::Value {
            condition.clone().assume(true, &mut Arc::make_mut(entry).assumptions);
        } else if *domain == bray_symbols::PredicateDomain::Trusted {
            condition.clone().assume(true, &mut Arc::make_mut(entry).trusted_assumptions);
        }
    }

    Some(preconditions)
}

#[cfg(test)]
mod admission_tests {
    use super::assume_normal_entry;
    use crate::{ExecutionCallEvidence, ExecutionCondition, ValueName};
    use std::sync::Arc;

    #[test]
    fn completed_admission_keeps_checked_requirements_out_of_pre_entry_evidence() {
        let input = ValueName::argument(bray_symbols::SymbolOrdinal::new(0));

        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(
            bray_symbols::SymbolOrdinal::new(1),
        )));

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

        let substitution = crate::test_support::empty_substitution(predicate.into());

        let requirement =
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
                predicate.into(),
                substitution,
                vec![ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.clone())).borrowed()],
            ))));

        let mut before = ExecutionCallEvidence::default();

        before.arguments.insert(input, owner);

        let before = Arc::new(before);
        let mut completed = Arc::clone(&before);

        assert!(before.prove_trusted_requirements(std::slice::from_ref(&requirement)).is_err());

        assume_normal_entry(&mut completed, &[], std::slice::from_ref(&requirement), &Default::default())
            .expect("test entry assumption applies");

        assert!(completed.prove_trusted_requirements(std::slice::from_ref(&requirement)).is_ok());

        assert!(before.prove_trusted_requirements(std::slice::from_ref(&requirement)).is_err());

        assert!(
            assume_normal_entry(
                &mut completed,
                &[(ExecutionCondition::boolean(false), bray_symbols::PredicateDomain::Value)],
                &[],
                &Default::default()
            )
            .is_none()
        );
    }
}
