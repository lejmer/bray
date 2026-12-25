use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use bray_bound_tree::BoundOperator;
use bray_ir::{MirAsyncOperation, MirBlockId, MirOperation, MirOperationId, MirOperationKind};
use bray_symbols::{
    ConstantBinaryOperation, ConstantTermData, ConstantTermId, PredicateDomain, SemanticValueStore,
    SemanticValueStoreError, TypeId,
};

use super::guards::guarded;
use super::model::{Carrier, Claim, Evidence, EvidenceId, Goal, HeldValues, OwnedMemory, TrustedConditions};
use crate::execution_guarantees::parts::part_within;
use crate::execution_guarantees::{
    Dependence, Facts, OwnerInputs, Reach, TrustedArguments, decode_trusted, only_type_argument,
};
use crate::flow::accesses::source;
use crate::flow::dataflow::BodyLocation;
use crate::flow::dense::DenseIndex;
use crate::flow::known::changes::{MemoryChange, MemoryChangeKind};
use crate::flow::known::find::{BodyPremises, KnownFacts};
use crate::flow::known::inputs::BodyInput;
use crate::flow::known::memory::{MemoryOrigins, given_memory};
use crate::flow::known::merges::replace;
use crate::flow::known::operations::{ContractCall, StartedCall, is_trusted};
use crate::flow::known::origins::{Extent, Origin, Origins};
use crate::flow::known::owners::CallInputs;
use crate::flow::known::pointed::PointedMemory;
use crate::flow::terms::{BodyTerms, TermsAt};
use crate::flow::unproven::UnprovenRequirement;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A part of a condition, and whose values its trusted predicates speak of besides those that it names itself.
pub(super) type ConditionPart = (ExecutionCondition, Vec<ExecutionCondition>);

impl<'find, 'body> TrustedConditions<'find, 'body> {
    pub(super) fn find(
        premises: &'find BodyPremises<'body>,
        known: &'find KnownFacts,
        owners: &BodyTerms<'_>,
    ) -> Result<Self, SemanticValueStoreError> {
        let (mut conditions, owned) = Self::collect(premises, known, owners)?;

        // Only a pointer to a variable of the body can tell that the variable lost its value.
        let addressed = conditions.origins.addressed();

        for step in conditions.steps.values_mut() {
            step.changes.retain_mut(|change| {
                change
                    .changed
                    .retain(|origin| !matches!(origin, Origin::Storage(_)) || addressed.contains(origin));

                change.affects_memory()
            });
        }

        conditions.add_scope_ends(&addressed);
        conditions.find_held(owners);

        if conditions.evidence.iter().any(|evidence| evidence.condition.names_owner()) {
            conditions.known = Cow::Owned(premises.with_owners(known, &owned, &conditions.edges)?);
        }

        Ok(conditions)
    }

    /// Collects the evidence and the goals of the body, with the inputs of its calls by owner. Whoever asks where the
    /// evidence holds needs `find`.
    pub(super) fn collect(
        premises: &'find BodyPremises<'body>,
        known: &'find KnownFacts,
        owners: &BodyTerms<'_>,
    ) -> Result<(Self, HashMap<MirOperationId, CallInputs>), SemanticValueStoreError> {
        let mut conditions = Self {
            premises,
            known: Cow::Borrowed(known),
            origins: MemoryOrigins::find(premises),
            owned: HashMap::new(),
            evidence: Vec::new(),
            entry: Vec::new(),
            steps: HashMap::new(),
            ended_after: HashMap::new(),
            ended_at_start: HashMap::new(),
            ended_at_end: HashMap::new(),
            required: HashMap::new(),
            goals: Vec::new(),
            assumed: Vec::new(),
            assumptions: Vec::new(),
            checked: HashMap::new(),
            vouched: HashMap::new(),
            guards: Vec::new(),
            requirements: Vec::new(),
            edges: HashMap::new(),
            held: HeldValues::default(),
            frames: HashMap::new(),
            untaken: HashSet::new(),
        };

        conditions.add_entry(owners)?;
        conditions.add_input_requirements(owners)?;
        conditions.add_statics(owners)?;
        conditions.add_edges(owners);

        let owned = premises.owners_of_calls(owners, |id, operation| premises.has_trusted_part(id, operation));

        for block in premises.facts.order() {
            let mut started = None;
            let mut result = Ok(());

            premises.terms.visit_block(*block, |location, terms| {
                if result.is_ok() {
                    result = conditions.visit(*block, location, terms, &owned, &mut started);
                }
            });

            result?;
        }

        Ok((conditions, owned))
    }

    /// Adds where variables that some pointer leads to go out of scope.
    fn add_scope_ends(&mut self, addressed: &Origins) {
        let premises = self.premises;

        for block in premises.facts.order() {
            let operations = premises.block(*block).operations();

            for end in premises.unit.scope_ends(*block) {
                let variables = end
                    .storages()
                    .iter()
                    .map(|storage| Origin::Storage(premises.facts.move_paths().root(*storage)));

                let variables = variables.filter(|variable| addressed.contains(variable));

                let ended = match end.position() {
                    position if position == operations.len() => self.ended_at_end.entry(*block).or_default(),
                    0 => self.ended_at_start.entry(*block).or_default(),
                    position => self.ended_after.entry(operations[position - 1]).or_default(),
                };

                ended.extend(variables);
            }
        }
    }

    /// Adds what the body's own declaration requires.
    fn add_entry(&mut self, owners: &BodyTerms<'_>) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        if !premises.clauses.say_something() {
            return Ok(());
        }

        let owners = BodyInput::of(premises.unit, owners, &premises.clauses);

        for clause in premises.entry_clauses() {
            let (current, entry) = premises.clause_inputs(&clause, &premises.inputs);

            let (owner, owner_entry) = premises.clause_inputs(&clause, &owners);

            let parts =
                self.parts_of(clause.condition, (&current, entry.as_deref()), (&owner, owner_entry.as_deref()))?;

            let found = parts.into_iter().filter_map(|part| self.add_evidence(part)).collect::<Vec<_>>();

            self.entry.extend(found);
        }

        Ok(())
    }

    /// Adds what the initializers of the body's statics establish about them.
    fn add_statics(&mut self, owners: &BodyTerms<'_>) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        for (storage, facts) in premises.callees.statics() {
            if facts.evidence().is_empty() {
                continue;
            }

            let read = premises.static_operand(*storage);
            let held = [premises.terms.operand_at_entry(&read)];
            let owner = [owners.operand_at_entry(&read)];

            for condition in facts.evidence() {
                for part in self.parts_of(*condition, (&held, None), (&owner, None))? {
                    // Other code has run since and may have changed the memory that a static leads to.
                    let found = self.add_evidence(part).filter(|id| self.evidence[id.index()].claims.is_empty());

                    self.entry.extend(found);
                }
            }
        }

        Ok(())
    }

    /// Adds what the names that paths meet with stand for, both by what the values contain and by their owner.
    fn add_edges(&mut self, owners: &BodyTerms<'_>) {
        for block in self.premises.facts.order() {
            let Some(contents) = self.origins.merge(*block) else {
                continue;
            };

            let owned = self
                .premises
                .owner_edges(owners, *block)
                .expect("every edge into the block comes with what the names stand for");

            let edges = contents
                .iter()
                .zip(owned)
                .map(|((from, contents), (_, owned))| (*from, contents.iter().cloned().chain(owned).collect()));

            self.edges.insert(*block, edges.collect());
        }
    }

    fn visit(
        &mut self,
        block: MirBlockId,
        location: BodyLocation,
        terms: &TermsAt<'_>,
        owned: &HashMap<MirOperationId, CallInputs>,
        started: &mut Option<StartedCall>,
    ) -> Result<(), SemanticValueStoreError> {
        if let Some(call) = started.take() {
            self.complete_call(&call, terms, &owned[&call.operation])?;
        }

        let BodyLocation::Operation(id) = location else {
            self.add_changes(location);

            return Ok(());
        };

        let operation = self.premises.operation(id);

        if self.premises.has_trusted_part(id, operation) {
            let call_started = StartedCall::new(id, operation, terms);

            if let Some(call) = ContractCall::of(operation) {
                self.start_call(id, &call, &call_started, &owned[&id])?;

                if !call.completes {
                    self.frames.insert(id, call_started.clone());
                }
            }

            *started = Some(call_started);
        } else if let MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion { .. }) = operation.kind() {
            *started = self.premises.awaited_call(&self.frames, block, id);
        }

        self.add_changes(location);

        Ok(())
    }

    /// Adds what a location does to raw memory.
    fn add_changes(&mut self, location: BodyLocation) {
        let mut changes = self.origins.changes.remove(&location).unwrap_or_default();

        for change in &mut changes {
            if let Some(reached) = &change.reached {
                change.pointed = self.pointed_memory(&reached.pointer);
            }
        }

        if !changes.is_empty() {
            self.steps.entry(location).or_default().changes.extend(changes);
        }
    }

    /// Adds what a call requires.
    fn start_call(
        &mut self,
        id: MirOperationId,
        call: &ContractCall<'_>,
        started: &StartedCall,
        owned: &CallInputs,
    ) -> Result<(), SemanticValueStoreError> {
        let before = started.before();

        for predicate in call.behaviors.invocation().predicate_requirements() {
            if !is_trusted(predicate) {
                continue;
            }

            let parts = match predicate.condition() {
                Some(condition) => self.parts_of(condition, (&before, None), (&owned.before, None))?,
                None => vec![(ExecutionCondition::unknown(), Vec::new())],
            };

            let required = parts.iter().map(|(condition, _)| condition.clone()).collect();
            let evidence = parts.into_iter().filter_map(|part| self.add_evidence(part)).collect::<Vec<_>>();

            // Code that asks to own memory may end it.
            let ends = evidence
                .iter()
                .flat_map(|id| {
                    let Evidence { condition, claims, .. } = &self.evidence[id.index()];

                    claims.iter().map(move |claim| (condition, claim))
                })
                .filter(|(_, claim)| claim.is_ownership)
                .map(|(condition, claim)| MemoryChange {
                    kind: MemoryChangeKind::End,
                    changed: claim.memory.clone(),
                    shared: Origins::new(),
                    reached: None,
                    is_lent: false,
                    pointed: match self.owned_pointers(condition).as_slice() {
                        [pointer] => self.pointed_memory(pointer),
                        _ => PointedMemory::default(),
                    },
                })
                .collect::<Vec<_>>();

            self.steps.entry(BodyLocation::Operation(id)).or_default().changes.extend(ends);
            self.required.entry(id).or_default().push(self.goals.len());

            let location = BodyLocation::Operation(id);

            self.goals.push(Goal {
                location,
                required,
                evidence,
                value: None,
                assumed: None,
            });

            self.requirements.push(UnprovenRequirement {
                operation: id,
                source: source(self.premises.unit, location),
                callable: call.callable(),
                cleanup: call.is_cleanup(),
                memory: call.is_memory(),
                domain: PredicateDomain::Trusted,
                condition: predicate.condition(),
                missing: None,
                evidence_ends: Vec::new(),
            });
        }

        Ok(())
    }

    /// Adds what a call promises once it has completed, or what an omitted argument or field gets with its default.
    fn complete_call(
        &mut self,
        call: &StartedCall,
        terms: &TermsAt<'_>,
        owned: &CallInputs,
    ) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        let promised = match ContractCall::of(premises.operation(call.operation)) {
            Some(contract) if !contract.completes && call.completion() == call.operation => return Ok(()),
            Some(contract) => {
                let guarantees = contract.behaviors.body().predicate_guarantees().iter();

                guarantees
                    .filter(|predicate| is_trusted(predicate))
                    .filter_map(|predicate| predicate.condition())
                    .collect()
            }
            None => {
                let default = premises.callees.default_value(call.operation);

                default.map_or_else(Vec::new, |facts| facts.evidence().to_vec())
            }
        };

        let before = call.before();
        let after = call.after(premises, terms);
        let completed = call.completed_when(premises, terms);

        let mut parts = Vec::new();

        for part in promised
            .into_iter()
            .flat_map(|condition| conjuncts(premises.constants, condition))
        {
            // What a task promises under a guard isn't followed through the task.
            let is_guarded = if completed.is_some() {
                guarded(premises.constants, part).is_some()
            } else {
                self.add_guarded(call.operation, part, (&after, &before), owned)?
            };

            if !is_guarded {
                parts.extend(self.parts_of(part, (&after, Some(&before)), (&owned.after, Some(&owned.before)))?);
            }
        }

        // A task that the body observes promises what its call does where its run result says that the call completed.
        if let Some(completed) = completed {
            let unless = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![completed]);

            let found = parts
                .into_iter()
                .filter_map(|(part, others)| {
                    let condition = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![unless.clone(), part]);

                    self.add_evidence((condition, others))
                })
                .collect::<Vec<_>>();

            self.steps
                .entry(BodyLocation::Operation(call.completion()))
                .or_default()
                .completed
                .extend(found);

            return Ok(());
        }

        // A call gives its result, and each input that it changes, as values that satisfy what their types require.
        let mut required = Vec::new();
        let mut owned_result = Vec::new();

        if ContractCall::of(premises.operation(call.operation)).is_some() {
            for (index, (value, owner)) in after.iter().zip(&owned.after).enumerate() {
                let is_result = index + 1 == after.len();

                let Some(ty) = premises.groups.types().type_of(value) else {
                    continue;
                };

                let unborrowed = premises.constants.unborrowed_type(ty);

                if is_result && unborrowed == ty {
                    owned_result = self.value_requirements(ty, value, owner)?;
                } else if is_result || before.get(index) != Some(value) {
                    required.extend(self.value_requirements(unborrowed, value, owner)?);
                }
            }
        }

        // The body owns the memory that the call says it owns, and the memory that the type of a result that it owns
        // says the result owns.
        if let Some(origin) = given_memory(premises.terms, call.operation, premises.operation(call.operation)) {
            for (condition, _) in parts.iter().chain(owned_result.iter().map(|(part, _)| part)) {
                self.add_owned(condition, condition, origin);
            }
        }

        required.extend(owned_result);

        // Only the result of a call is a witness of what the call promises. What the promise says of a number that the
        // call reads from its inputs, it says of every copy of the number, so no value carries it.
        if let Some(result) = owned.after.last() {
            for (_, others) in &mut parts {
                others.retain(|other| {
                    !premises.groups.types().replaces_equal(other) || part_within(result, other).is_some()
                });
            }
        }

        parts.extend(self.tested_conditions(premises.operation(call.operation), &after, owned)?);

        let mut found = parts.into_iter().filter_map(|part| self.add_evidence(part)).collect::<Vec<_>>();

        found.extend(self.add_required_evidence(required));

        self.steps
            .entry(BodyLocation::Operation(call.completion()))
            .or_default()
            .completed
            .extend(found);

        Ok(())
    }

    /// Adds the pointers that a part of a promise says the body owns, when the call gave them to the body.
    fn add_owned(&mut self, promise: &ExecutionCondition, part: &ExecutionCondition, origin: Origin) {
        let ExecutionConditionKind::Trusted(claimed) = part.kind() else {
            part.children().for_each(|child| self.add_owned(promise, child, origin));

            return;
        };

        let is_ownership = match claimed.kind() {
            ExecutionConditionKind::Predicate(predicate, _) => {
                let known = self.premises.groups.types().memory_predicate(predicate.definition());

                known.is_some_and(|known| known.is_ownership)
            }
            _ => false,
        };

        if !is_ownership {
            return;
        }

        for pointer in claimed.children() {
            if self.origins.of_term(pointer).contains(&origin) {
                let unless = without_trusted(promise);

                self.owned.insert(pointer.clone(), OwnedMemory { origin, unless });
            }
        }
    }

    /// Returns the conditions that a condition of a contract is made of, without those about storage, which no trusted
    /// evidence establishes. The inputs come with what they were when the call started, when that is known apart.
    pub(super) fn parts_of(
        &self,
        condition: ConstantTermId,
        (current, entry): (&[ExecutionCondition], Option<&[ExecutionCondition]>),
        (owner, owner_entry): (&[ExecutionCondition], Option<&[ExecutionCondition]>),
    ) -> Result<Vec<ConditionPart>, SemanticValueStoreError> {
        let constants = self.premises.constants;

        self.premises
            .evident_parts(condition)
            .map(|part| {
                let others = RefCell::new(Vec::new());

                let owners = OwnerInputs {
                    current: owner,
                    entry: owner_entry,
                    trusted: Some(TrustedArguments {
                        owned_arguments: &self.premises.trusted.owned_arguments,
                        others: &others,
                    }),
                };

                let condition = decode_trusted(constants, part, current, entry, owners)?;

                Ok((condition, others.into_inner()))
            })
            .collect()
    }

    pub(super) fn add_evidence(&mut self, (condition, others): ConditionPart) -> Option<EvidenceId> {
        let mut carriers = Vec::new();

        for argument in others {
            self.add_carriers(&argument, &mut carriers);
        }

        self.add_evidence_with(condition, carriers)
    }

    /// Adds a trusted condition that holds while the body has these carriers.
    pub(super) fn add_evidence_with(
        &mut self,
        condition: ExecutionCondition,
        carriers: Vec<Carrier>,
    ) -> Option<EvidenceId> {
        if !condition.contains_trusted() || condition.contains_unknown() {
            return None;
        }

        let id = EvidenceId::from_index(self.evidence.len());
        let mut claims = Vec::new();

        self.add_claims(&condition, &condition, &mut claims);

        let apart = condition.conjuncts().filter_map(|part| self.apart(part)).collect();

        self.evidence
            .push(Evidence { condition, claims, carriers, by_type: None, apart });

        Some(id)
    }

    /// Adds what a part of evidence says about raw memory.
    pub(super) fn add_claims(&self, evidence: &ExecutionCondition, part: &ExecutionCondition, into: &mut Vec<Claim>) {
        let ExecutionConditionKind::Trusted(claimed) = part.kind() else {
            part.children().for_each(|child| self.add_claims(evidence, child, into));

            return;
        };

        let types = self.premises.groups.types();

        // A predicate of the program may observe anything that its arguments lead to.
        let known = match claimed.kind() {
            ExecutionConditionKind::Predicate(predicate, _) => types.memory_predicate(predicate.definition()),
            _ => None,
        };

        let value = match claimed.kind() {
            ExecutionConditionKind::Predicate(predicate, _) if known.is_some() => {
                only_type_argument(self.premises.constants, predicate.substitution())
            }
            _ => None,
        };

        let arguments = claimed.children().collect::<Vec<_>>();

        let extent = match (known.map(|known| known.reach), arguments.as_slice()) {
            (Some(Reach::One { .. }), [pointer, ..]) => Some(Extent { pointer: (*pointer).clone(), count: None }),
            (Some(Reach::Counted), [pointer, count, ..]) => Some(Extent {
                pointer: (*pointer).clone(),
                count: Some((*count).clone()),
            }),
            _ => None,
        };

        let mut claim = Claim {
            dependence: known.map_or(Dependence::Contents, |known| known.dependence),
            memory: Origins::new(),
            value,
            is_storage: value.is_some_and(|value| self.premises.trusted.storage.contains(&value)),
            is_ownership: known.is_some_and(|known| known.is_ownership),
            owner: None,
            extent,
        };

        let unless = without_trusted(evidence);

        for argument in arguments {
            let ty = types.type_of(argument);

            if ty.is_some_and(|ty| self.origins.shares_changes(argument, ty)) {
                claim.memory.insert(Origin::Outside);
            }

            if ty.is_some_and(|ty| !self.origins.leads_to_memory(ty)) {
                continue;
            }

            match self.owned_memory(argument, &unless) {
                Some(origin) => {
                    claim.memory.insert(origin);
                }
                None => claim.memory.extend(self.origins.of_term(argument)),
            }
        }

        if claim.dependence != Dependence::Nothing && !claim.memory.is_empty() {
            into.push(claim);
        }
    }

    /// Returns the two ranges of values that a part of evidence says share no value.
    fn apart(&self, part: &ExecutionCondition) -> Option<[Extent; 2]> {
        let ExecutionConditionKind::Trusted(claimed) = part.kind() else {
            return None;
        };

        let ExecutionConditionKind::Predicate(predicate, arguments) = claimed.kind() else {
            return None;
        };

        let known = self.premises.groups.types().memory_predicate(predicate.definition())?;

        let [left, left_count, right, right_count] = arguments.as_ref() else {
            return None;
        };

        let extent = |pointer: &ExecutionCondition, count: &ExecutionCondition| Extent {
            pointer: pointer.clone(),
            count: Some(count.clone()),
        };

        (known.reach == Reach::Apart).then(|| [extent(left, left_count), extent(right, right_count)])
    }

    /// Returns the memory that the body owns at a pointer, where a claim that holds unless `unless` holds names it. The
    /// pointer may name calls to `const` functions that lead to a pointer that the body owns.
    fn owned_memory(&self, pointer: &ExecutionCondition, unless: &ExecutionCondition) -> Option<Origin> {
        let applies =
            |owned: &OwnedMemory| owned.unless == ExecutionCondition::boolean(false) || owned.unless == *unless;

        if let Some(owned) = self.owned.get(pointer) {
            return applies(owned).then_some(owned.origin);
        }

        if self.premises.implied_by(pointer).is_empty() {
            return None;
        }

        // Where several owned pointers equal this one, the least origin keeps the result the same on every run.
        self.owned
            .iter()
            .filter(|(_, owned)| applies(owned))
            .filter_map(|(owner, owned)| {
                let mut facts = Facts::new([&(unless.clone(), false)]);
                let same = ExecutionCondition::operation(BoundOperator::Equal, vec![pointer.clone(), owner.clone()]);

                self.premises.prove(&mut facts, &same).then_some(owned.origin)
            })
            .min()
    }
}

impl BodyPremises<'_> {
    /// Whether an operation is a call that requires, promises or evaluates a trusted condition, or gives a default value
    /// that one holds for.
    fn has_trusted_part(&self, id: MirOperationId, operation: &MirOperation) -> bool {
        let Some(call) = ContractCall::of(operation) else {
            return self.callees.default_value(id).is_some_and(|facts| !facts.evidence().is_empty());
        };

        let requires = call.behaviors.invocation().predicate_requirements().iter().any(is_trusted);

        let is_required = |ty: TypeId| !self.required_parts(self.constants.unborrowed_type(ty)).is_empty();

        let gives_required = operation
            .result()
            .map(|result| self.unit.value(result).expect("a result belongs to its body").ty())
            .into_iter()
            .chain(
                call.arguments()
                    .into_iter()
                    .flatten()
                    .filter_map(|argument| self.unit.operand_type(argument)),
            )
            .any(is_required);

        // The call of an async callable promises where the body awaits its frame.
        let promises =
            call.behaviors.body().predicate_guarantees().iter().any(is_trusted) || (call.completes && gives_required);

        let evaluates = self.tested_predicate(operation).is_some();

        requires || promises || evaluates
    }
}

/// Returns a condition with each trusted part taken as false.
pub(super) fn without_trusted(condition: &ExecutionCondition) -> ExecutionCondition {
    with_trusted(condition, false)
}

/// Returns a condition with each trusted part taken as `value`.
pub(super) fn with_trusted(condition: &ExecutionCondition, value: bool) -> ExecutionCondition {
    replace(condition, &|part| match part.kind() {
        ExecutionConditionKind::Trusted(_) => Some(ExecutionCondition::boolean(value)),
        _ => None,
    })
}

impl BodyPremises<'_> {
    /// Returns the parts of a trusted condition that trusted evidence establishes.
    pub(super) fn evident_parts(&self, condition: ConstantTermId) -> impl Iterator<Item = ConstantTermId> {
        let parts = conjuncts(self.constants, condition);

        parts.into_iter().filter(|part| !self.names_storage(*part))
    }
}

/// Returns the conditions that all have to hold for a condition to hold.
pub(in crate::flow::known) fn conjuncts(values: &SemanticValueStore, condition: ConstantTermId) -> Vec<ConstantTermId> {
    match values.constant_term_data(condition) {
        ConstantTermData::Binary {
            operation: ConstantBinaryOperation::LogicalAnd,
            left,
            right,
        } => {
            let mut parts = conjuncts(values, *left);

            parts.extend(conjuncts(values, *right));

            parts
        }
        _ => vec![condition],
    }
}
