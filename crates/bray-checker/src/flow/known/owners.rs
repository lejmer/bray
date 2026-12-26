use std::collections::HashMap;

use bray_ir::{MirAsyncOperation, MirBlockId, MirOperation, MirOperationId, MirOperationKind, MirValueId};
use bray_symbols::{SemanticValueStoreError, TypeData};

use super::find::{BlockFacts, BodyPremises, Fact, KnownFacts, OperationFacts};
use super::operations::{ContractCall, StartedCall, call_operands};
use super::paths::join;
use crate::ExecutionCondition;
use crate::execution_guarantees::OwnerInputs;
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::block_index;
use crate::flow::terms::{BodyTerms, MetEdge};

/// Whose values the inputs of a contract are at one call.
pub(super) struct CallInputs {
    pub(super) before: Vec<ExecutionCondition>,
    /// The inputs and then the result, once the call has completed.
    pub(super) after: Vec<ExecutionCondition>,
    /// The operation after which the call has completed, when it always has then.
    pub(super) completion: Option<MirOperationId>,
}

impl BodyPremises<'_> {
    /// Finds whose values the inputs are of each call of a `const` function that can return a borrow, and of each other
    /// operation that `is_relevant` accepts.
    pub(super) fn owners_of_calls(
        &self,
        owners: &BodyTerms<'_>,
        is_relevant: impl Fn(MirOperationId, &MirOperation) -> bool,
    ) -> HashMap<MirOperationId, CallInputs> {
        let mut found = HashMap::new();
        let mut frames = HashMap::new();

        for block in self.facts.order() {
            let mut started = None::<StartedCall>;

            owners.visit_block(*block, |location, terms| {
                if let Some(call) = started.take() {
                    let starts_frame = call.completion() == call.operation && frames.contains_key(&call.operation);

                    let inputs = CallInputs {
                        before: call.before(),
                        after: call.after(self, terms),
                        completion: (!starts_frame && call.completed_when(self, terms).is_none())
                            .then(|| call.completion()),
                    };

                    // The call of a frame completes where the body awaits it, and its result is the awaited one.
                    if call.completion() == call.operation {
                        found.entry(call.operation).or_insert(inputs);
                    } else {
                        found.insert(call.operation, inputs);
                    }
                }

                let BodyLocation::Operation(id) = location else {
                    return;
                };

                let operation = self.operation(id);

                if is_relevant(id, operation) || self.can_return_borrow(id) {
                    let call = StartedCall::new(id, operation, terms);

                    if ContractCall::of(operation).is_some_and(|contract| !contract.completes) {
                        frames.insert(id, call.clone());
                    }

                    started = Some(call);
                } else {
                    started = self.completed_call(&frames, *block, id);
                }
            });
        }

        found
    }

    /// Returns the call of a frame that completes with an operation: the call whose outcome the operation commits after
    /// the body awaited its frame, or the call whose task has ended.
    pub(super) fn completed_call(
        &self,
        frames: &HashMap<MirOperationId, StartedCall>,
        block: MirBlockId,
        completion: MirOperationId,
    ) -> Option<StartedCall> {
        match self.operation(completion).kind() {
            MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion { .. }) => {
                Some(frames.get(self.awaited.get(&block)?)?.awaited(completion))
            }
            MirOperationKind::Async(MirAsyncOperation::ResolveTask { .. }) => {
                let task = self.observed.get(&completion)?;

                Some(frames.get(&task.call)?.observed(completion, *task))
            }
            _ => None,
        }
    }

    /// Returns whose value each name that paths meet with at a block stands for on each edge into it, or `None` when a
    /// path comes in without an edge.
    pub(super) fn owner_edges(&self, owners: &BodyTerms<'_>, block: MirBlockId) -> Option<Vec<MetEdge>> {
        let edges = owners.met_values(block);

        (edges.len() == self.facts.entry_count(block)).then(|| {
            edges
                .iter()
                .map(|(from, values)| {
                    let values = values.iter().map(|(name, value)| (name.as_owner(), value.as_owner()));

                    (*from, values.collect())
                })
                .collect()
        })
    }

    /// Returns what is known with what it says about which values have one owner: the names that paths meet with, and the
    /// values that the borrows in the results of calls reach. `calls` and `edges` come from the methods above.
    pub(super) fn with_owners(
        &self,
        known: &KnownFacts,
        calls: &HashMap<MirOperationId, CallInputs>,
        edges: &HashMap<MirBlockId, Vec<MetEdge>>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        self.with_met_owners(known, edges, |block| self.reached_by_calls(block, calls))
    }

    /// Returns what is known with what the names that paths meet with stand for on each path, and with what the
    /// operations of each block add.
    pub(super) fn with_met_owners(
        &self,
        known: &KnownFacts,
        edges: &HashMap<MirBlockId, Vec<MetEdge>>,
        operations: impl Fn(MirBlockId) -> Result<Vec<OperationFacts>, SemanticValueStoreError>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        let mut known = known.clone();
        let mut blocks = known.blocks.iter().map(|_| BlockFacts::default()).collect::<Box<[_]>>();

        for block in self.facts.order() {
            let start = match edges.get(block) {
                Some(edges) if !self.starts_loop(*block) => {
                    let first = known.first_paths.get(block).copied();

                    let (met, paths) = self.met_owners(&blocks, *block, edges, first.unwrap_or(known.paths));

                    if first.is_none() && paths > 0 {
                        known.first_paths.insert(*block, known.paths);
                        known.paths += paths;
                    }

                    met
                }
                _ => Vec::new(),
            };

            blocks[block_index(*block)] = BlockFacts { start, operations: operations(*block)? };
        }

        for (known, added) in known.blocks.iter_mut().zip(blocks) {
            known.start.extend(added.start);
            known.operations.extend(added.operations);
        }

        Ok(known)
    }

    fn met_owners(&self, blocks: &[BlockFacts], block: MirBlockId, edges: &[MetEdge], first: u32) -> (Vec<Fact>, u32) {
        let dominator = self.dominator(block);

        let held = edges.iter().map(|(from, values)| {
            let mut facts = values
                .iter()
                .filter(|(name, value)| name.names_owner() && !value.contains_unknown())
                .map(|(name, value)| (ExecutionCondition::value_alias(name.clone(), value.clone()), true))
                .collect();

            self.add_facts_since(blocks, dominator, *from, block, &mut facts);

            facts
        });

        join(held, first)
    }

    /// Returns which values the borrows in the results of a block's calls reach, as far as the bodies behind them say.
    fn reached_by_calls(
        &self,
        block: MirBlockId,
        calls: &HashMap<MirOperationId, CallInputs>,
    ) -> Result<Vec<OperationFacts>, SemanticValueStoreError> {
        if !self.block(block).operations().iter().any(|id| self.can_return_borrow(*id)) {
            return Ok(Vec::new());
        }

        let mut started = None::<StartedCall>;
        let mut found = Vec::new();

        self.terms.visit_block(block, |location, terms| {
            if let Some(call) = started.take() {
                let facts = self.reached_by_call(&call, &call.after(self, terms), &calls[&call.operation]);

                found.push(facts.map(|completed| OperationFacts {
                    operation: call.operation,
                    started: Vec::new(),
                    completed,
                }));
            }

            if let BodyLocation::Operation(id) = location
                && self.can_return_borrow(id)
            {
                started = Some(StartedCall::new(id, self.operation(id), terms));
            }
        });

        found.into_iter().collect()
    }

    fn reached_by_call(
        &self,
        call: &StartedCall,
        after: &[ExecutionCondition],
        owners: &CallInputs,
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let operation = self.operation(call.operation);
        let before = call.before();
        let mut facts = Vec::new();

        // The same call with the same arguments gives a borrow of the same value each time.
        if self.is_borrow(operation.result()) {
            let arguments = before.iter().zip(&owners.before).zip(call_operands(operation));

            // The result can't reach an argument that holds no borrow. Only what such an argument contains matters, so
            // it goes by the name of its contents, also when it is a copy.
            let arguments = arguments.map(|((contents, owner), operand)| {
                let ty = operand.and_then(|operand| self.unit.operand_type(operand));

                match ty {
                    Some(ty) if !self.terms.carries_references(ty) => contents.as_owner(),
                    _ => owner.as_owner(),
                }
            });

            let named = self.named_call(operation, arguments.collect());

            facts.extend(named.map(|(result, call)| (ExecutionCondition::value_alias(result.as_owner(), call), true)));
        }

        if let Some(body) = self.callees.body_of(call.operation, operation) {
            let owners = OwnerInputs {
                current: &owners.after,
                entry: Some(&owners.before),
                trusted: None,
            };

            let said = self.callees.of_operation(call.operation, body, &before, after, Some(owners))?;

            if said.iter().any(|(condition, _)| condition.names_owner()) {
                facts.extend(said);
            }
        }

        Ok(facts)
    }

    /// Whether a value is a borrow, or a nullable one, and has no part that it owns itself.
    pub(super) fn is_borrow(&self, value: Option<MirValueId>) -> bool {
        let Some(value) = value else {
            return false;
        };

        let mut ty = self.unit.value(value).expect("a value belongs to its body").ty();

        while let TypeData::Nullable(present) = self.constants.type_data(ty) {
            ty = *present;
        }

        matches!(self.constants.type_data(ty), TypeData::Borrow { .. })
    }

    /// Whether an operation runs a body whose meaning a proof can know and that can return a borrow of an argument.
    fn can_return_borrow(&self, id: MirOperationId) -> bool {
        let operation = self.operation(id);

        let carries_borrow = operation.result().is_some_and(|result| {
            let ty = self.unit.value(result).expect("a result belongs to its body").ty();

            self.terms.carries_references(ty)
        });

        carries_borrow
            && (ContractCall::of(operation).is_some_and(|call| call.constant().is_some())
                || self.callees.body_of(id, operation).is_some())
    }
}
