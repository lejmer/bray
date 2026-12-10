use super::model::{ExecutionFlow, ExecutionFlowDomain};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, CheckedExpressionSemantics};

use crate::execution_guarantees::{ExecutionCondition, ExecutionProofCache};
use crate::{CheckerRequestContext, CheckerUnitView};

use super::super::super::fixed_point::{FixedPointOutcome, solve_fixed_point_with};
use super::super::super::model::AnalysisBlock;
use super::super::super::outcomes::CleanupStates;
use super::super::state::ExecutionState;

impl<'a, 'view, C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'a, 'view, C> {
    pub(in crate::analysis::guarantee) fn solve(
        mut self,
        assumptions: &[ExecutionCondition],
        excluded_edges: BTreeSet<crate::analysis::id::AnalysisEdgeId>,
    ) -> Option<ExecutionFlow<'a, 'view, C>> {
        let entry = self.assumptions.to_mut();

        entry.clear();
        entry.extend_from_slice(assumptions);
        self.excluded_edges = excluded_edges;

        self.candidate_evidence
            .get_mut()
            .expect("candidate evidence lock is not poisoned")
            .clear();

        self.consumed_completion_dependencies
            .get_mut()
            .expect("completion dependency lock is not poisoned")
            .clear();

        let mut reached_acyclic = BTreeSet::new();

        let transfer = |block: &AnalysisBlock, input: CleanupStates<ExecutionState>| {
            if input.states().next().is_some() {
                reached_acyclic.insert(block.id());
            }

            self.transfer_owned(block, input)
        };

        let states = match solve_fixed_point_with(self.graph, &self, &self.request, Some(transfer)) {
            FixedPointOutcome::Complete(states) => states,
            FixedPointOutcome::Cancelled => return None,
            FixedPointOutcome::ConvergenceInvariantViolated => {
                panic!("execution condition flow exceeded its finite convergence bound");
            }
        };

        Some(ExecutionFlow { domain: self, states, reached_acyclic })
    }

    pub(in crate::analysis) fn needs_entry_addresses(&self) -> bool {
        !self.pointer_predicates.is_empty() && self.request.trusted_contracts()
            .is_some_and(|contracts| contracts.requirements.iter().any(|condition| {
                condition.observations().any(|condition| matches!(condition.kind(),
                    crate::ExecutionConditionKind::Predicate(predicate, ..) if self.pointer_predicates.contains_key(predicate)))
            }))
    }

    pub(in crate::analysis) fn entry_state(
        &self,
        entry_observations: &[bray_bound_tree::StorageObservedTarget],
    ) -> Option<ExecutionState> {
        let mut state = ExecutionState {
            proofs: Arc::clone(&self.proofs),
            ..Default::default()
        };

        state.current = super::super::current::CurrentValues::with_planned_places(
            std::sync::Arc::clone(self.observed_types),
            std::sync::Arc::clone(self.absent_at_entry),
        );

        for place in self.observed_types.keys() {
            if place.is_callable_input()
                || place.reference().is_some_and(|reference| {
                    self.request
                        .trusted_contracts()
                        .is_some_and(|contracts| contracts.inputs.contains(&reference))
                })
            {
                // Entry places and their immutable snapshots retain the shared field path.
                let input =
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(place)));

                state.current.observe_input(place);

                if self.observed_types[place].is_some_and(|ty| {
                    crate::representation::borrow_target_type(self.request.semantic_values(), ty).is_some()
                }) {
                    // The entry value records its loan role before any capture.
                    // Its referent retains the same formal data used by entry facts.
                    state.current.insert(place.clone(), input.clone().borrowed());
                }

                // Only the formal value owns storage at entry. Observations of
                // its components can cross loans and do not establish ownership.
                if place.is_callable_input()
                    && place.projections.is_empty()
                    && place.reference().is_none_or(|input| !self.borrowed_inputs.contains(&input))
                {
                    state.owned_results.insert(
                        input.clone(),
                        bray_symbols::DependencyOwnedResult::Transfer(
                            bray_symbols::DependencyOwnedTransfer::new(input.clone(), [])
                                .with_preservation(bray_symbols::DependencyValuePreservation::all()),
                        ),
                    );
                }
            }
        }

        let reached_addresses = self.seed_entry_observations(&mut state, entry_observations);

        for (identity, storage) in self.storage.identity_entries() {
            if matches!(storage, bray_bound_tree::StorageIdentity::PostconditionResult(_)) {
                let place = crate::ExecutionPlace::storage_identity(self.storage, identity)
                    .expect("a postcondition result retains its formal storage identity");

                // The caller's produced result is an input to this clause. Its
                // symbolic contents exist at entry without creating an owner.
                state.current.insert(place, ExecutionCondition::result());
            }
        }

        let contracts = self.request.trusted_contracts();

        for condition in self.assumptions.iter().chain(
            contracts
                .into_iter()
                .flat_map(|contracts| contracts.requirements.iter().chain(&contracts.preconditions)),
        ) {
            for place in condition.inputs().into_iter().filter_map(crate::ValueName::initial_place) {
                state.current.observe_input(&place);
            }
        }

        // Bind the declaration to the current entry tree once. Its facts
        // describe that immutable snapshot after the body's slots change.
        let bind = |condition: &ExecutionCondition, state: &ExecutionState| {
            condition.substitute(
                &|input| {
                    state
                        .current
                        .entry_value(input)
                        .unwrap_or_else(|| ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.clone())))
                },
                &ExecutionCondition::result(),
            )
        };

        for assumption in self.input_invariants.iter().chain(self.assumptions.iter()) {
            let assumption = bind(assumption, &state);

            if assumption.prove_ordinary(&state.assumptions, Some(&state.proofs)) == Some(false) {
                return None;
            }

            assumption.assume(true, &mut state.assumptions);
        }

        if let Some(contracts) = contracts {
            for (selection, carriers) in self.dependencies.static_carriers() {
                let place = crate::ExecutionPlace::static_instance(selection.clone());

                let value =
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)));

                state.current.insert(place.clone(), value.clone());

                for carrier in carriers.iter() {
                    let guarantee = crate::execution_condition_from_type_term(
                        self.request.semantic_values(),
                        carrier.guarantee(),
                        0,
                    )
                    .expect("checked initializer condition belongs to the same semantic store")
                    .substitute(&|_| ExecutionCondition::unknown(), &value)
                    .pointer_observations(&self.pointer_predicates);

                    let subject = super::super::trusted::static_carrier(self.request.semantic_values(), carrier.path())
                        .substitute(&|_| ExecutionCondition::unknown(), &value);

                    guarantee.clone().assume(true, &mut state.trusted_assumptions);

                    state.carry_guarantee(subject, guarantee);
                }
            }

            for condition in &contracts.preconditions {
                bind(condition, &state).assume(true, &mut state.assumptions);
            }

            let values = self.request.semantic_values();

            let normalize = |condition: &ExecutionCondition, state: &ExecutionState| {
                bind(condition, state)
                    .with_reference_origins(values, self.dependencies, &state.assumptions)
                    .pointer_observations(&self.pointer_predicates)
            };

            let mut admitted = Vec::with_capacity(contracts.requirements.len());

            for condition in &contracts.requirements {
                let condition = normalize(condition, &state);

                if state.proof().decide(&condition) == Some(false) {
                    return None;
                }

                if !reached_addresses.is_empty() {
                    self.carry_entry_address_requirements(&mut state, &condition, &reached_addresses);
                }

                state.assume_contract_condition(condition.clone());
                admitted.push(condition);
            }

            for crate::TrustedRequiredWitness { condition, subject, containing_value } in &contracts.required_witnesses
            {
                let witness = normalize(condition, &state);
                let subject = subject.with_reference_origins(values, self.dependencies, &state.assumptions);
                let carriers = subject.carrier_inputs(values, self.dependencies, *containing_value);

                for subject in carriers {
                    let place = subject.initial_place().expect("an entry witness names a formal input");

                    state.current.observe_input(&place);

                    let carrier = place
                        .value_in(&state.current)
                        .expect("a checked entry witness names an observed carrier");

                    state.carry_guarantee(carrier, witness.clone());
                }
            }

            for (condition, owner) in self.allocation_subjects(&admitted) {
                let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(owner));

                state.allocation_owners.insert(condition.clone(), owner.clone());

                state.carry_guarantee(owner, condition);
            }
        }

        Some(state)
    }

    fn seed_entry_observations(
        &self,
        state: &mut ExecutionState,
        observations: &[bray_bound_tree::StorageObservedTarget],
    ) -> BTreeMap<crate::ValueName, crate::ExecutionPlace> {
        use crate::ExecutionPlace;
        use bray_symbols::DependencyReferenceKind;

        let mut addresses = BTreeMap::new();

        for reached in observations {
            let bray_bound_tree::StorageOrigin::Entry { reference, kind, .. } = &reached.target.origin else {
                unreachable!("entry proof observations retain their checked input origin");
            };

            let Some(place) = self.storage_place(reference) else {
                continue;
            };

            match kind {
                DependencyReferenceKind::Borrow if place.is_callable_input() => {
                    state.current.observe_entry_borrow(place);
                }
                DependencyReferenceKind::Address => {
                    let ty = reached.pointee.expect("entry address support retains its pointee type");

                    addresses.insert(
                        crate::ValueName::initial(&place),
                        ExecutionPlace::pointee(self.storage, &reached.target, ty),
                    );
                }
                _ => {}
            }
        }

        addresses
    }

    fn carry_entry_address_requirements(
        &self,
        state: &mut ExecutionState,
        requirement: &ExecutionCondition,
        reached: &BTreeMap<crate::ValueName, crate::ExecutionPlace>,
    ) {
        use crate::ExecutionConditionKind;

        let mut addresses = crate::execution_guarantees::AddressDependencies::new();

        for observation in requirement.observations() {
            let ExecutionConditionKind::Trusted(predicate) = observation.kind() else {
                continue;
            };

            let ExecutionConditionKind::Predicate(symbol, _, arguments) = predicate.kind() else {
                continue;
            };

            let Some(indices) = self.pointer_predicates.get(symbol) else {
                continue;
            };

            for index in *indices {
                let address = arguments[*index].descriptor_identity();

                let Some((root, path)) = address.observation_path() else {
                    continue;
                };

                let ExecutionConditionKind::Input(formal) = root.kind() else {
                    continue;
                };

                let formal = path.into_iter().fold(formal.clone(), crate::ValueName::component);

                let Some(target) = reached.get(&formal) else {
                    continue;
                };

                addresses.entry(address.clone()).or_default().insert(target.clone());
            }
        }

        for address in addresses.keys() {
            state
                .witnesses
                .entry(address.clone())
                .or_default()
                .carry(requirement, false, &addresses);
        }
    }
}

impl<'a, 'view, C: CheckerRequestContext + ?Sized> ExecutionFlow<'a, 'view, C> {
    pub(in crate::analysis::guarantee) fn into_domain(self) -> ExecutionFlowDomain<'a, 'view, C> {
        let ExecutionFlow { mut domain, states, .. } = self;

        drop(states);
        domain.proofs = Arc::new(ExecutionProofCache::new(Arc::clone(domain.value_types)));

        domain
    }

    pub(in crate::analysis::guarantee) fn matches_inputs(
        &self,
        assumptions: &[ExecutionCondition],
        excluded: &BTreeSet<crate::analysis::id::AnalysisEdgeId>,
    ) -> bool {
        self.domain.assumptions.as_ref() == assumptions && &self.domain.excluded_edges == excluded
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "flow preparation consumes tables from independent checker queries without hidden lookups"
)]
pub(crate) fn prepare_execution_flow<'a, 'view, C: CheckerRequestContext + ?Sized>(
    prepared: &'a crate::PreparedBodyAnalysis,
    request: CheckerUnitView<'view, C>,
    semantics: &'a CheckedExpressionSemantics,
    assumptions: Cow<'a, [ExecutionCondition]>,
    storage: &'a bray_bound_tree::StoragePlan,
    memory: &'a bray_bound_tree::CheckedMemoryOperations,
    contracts: &'a BTreeMap<BoundExpressionId, Vec<crate::ExecutionCompletionContract>>,
    dependencies: &'a bray_bound_tree::CheckedDependencyContracts,
    liveness: &'a bray_bound_tree::Liveness,
) -> ExecutionFlowDomain<'a, 'view, C> {
    const POINTER_PREDICATES: &[(&str, bool, &[usize])] = &[
        ("ValidRead", true, &[0]),
        ("ValidWrite", true, &[0]),
        ("AlignedFor", true, &[0]),
        ("CallableAddressValid", true, &[0]),
        ("NonOverlapping", true, &[0, 2]),
        ("DeviceValidRead", true, &[0]),
        ("DeviceValidWrite", true, &[0]),
        ("DeviceAlignedFor", true, &[0]),
        ("InitializedAs", false, &[0]),
        ("InitializedRangeAs", false, &[0]),
        ("DeviceInitializedAs", false, &[0]),
        ("SharedAliasValid", false, &[0]),
        ("ExclusiveAliasValid", false, &[0]),
        ("EpochCurrent", false, &[0]),
        ("SynchronizedAccess", false, &[0]),
        ("MovementStable", false, &[0]),
        ("FinalizationPending", false, &[0]),
    ];

    let (pointer_predicates, mut content_predicates): (BTreeMap<_, _>, BTreeSet<_>) = request
        .trusted_contracts()
        .into_iter()
        .flat_map(|_| POINTER_PREDICATES.iter().copied())
        .filter_map(|(name, preserves_contents, pointers)| {
            let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(name)
                .expect("closed pointer predicate key must be valid");

            request
                .context()
                .available_compiler_known_symbols()
                .provider()
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&key)
                .map(|predicate| (predicate.into(), preserves_contents, pointers))
        })
        .fold(
            (BTreeMap::new(), BTreeSet::new()),
            |(mut pointers, mut contents), (predicate, preserves_contents, arguments)| {
                pointers.insert(predicate, arguments);

                // Initialization observes pointer values too, but writes must still
                // invalidate it independently of spatial permissions.
                if preserves_contents {
                    contents.insert(predicate);
                }

                (pointers, contents)
            },
        );

    let owned_allocation = request
        .context()
        .available_compiler_known_symbols()
        .provider()
        .declaration_symbol::<bray_symbols::PredicateSymbolId>(
            &bray_compiler_known::CompilerKnownDeclarationKey::try_new("OwnedAllocation")
                .expect("closed allocation predicate key must be valid"),
        )
        .map(Into::into);

    let initialized_range = request
        .context()
        .available_compiler_known_symbols()
        .provider()
        .declaration_symbol::<bray_symbols::PredicateSymbolId>(
            &bray_compiler_known::CompilerKnownDeclarationKey::try_new("InitializedRangeAs")
                .expect("closed initialized range predicate key must be valid"),
        )
        .map(Into::into);

    content_predicates.extend(owned_allocation);

    let mut retained_storage = BTreeSet::new();

    for call in dependencies.calls().values() {
        collect_retained_storage(call.result().requirements(), &mut retained_storage);

        for report in call.report_contracts() {
            collect_retained_storage(report.requirements(), &mut retained_storage);
        }
    }

    ExecutionFlowDomain {
        candidate_evidence: Default::default(),
        storage_places: Default::default(),
        consumed_completion_dependencies: Default::default(),
        // Exact immutable query results survive cleanup-feasibility rounds within this body.
        proofs: Arc::new(ExecutionProofCache::new(Arc::clone(&prepared.value_types))),
        dependencies,
        liveness,
        retained_storage,
        sequence_length: prepared.sequence_length,
        has_restricted_operations: prepared.has_restricted_operations,
        certify_predicate: false,
        observed_types: &prepared.observed_types,
        value_types: &prepared.value_types,
        absent_at_entry: &prepared.absent_at_entry,
        pattern_conditions: &prepared.pattern_conditions,
        borrowed_inputs: &prepared.borrowed_inputs,
        values: &prepared.values,
        scope_places: &prepared.scope_places,
        yield_targets: &prepared.yield_targets,
        generator_observations: &prepared.generator_observations,
        graph: &prepared.graph,
        completion_blocks: prepared.graph.completion_exits().map(|exit| exit.block()).collect(),
        excluded_edges: BTreeSet::new(),
        result_edges: &prepared.result_edges,
        invocation_failures: &prepared.invocation_failures,
        request,
        semantics,
        assumptions,
        input_invariants: &prepared.input_invariants,
        union_variants: &prepared.union_variants,
        literals: &prepared.literals,
        storage,
        contracts,
        disposal: &prepared.cleanup,
        memory,
        checked_body: None,
        pointer_predicates,
        content_predicates,
        owned_allocation,
        initialized_range,
    }
}

fn collect_retained_storage(
    requirements: &[bray_bound_tree::BoundDependencyRequirement],
    output: &mut BTreeSet<bray_bound_tree::StorageAccessId>,
) {
    for requirement in requirements {
        if let Some(access) = requirement.retained_storage_access() {
            output.insert(access);
        } else if let bray_bound_tree::BoundDependencyRequirement::Guarded(guard) = requirement {
            collect_retained_storage(guard.requirements(), output);
        }
    }
}
