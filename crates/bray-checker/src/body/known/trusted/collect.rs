use std::collections::{BTreeSet, HashMap};

use bray_bound_tree::BoundOperator;
use bray_ir::MirOperationId;
use bray_symbols::{PredicateDomain, SemanticValueStoreError};

use super::model::{Claim, Definition, Evidence, EvidenceFlow, EvidenceId, Goal};
use crate::body::accesses::source;
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::known::memory::{MemoryChange, MemoryChangeKind, MemoryOrigins, Origin, Origins};
use crate::body::known::operations::{ContractCall, StartedCall};
use crate::body::obligations::UnprovenRequirement;
use crate::body::terms::{BodyValueName, TermsAt};
use crate::execution_guarantees::{Dependence, decode_completion, decode_condition, only_type_argument};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl<'find, 'body> EvidenceFlow<'find, 'body> {
    pub(super) fn find(
        premises: &'find BodyPremises<'body>,
        known: &'find KnownFacts,
    ) -> Result<Self, SemanticValueStoreError> {
        let mut flow = Self {
            premises,
            known,
            origins: MemoryOrigins::find(premises),
            evidence: Vec::new(),
            ids: HashMap::new(),
            entry: Vec::new(),
            steps: HashMap::new(),
            goals: HashMap::new(),
            merged: HashMap::new(),
        };

        for condition in premises.entry_conditions()? {
            let found = flow.add_evidence(&condition);

            flow.entry.extend(found);
        }

        for block in premises.facts.order() {
            let mut started = None;
            let mut result = Ok(());

            premises.terms.visit_block(*block, |location, terms| {
                if result.is_ok() {
                    result = flow.visit(location, terms, &mut started);
                }
            });

            result?;
        }

        flow.add_merged();

        // Only a pointer to a variable of the body can tell that the variable lost its value.
        let addressed = flow.origins.addressed();

        for change in flow.steps.values_mut().flat_map(|step| &mut step.changes) {
            change
                .changed
                .retain(|origin| !matches!(origin, Origin::Storage(_)) || addressed.contains(origin));
        }

        Ok(flow)
    }

    fn visit(
        &mut self,
        location: BodyLocation,
        terms: &TermsAt<'_>,
        started: &mut Option<StartedCall>,
    ) -> Result<(), SemanticValueStoreError> {
        if let Some(call) = started.take() {
            self.complete_call(&call, terms)?;
        }

        let BodyLocation::Operation(id) = location else {
            let BodyLocation::Terminator(block) = location else {
                unreachable!("a location is an operation or a terminator");
            };

            let terminator = self.premises.block(block).terminator().kind();

            if let Some(change) = self.origins.change_between(terminator, terms) {
                self.steps.entry(location).or_default().changes.push(change);
            }

            return Ok(());
        };

        let operation = self.premises.operation(id);

        if let Some(call) = ContractCall::of(operation) {
            *started = self.start_call(id, &call, terms)?;
        }

        let changes = self.origins.changes(id, operation, terms);

        if !changes.is_empty() {
            self.steps.entry(location).or_default().changes.extend(changes);
        }

        Ok(())
    }

    /// Adds what a call requires. Once it has started, its requirements held, or the check reports them.
    fn start_call(
        &mut self,
        id: MirOperationId,
        call: &ContractCall<'_>,
        terms: &TermsAt<'_>,
    ) -> Result<Option<StartedCall>, SemanticValueStoreError> {
        let is_trusted =
            |predicate: &bray_symbols::PredicateSemanticSummary| predicate.domain() == PredicateDomain::Trusted;

        let requirements = call.behaviors.invocation().predicate_requirements();
        let promises = call.completes && call.behaviors.body().predicate_guarantees().iter().any(is_trusted);

        if !promises && !requirements.iter().any(is_trusted) {
            return Ok(None);
        }

        let started = StartedCall::new(id, call, terms);
        let before = started.before();

        for predicate in requirements.iter().filter(|predicate| is_trusted(predicate)) {
            let required = match predicate.condition() {
                Some(condition) => decode_condition(self.premises.constants, condition, &before)?,
                None => ExecutionCondition::unknown(),
            };

            let found = self.add_evidence(&required);
            let step = self.steps.entry(BodyLocation::Operation(id)).or_default();

            // Code that asks to own memory may end it.
            let ends = found
                .iter()
                .flat_map(|id| &self.evidence[id.index()].claims)
                .filter(|claim| claim.is_ownership)
                .map(|claim| MemoryChange {
                    kind: MemoryChangeKind::End,
                    changed: claim.memory.clone(),
                    shared: Origins::new(),
                });

            step.changes.extend(ends);
            step.started.extend(found);

            self.goals.entry(id).or_default().push(Goal {
                required,
                requirement: UnprovenRequirement {
                    operation: id,
                    source: source(self.premises.unit, BodyLocation::Operation(id)),
                    callable: call.callable(),
                    cleanup: call.is_cleanup(),
                    trusted: true,
                    condition: predicate.condition(),
                    evidence_ends: Vec::new(),
                },
            });
        }

        Ok(promises.then_some(started))
    }

    /// Adds what a call promises once it has completed.
    fn complete_call(&mut self, call: &StartedCall, terms: &TermsAt<'_>) -> Result<(), SemanticValueStoreError> {
        let operation = self.premises.operation(call.operation);
        let contract = ContractCall::of(operation).expect("a started call has a contract");
        let before = call.before();
        let after = call.after(self.premises, terms);

        for predicate in contract.behaviors.body().predicate_guarantees() {
            let (PredicateDomain::Trusted, Some(condition)) = (predicate.domain(), predicate.condition()) else {
                continue;
            };

            let promised = decode_completion(self.premises.constants, condition, &after, &before)?;
            let found = self.add_evidence(&promised);

            self.steps
                .entry(BodyLocation::Operation(call.operation))
                .or_default()
                .completed
                .extend(found);
        }

        Ok(())
    }

    /// Adds the trusted parts of a condition that holds.
    pub(super) fn add_evidence(&mut self, condition: &ExecutionCondition) -> Vec<EvidenceId> {
        if let ExecutionConditionKind::Operation(BoundOperator::LogicalAnd, parts) = condition.kind() {
            return parts.iter().flat_map(|part| self.add_evidence(part)).collect();
        }

        if !condition.contains_trusted() || condition.contains_unknown() {
            return Vec::new();
        }

        if let Some(id) = self.ids.get(condition) {
            return vec![*id];
        }

        let id = EvidenceId::from_index(self.evidence.len());
        let mut claims = Vec::new();
        let mut renamed = BTreeSet::new();

        self.add_claims(condition, &mut claims);
        self.add_definitions(condition, &mut renamed);

        self.evidence.push(Evidence { condition: condition.clone(), claims, renamed });
        self.ids.insert(condition.clone(), id);

        vec![id]
    }

    fn add_claims(&self, condition: &ExecutionCondition, into: &mut Vec<Claim>) {
        let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
            condition.children().for_each(|child| self.add_claims(child, into));

            return;
        };

        let types = self.premises.groups.types();

        // A predicate of the program may observe anything that its arguments lead to.
        let known = match claimed.kind() {
            ExecutionConditionKind::Predicate(predicate, ..) => types.memory_predicate(*predicate),
            _ => None,
        };

        let value = match claimed.kind() {
            ExecutionConditionKind::Predicate(_, substitution, _) if known.is_some() => {
                only_type_argument(self.premises.constants, *substitution)
            }
            _ => None,
        };

        let mut claim = Claim {
            dependence: known.map_or(Dependence::Contents, |known| known.dependence),
            memory: Origins::new(),
            value,
            is_ownership: known.is_some_and(|known| known.is_ownership),
        };

        for argument in claimed.children() {
            if types.type_of(argument).is_some_and(|ty| !self.origins.leads_to_memory(ty)) {
                continue;
            }

            claim.memory.extend(self.origins.of_term(argument));
        }

        if claim.dependence != Dependence::Nothing && !claim.memory.is_empty() {
            into.push(claim);
        }
    }

    pub(super) fn add_definitions(&self, condition: &ExecutionCondition, into: &mut BTreeSet<Definition>) {
        if let ExecutionConditionKind::BodyValue(name, _) = condition.kind() {
            into.extend(match *name {
                BodyValueName::Value(value) => self.premises.unit.value(value).map(|value| match value.origin() {
                    bray_ir::MirValueOrigin::BlockParameter(block) => Definition::StartOf(block),
                    bray_ir::MirValueOrigin::Operation(id) => Definition::At(BodyLocation::Operation(id)),
                }),
                BodyValueName::Written(location, _) => Some(Definition::At(location)),
                BodyValueName::Reborrow(id) | BodyValueName::ReborrowAddress(id) => {
                    Some(Definition::At(BodyLocation::Operation(id)))
                }
                BodyValueName::Joined(block, _) => Some(Definition::StartOf(block)),
                BodyValueName::Entry(_)
                | BodyValueName::Unused(_)
                | BodyValueName::Borrow(_)
                | BodyValueName::Address(_)
                | BodyValueName::Inside { .. } => None,
            });
        }

        for child in condition.children() {
            self.add_definitions(child, into);
        }
    }
}
