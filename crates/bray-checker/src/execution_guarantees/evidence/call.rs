use std::sync::Arc;

use super::super::ExecutionCondition as Condition;
use super::model::{ArgumentRegions, ExecutionCallEvidence, ExecutionFailureRow, UnprovenExecutionCondition};

impl ExecutionCallEvidence {
    /// The caller's values that the frame input that `value` is part of can hold.
    pub(crate) fn frame_input_sources(&self, value: &Condition) -> impl Iterator<Item = &Condition> {
        super::super::deferred::frame_input_root(value)
            .and_then(|root| self.input_sources.get(&root))
            .into_iter()
            .flatten()
    }

    /// Names each frame input that can hold only one of the caller's values after that value.
    pub(crate) fn named_after_sources(&self, value: &Condition) -> Condition {
        let values = self
            .input_sources
            .iter()
            .filter_map(|(input, sources)| {
                let mut sources = sources.iter();
                let source = sources.next().filter(|_| sources.next().is_none())?;

                Some((
                    Condition::new(crate::ExecutionConditionKind::Input(input.clone())),
                    source.clone(),
                ))
            })
            .collect();

        super::super::ExecutionSubstitution::new(&values, &std::collections::BTreeMap::new()).value(value)
    }

    /// Whether reusing an evaluation can change this reached admission.
    pub(crate) fn observes_retiring_evaluation(&self, stale: &impl Fn(&Condition) -> bool) -> bool {
        (self.pending_execution
            && self
                .assumptions
                .iter()
                .chain(&self.trusted_assumptions)
                .any(|(condition, _)| stale(condition)))
            || self.witness_support_revoked(&|owner, _| stale(owner), &|_, condition, support, _| {
                stale(condition) || support.addresses.keys().any(stale)
            })
            || self
                .arguments
                .values()
                .chain(self.outputs.conditions())
                .chain(self.extracted_values.values())
                .any(stale)
    }

    /// Expires observations of a reused name within this one admission.
    pub(crate) fn retire_evaluation(
        &mut self,
        mutation: bray_bound_tree::StorageMutation,
        stale: &impl Fn(&Condition) -> bool,
    ) {
        self.revoke_witness_support(&|owner, _| stale(owner), &|_, condition, support, _| {
            stale(condition) || support.addresses.keys().any(stale)
        });

        if self.pending_execution {
            self.assumptions.retain(|(condition, _)| !stale(condition));

            self.trusted_assumptions.retain(|(condition, _)| !stale(condition));
        }

        for value in self.arguments.values_mut().filter(|value| stale(value)) {
            *value = value.without_evaluation(mutation);
        }

        if self.outputs.conditions().any(stale) {
            self.outputs = self
                .outputs
                .try_map(|value| Ok::<_, std::convert::Infallible>(value.without_evaluation(mutation)))
                .expect("evaluation retirement is total");
        }

        self.extracted_values.retain(|_, value| !stale(value));
    }

    /// Forgets every fact that names a join path after `last`.
    pub(crate) fn retire_join_paths(self: &mut Arc<Self>, last: u32) {
        let stale = |condition: &Condition| condition.last_join_path() > last;

        // Later joins reuse the retired names, so the callee's path conditions can no longer take them.
        if self.callee_paths.is_some_and(|(first, count)| first + count > last + 1) {
            Arc::make_mut(self).callee_paths = None;
        }

        let owner_revoked = |owner: &Condition, _: &super::super::ExecutionWitness| stale(owner);

        let clause_revoked =
            |_: &Condition, condition: &Condition, _: &super::super::ExecutionGuarantee, _| stale(condition);

        if !self
            .assumptions
            .iter()
            .chain(self.trusted_assumptions.iter())
            .any(|(condition, _)| stale(condition))
            && !self.witness_support_revoked(&owner_revoked, &clause_revoked)
        {
            return;
        }

        let evidence = Arc::make_mut(self);

        evidence.revoke_witness_support(&owner_revoked, &clause_revoked);

        evidence.assumptions.retain(|(condition, _)| !stale(condition));

        evidence.trusted_assumptions.retain(|(condition, _)| !stale(condition));
    }

    pub(crate) fn witness_support_revoked(
        &self,
        owner_revoked: &impl Fn(&Condition, &super::super::ExecutionWitness) -> bool,
        clause_revoked: &impl Fn(
            &Condition,
            &Condition,
            &super::super::ExecutionGuarantee,
            *const super::super::ExecutionWitness,
        ) -> bool,
    ) -> bool {
        self.witness_inputs.iter().any(|(owner, witness)| {
            owner_revoked(owner, witness)
                || witness
                    .conditions
                    .iter()
                    .any(|(condition, support)| clause_revoked(owner, condition, support, Arc::as_ptr(witness)))
        }) || self.witness_allocations.iter().any(|(condition, owner)| {
            self.witness_inputs
                .get(owner)
                .is_none_or(|witness| clause_revoked(owner, condition, &Default::default(), Arc::as_ptr(witness)))
        })
    }

    pub(crate) fn revoke_witness_support(
        &mut self,
        owner_revoked: &impl Fn(&Condition, &super::super::ExecutionWitness) -> bool,
        clause_revoked: &impl Fn(
            &Condition,
            &Condition,
            &super::super::ExecutionGuarantee,
            *const super::super::ExecutionWitness,
        ) -> bool,
    ) {
        self.witness_allocations.retain(|condition, owner| {
            self.witness_inputs
                .get(owner)
                .is_some_and(|witness| !clause_revoked(owner, condition, &Default::default(), Arc::as_ptr(witness)))
        });

        self.witness_inputs.retain(|owner, witness| {
            if owner_revoked(owner, witness) {
                return false;
            }

            let identity = Arc::as_ptr(witness);

            witness.retain_conditions(|condition, support| !clause_revoked(owner, condition, support, identity));

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        self.witness_allocations
            .retain(|_, owner| self.witness_inputs.contains_key(owner));
    }

    pub(crate) fn select_failure_rows<Report, Write>(
        &self,
        values: &bray_symbols::SemanticValueStore,
        cache: &super::super::ExecutionProofCache,
        rows: Option<
            &[bray_symbols::CapturedFailureOutcome<
                bray_symbols::ConstantTermId,
                Report,
                bray_symbols::DependencyStorageEffect,
                Write,
            >],
        >,
    ) -> Option<Arc<[ExecutionFailureRow]>> {
        let proof = cache.ordinary_proof(&self.assumptions);

        rows.map(|rows| {
            rows.iter()
                .enumerate()
                .filter_map(|(index, outcome)| {
                    let guard = outcome.guard.map(|guard| self.bind_term(values, guard, &Condition::unknown()));

                    guard
                        .as_ref()
                        .is_none_or(|condition| proof.can_assume(condition, true))
                        .then_some(ExecutionFailureRow { index, kind: outcome.kind, guard })
                })
                .collect()
        })
    }

    pub(crate) fn admits_failure(&self, row: usize) -> bool {
        Self::admits_failure_row(self.failure_rows.as_deref(), row)
    }

    pub(crate) fn admits_failure_row(rows: Option<&[ExecutionFailureRow]>, row: usize) -> bool {
        rows.is_none_or(|rows| rows.binary_search_by_key(&row, |candidate| candidate.index).is_ok())
    }

    pub(crate) fn failure_guard(&self, row: usize) -> Option<&Condition> {
        let rows = self.failure_rows.as_deref()?;

        let index = rows.binary_search_by_key(&row, |candidate| candidate.index).ok()?;

        rows[index].guard.as_ref()
    }

    pub(crate) fn try_map_failure_guards<E>(
        &self,
        mut map: impl FnMut(&Condition) -> Result<Condition, E>,
    ) -> Result<Option<Arc<[ExecutionFailureRow]>>, E> {
        let Some(rows) = &self.failure_rows else {
            return Ok(None);
        };

        let mut mapped = None;

        for (index, row) in rows.iter().enumerate() {
            let Some(guard) = &row.guard else {
                continue;
            };

            let updated = map(guard)?;

            if updated != *guard {
                mapped.get_or_insert_with(|| rows.to_vec())[index].guard = Some(updated);
            }
        }

        Ok(Some(mapped.map_or_else(|| Arc::clone(rows), Arc::from)))
    }

    pub(crate) fn bind_condition(&self, formal: &Condition, result: &Condition) -> Condition {
        formal.substitute(
            &|name| name.value_in(&self.arguments).unwrap_or_else(Condition::unknown),
            result,
        )
    }

    pub(crate) fn formal_condition(
        &self,
        values: &bray_symbols::SemanticValueStore,
        term: bray_symbols::ConstantTermId,
    ) -> Condition {
        self.formal_condition_in(values, term, self.positional_arguments().count())
    }

    /// Decodes a callee's condition over this many inputs, with the callee's path conditions renamed for this call.
    pub(crate) fn formal_condition_in(
        &self,
        values: &bray_symbols::SemanticValueStore,
        term: bray_symbols::ConstantTermId,
        input_count: usize,
    ) -> Condition {
        super::super::portable::execution_condition_from_call_term(values, term, input_count)
            .expect("checked condition decodes in the admitted call environment")
            .rename_join_paths(&|path| {
                let (first, count) = self.callee_paths?;

                (1..=count).contains(&path).then(|| first + (path - 1))
            })
    }

    pub(crate) fn bind_term(
        &self,
        values: &bray_symbols::SemanticValueStore,
        term: bray_symbols::ConstantTermId,
        result: &Condition,
    ) -> Condition {
        self.bind_condition(&self.formal_condition(values, term), result)
    }

    /// Resolves entry observations before binding current arguments or the result.
    pub(crate) fn capture_condition(&self, formal: &Condition) -> Condition {
        formal.capture_entry(
            &|name| name.value_in(&self.arguments).unwrap_or_else(Condition::unknown),
            &self.trusted_assumptions,
            &self.assumptions,
        )
    }

    pub(crate) fn select_output(&mut self, row: usize) {
        self.outputs = super::super::ExecutionOutputs([self.outputs.0[row].clone()].into());
    }

    pub(crate) fn conditions(&self) -> impl Iterator<Item = &Condition> {
        self.arguments
            .values()
            .chain(self.outputs.conditions())
            .chain(
                self.failure_rows
                    .iter()
                    .flat_map(|rows| rows.iter().filter_map(|row| row.guard.as_ref())),
            )
            .chain(self.witness_inputs.keys())
            .chain(self.witness_inputs.values().flat_map(|witness| {
                witness
                    .conditions
                    .iter()
                    .flat_map(|(condition, guarantee)| std::iter::once(condition).chain(guarantee.addresses.keys()))
            }))
            .chain(self.witness_allocations.keys())
            .chain(self.extracted_values.values())
            .chain(self.addresses.values().flat_map(|addresses| addresses.keys()))
            .chain(self.assumptions.iter().map(|(condition, _)| condition))
            .chain(self.trusted_assumptions.iter().map(|(condition, _)| condition))
    }

    /// Evaluated arguments in receiver-first formal order, excluding declaration aliases.
    pub(crate) fn positional_arguments(&self) -> impl Iterator<Item = (bray_symbols::SymbolOrdinal, &Condition)> {
        self.arguments.iter().filter_map(|(place, value)| match place.root {
            super::super::ValueOrigin::Argument(ordinal) if place.projections.is_empty() => Some((ordinal, value)),
            _ => None,
        })
    }

    /// The inline physical snapshot of the evaluated operand at this ordinal.
    pub(crate) fn argument_storage(
        &self,
        ordinal: bray_symbols::SymbolOrdinal,
    ) -> Option<&bray_bound_tree::StorageCapturedValue> {
        self.arguments
            .get(&super::super::ValueName::argument(ordinal))?
            .inline_captured_storage()
    }

    /// The checked outer borrow authority used to evaluate this argument.
    pub(crate) fn argument_borrow_kind(
        &self,
        ordinal: bray_symbols::SymbolOrdinal,
    ) -> Option<bray_symbols::BorrowKind> {
        self.input_borrow_kinds.get(&ordinal).copied()
    }

    /// Returns the evaluated input position named by a formal or positional place.
    pub(crate) fn input_ordinal(&self, name: &super::super::ValueName) -> Option<bray_symbols::SymbolOrdinal> {
        match name.root {
            super::super::ValueOrigin::Argument(ordinal) => Some(ordinal),
            _ => self.input_ordinals.get(name).copied(),
        }
    }

    /// Maps a formal input path to the current storage selected when that
    /// operand was admitted.
    pub(crate) fn actual_input_place(
        &self,
        storage: &bray_bound_tree::StoragePlan,
        formal: &super::super::ValueName,
    ) -> Option<super::super::ExecutionPlace> {
        let positional;

        let (formal_root, ordinal) = match formal.root {
            super::super::ValueOrigin::Argument(ordinal) => {
                positional = super::super::ValueName::argument(ordinal);

                (&positional, ordinal)
            }
            _ => self
                .input_ordinals
                .iter()
                .filter(|(root, _)| root.contains(formal))
                .max_by_key(|(root, _)| root.projections.len())
                .map(|(root, ordinal)| (root, *ordinal))?,
        };

        let path = self
            .argument_storage(ordinal)
            .and_then(bray_bound_tree::StorageCapturedValue::known_address)
            .and_then(bray_bound_tree::StorageTarget::value_observation_path)?;

        let actual = super::super::ExecutionPlace::storage_path(storage, &path)?;

        Some(
            formal.projections[formal_root.projections.len()..]
                .iter()
                .copied()
                .fold(actual, super::super::ExecutionPlace::component),
        )
    }

    pub(crate) fn retain_argument_borrow_kind(
        &mut self,
        ordinal: bray_symbols::SymbolOrdinal,
        kind: bray_symbols::BorrowKind,
    ) {
        if let Some(previous) = self.input_borrow_kinds.insert(ordinal, kind) {
            assert_eq!(previous, kind, "one checked input retains its planned borrow authority");
        }
    }

    /// Complete escape bounds from the evaluated operands, including their actual descriptors.
    pub(crate) fn argument_regions(&self, count: usize) -> Option<ArgumentRegions> {
        let mut arguments = self.positional_arguments();
        let mut raw = Vec::new();
        let mut borrowed = Vec::new();

        for index in 0..count {
            let (ordinal, argument) = arguments.next()?;

            if ordinal.to_index() != Some(index) {
                return None;
            }

            let (argument_raw, argument_borrowed) = argument.captured_input_regions()?;

            raw.extend(argument_raw);
            borrowed.extend(argument_borrowed);
        }

        arguments.next().is_none().then(|| {
            (
                bray_base::sorted_unique_shared_slice(raw),
                bray_base::sorted_unique_shared_slice(borrowed),
            )
        })
    }

    /// Actual values moved into the receiver-first noncopying input slots.
    pub(crate) fn owned_arguments(&self) -> impl Iterator<Item = super::super::ExecutionCondition> + '_ {
        self.owned_inputs
            .iter()
            .filter_map(|ordinal| super::super::ValueName::argument(*ordinal).value_in(&self.arguments))
    }

    /// Values whose existing evidence is admitted independently of result publication.
    pub(crate) fn witness_sources(&self) -> impl Iterator<Item = super::super::ExecutionCondition> + '_ {
        self.owned_arguments().chain(self.extracted_values.values().cloned())
    }

    /// Ends admitted proof that no surviving value or result retains.
    pub(crate) fn retiring_witness_values(&self) -> impl Iterator<Item = super::super::ExecutionCondition> + '_ {
        self.witness_sources().chain(self.witness_inputs.keys().cloned())
    }

    /// Reads the logical facts of the admitted invocation without physical capture metadata.
    pub(crate) fn proof_facts(
        facts: &std::collections::BTreeSet<(super::super::ExecutionCondition, bool)>,
    ) -> impl Iterator<Item = (super::super::ExecutionCondition, bool)> + '_ {
        facts
            .iter()
            .map(|(condition, holds)| (condition.without_captured_storage(), *holds))
    }

    /// Captures only constant argument values, with no trusted authority or runtime execution lane.
    pub fn from_constants(
        values: &bray_symbols::SemanticValueStore,
        arguments: &[bray_symbols::ConstantValueId],
    ) -> Self {
        Self {
            arguments: arguments
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    (
                        super::super::ValueName::argument(bray_symbols::SymbolOrdinal::new(
                            u32::try_from(index).expect("constant call argument index fits its signature"),
                        )),
                        super::super::ExecutionCondition::from_constant(values, *value),
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Retains the implementation choices selected for this invocation.
    pub fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = bray_symbols::ImplementationInstanceId>,
    ) -> Self {
        self.implementation_witnesses = witnesses.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Returns the selected invocation's implementation choices.
    pub fn implementation_witnesses(&self) -> &[bray_symbols::ImplementationInstanceId] {
        &self.implementation_witnesses
    }

    /// Instantiates call identities in captured values without changing the reusable entry snapshot.
    pub(crate) fn try_map_conditions<E>(
        &self,
        mut map: impl FnMut(&super::super::ExecutionCondition) -> Result<super::super::ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let mut mapped = Self {
            failure_rows: self.try_map_failure_guards(&mut map)?,
            implementation_witnesses: Arc::clone(&self.implementation_witnesses),
            owned_inputs: Arc::clone(&self.owned_inputs),
            input_borrow_kinds: self.input_borrow_kinds.clone(),
            input_ordinals: self.input_ordinals.clone(),
            borrow_owners: self.borrow_owners.clone(),
            anonymous_target: self.anonymous_target.clone(),
            trusted_boundary: self.trusted_boundary,
            pending_execution: self.pending_execution,
            storage_unchanged: self.storage_unchanged,
            memory_access: self.memory_access,
            ..Self::default()
        };

        mapped.arguments = super::super::call_proof::map_arguments(&self.arguments, &mut map)?;

        mapped.outputs = self.outputs.try_map(&mut map)?;

        mapped.witness_inputs = self
            .witness_inputs
            .iter()
            .map(|(owner, witness)| Ok((map(owner)?, witness.try_map_conditions(&mut map)?)))
            .collect::<Result<_, E>>()?;

        mapped.witness_allocations = self
            .witness_allocations
            .iter()
            .map(|(condition, owner)| Ok((map(condition)?, map(owner)?)))
            .collect::<Result<_, E>>()?;

        mapped.extracted_values = self
            .extracted_values
            .iter()
            .map(|(term, value)| Ok((*term, map(value)?)))
            .collect::<Result<_, E>>()?;

        // Proof queries retain the physical dependencies of each independently mapped address.
        for (place, addresses) in &self.addresses {
            let mapped_addresses = mapped.addresses.entry(place.clone()).or_default();

            for (address, owners) in addresses {
                mapped_addresses
                    .entry(map(address)?)
                    .or_default()
                    .extend(owners.iter().cloned());
            }
        }

        mapped.assumptions = self.assumptions.try_map(&mut map)?;

        mapped.trusted_assumptions = self.trusted_assumptions.try_map(&mut map)?;

        Ok(mapped)
    }

    /// Exact local callable body established by the entry value flow, if known.
    pub fn anonymous_target(&self) -> Option<&bray_bound_tree::BoundUnitKey> {
        self.anonymous_target.as_ref()
    }
    /// Borrows the inputs that obligation selection reads.
    pub fn proof_inputs(&self) -> super::super::ExecutionCallProof<'_> {
        super::super::ExecutionCallProof::new(self, None)
    }

    pub(crate) fn proof_inputs_with_cache<'a>(
        &'a self,
        cache: &'a super::super::ExecutionProofCache,
    ) -> super::super::ExecutionCallProof<'a> {
        super::super::ExecutionCallProof::new(self, Some(cache))
    }

    /// Proves every entry condition, retaining the first condition and its actual arguments on failure.
    pub fn prove_requirements<'a>(
        &self,
        conditions: impl IntoIterator<Item = &'a super::super::ExecutionCondition>,
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_requirements(conditions)
    }

    pub(crate) fn prove_requirements_with_cache<'a>(
        &self,
        cache: &super::super::ExecutionProofCache,
        conditions: impl IntoIterator<Item = &'a super::super::ExecutionCondition>,
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs_with_cache(cache).prove_requirements(conditions)
    }

    /// Proves every trusted obligation from the captured live evidence.
    pub fn prove_trusted_requirements(
        &self,
        conditions: &[super::super::ExecutionCondition],
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_trusted_requirements(conditions)
    }

    /// Checks a declaration's own inputs against captured receiver-first arguments.
    pub fn prove_trusted_with_inputs(
        &self,
        conditions: &[super::super::ExecutionCondition],
        inputs: &[bray_bound_tree::BoundReferenceTarget],
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_trusted_with_inputs(conditions, inputs)
    }
}

#[cfg(test)]
mod tests {
    use crate::{ExecutionCondition, ValueName};

    use super::super::ExecutionCallEvidence;

    #[test]
    fn borrowed_boolean_requirements_read_current_contents_without_creating_authority() {
        let argument = ValueName::argument(bray_symbols::SymbolOrdinal::new(0));
        let owner = ValueName::argument(bray_symbols::SymbolOrdinal::new(1));

        let field = bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        let required = ExecutionCondition::new(crate::ExecutionConditionKind::Input(argument.clone().component(field)));

        let contents = ExecutionCondition::new(crate::ExecutionConditionKind::Input(owner.clone().component(field)));

        let mut entry = ExecutionCallEvidence::default();
        let cache = crate::execution_guarantees::ExecutionProofCache::default();

        entry.arguments.insert(
            argument.clone(),
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(owner)).borrowed(),
        );

        entry.assumptions.insert((contents.clone(), true));

        assert!(entry.prove_requirements([&required]).is_ok());

        assert!(entry.prove_requirements_with_cache(&cache, [&required]).is_ok());

        assert!(
            entry
                .prove_requirements([&ExecutionCondition::new(
                    crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(required.clone()))
                )])
                .is_err()
        );

        entry.assumptions.clear();

        assert!(entry.prove_requirements([&required]).is_err());

        assert!(entry.prove_requirements_with_cache(&cache, [&required]).is_err());

        entry.assumptions.insert((contents, false));

        assert!(entry.prove_requirements([&required]).is_err());

        assert!(entry.prove_requirements_with_cache(&cache, [&required]).is_err());

        entry.arguments.insert(
            argument,
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(2))).borrowed(),
        );

        assert!(entry.prove_requirements([&required]).is_err());

        assert!(entry.prove_requirements_with_cache(&cache, [&required]).is_err());
    }

    #[test]
    fn failed_entry_proofs_retain_the_requirement_and_actual_value() {
        let input = ValueName::argument(bray_symbols::SymbolOrdinal::new(0));
        let required = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.clone()));

        for actual in [
            ExecutionCondition::boolean(false),
            ExecutionCondition::unknown(),
        ] {
            let mut entry = ExecutionCallEvidence::default();

            entry.arguments.insert(input.clone(), actual.clone());

            let failure = entry
                .prove_requirements([&required])
                .expect_err("unproven input cannot supply authority");

            assert_eq!(failure.required(), &required);
            assert_eq!(failure.actual(), &actual);
        }

        let mut entry = ExecutionCallEvidence::default();

        entry.arguments.insert(input, ExecutionCondition::boolean(true));

        assert!(entry.prove_requirements([&required]).is_ok());
    }

    #[test]
    fn retiring_join_paths_forgets_only_facts_that_name_a_later_path() {
        use bray_bound_tree::BoundOperator;

        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let path = |number| ExecutionCondition::new(crate::ExecutionConditionKind::JoinPath(number));

        let clause =
            |number| ExecutionCondition::operation(BoundOperator::LogicalOr, vec![path(number), input.clone()]);

        let mut entry = std::sync::Arc::new(ExecutionCallEvidence {
            assumptions: [(input.clone(), true), (clause(1), true), (clause(2), true)].into(),
            trusted_assumptions: [(clause(2), true)].into(),
            ..Default::default()
        });

        let unchanged = std::sync::Arc::clone(&entry);

        entry.retire_join_paths(2);

        assert!(std::sync::Arc::ptr_eq(&entry, &unchanged));

        entry.retire_join_paths(1);

        assert_eq!(&*entry.assumptions, &[(input.clone(), true), (clause(1), true)].into());

        assert!(entry.trusted_assumptions.is_empty());

        // The retired names may be reused, so the callee's path conditions lose theirs.
        let mut entry = std::sync::Arc::new(ExecutionCallEvidence { callee_paths: Some((2, 2)), ..Default::default() });

        entry.retire_join_paths(3);

        assert_eq!(entry.callee_paths, Some((2, 2)));

        entry.retire_join_paths(2);

        assert_eq!(entry.callee_paths, None);
    }

    #[test]
    fn calls_give_callee_path_conditions_names_of_their_own() {
        use bray_bound_tree::BoundOperator;
        use bray_symbols::{ConstantBinaryOperation, ConstantTermData};

        let values = crate::test_support::semantic_values();

        let callee_path = |number| {
            values
                .intern_constant_term(ConstantTermData::PathCondition(number))
                .expect("a path condition interns")
        };

        let term = values
            .intern_constant_term(ConstantTermData::Binary {
                operation: ConstantBinaryOperation::LogicalOr,
                left: callee_path(1),
                right: callee_path(2),
            })
            .expect("a disjunction interns");

        let path = |number| ExecutionCondition::new(crate::ExecutionConditionKind::JoinPath(number));
        let either = |left, right| ExecutionCondition::operation(BoundOperator::LogicalOr, vec![left, right]);

        let mut entry = ExecutionCallEvidence { callee_paths: Some((5, 2)), ..Default::default() };

        assert_eq!(entry.formal_condition(values, term), either(path(5), path(6)));

        entry.callee_paths = Some((5, 1));

        assert_eq!(
            entry.formal_condition(values, term),
            either(path(5), ExecutionCondition::unknown())
        );

        entry.callee_paths = None;

        assert_eq!(entry.formal_condition(values, term).last_join_path(), 0);

        assert_eq!(
            crate::execution_condition_from_type_term(values, term, 0)
                .expect("the disjunction decodes")
                .last_join_path(),
            0
        );
    }
}
