use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use bray_ir::{MirBlock, MirBlockId, MirOperation, MirOperationId, MirTerminatorKind, MirUnit};
use bray_symbols::{CallableInstanceData, SemanticValueStore, SemanticValueStoreError, TypeId};

use super::calls::CalleeBodies;
use super::cleanup::CleanupCalls;
use super::inputs::BodyInput;
use super::merges::KeptFacts;
use super::operations::{BlockPass, StartedCall};
use super::requirements::{DecidedValues, ImpliedFacts};
use crate::ExecutionCondition;
use crate::execution_guarantees::{ExecutionCallResult, FactGroups, Facts};
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::{BodyFacts, block_index};
use crate::flow::filled_arrays::SourceCount;
use crate::flow::obligations::BodyClauses;
use crate::flow::suspension::ObservedTask;
use crate::flow::terms::BodyTerms;
use crate::flow::types::TrustedTypes;
use crate::flow::unproven::{UnprovenPostcondition, UnprovenRequirement};

/// A condition and whether it holds or fails.
pub(in crate::flow) type Fact = (ExecutionCondition, bool);

/// What holds at the points of a body, found in one pass over it.
///
/// Terms name values by definitions that dominate their uses, so what holds at a point still holds at every point that
/// it dominates. Each block therefore keeps only what it adds, and the facts of a point are those of the blocks that
/// lead to it in the dominator tree.
#[derive(Clone)]
pub(in crate::flow) struct KnownFacts {
    pub(in crate::flow) blocks: Box<[BlockFacts]>,
    /// How many path conditions the facts use.
    pub(super) paths: u32,
    /// The first path condition of each block where paths meet, when it has some. They are in the order of its edges.
    pub(super) first_paths: HashMap<MirBlockId, u32>,
    /// The calls that the body makes frames for, by the operation that makes each frame.
    pub(super) frames: HashMap<MirOperationId, StartedCall>,
    /// The blocks whose operations say the same whatever holds where the block starts.
    settled: HashSet<MirBlockId>,
}

/// What the facts of a body decide about what its calls, its declaration and the types of its values ask for.
#[derive(Default)]
pub(in crate::flow) struct Decisions {
    /// The requirements of the body's calls that the facts don't prove.
    pub(in crate::flow) unproven: Vec<UnprovenRequirement>,
    /// What the body's own declaration promises and the facts don't prove where the body completes.
    pub(in crate::flow) postconditions: Vec<UnprovenPostcondition>,
    /// Which of the values that the body changes satisfy what their types require.
    pub(super) values: DecidedValues,
    /// The conditions that the body asked about and that the facts don't prove.
    pub(super) failed: Vec<ExecutionCondition>,
}

/// What one block adds to what holds at the end of its immediate dominator.
#[derive(Clone)]
pub(in crate::flow) struct BlockFacts<F = Fact> {
    pub(super) start: Vec<F>,
    /// In the order of the block. Operations that say nothing are left out.
    pub(super) operations: Vec<OperationFacts<F>>,
}

impl<F> Default for BlockFacts<F> {
    fn default() -> Self {
        Self { start: Vec::new(), operations: Vec::new() }
    }
}

impl<F> BlockFacts<F> {
    /// Returns everything that the block says once it has completed.
    pub(super) fn facts(&self) -> impl Iterator<Item = &F> {
        let operations = self.operations.iter().flat_map(|operation| operation.holding(true));

        self.start.iter().chain(operations)
    }
}

#[derive(Clone)]
pub(super) struct OperationFacts<F = Fact> {
    pub(super) operation: MirOperationId,
    /// What holds from the start of the operation on.
    pub(super) started: Vec<F>,
    /// What holds once the operation has completed.
    pub(super) completed: Vec<F>,
}

impl<F> OperationFacts<F> {
    /// Returns what an operation says after it has started, and completed if `completes`.
    pub(super) fn holding(&self, completes: bool) -> impl Iterator<Item = &F> {
        let completed = if completes {
            &*self.completed
        } else {
            &[]
        };

        self.started.iter().chain(completed)
    }
}

/// What the facts of a body follow from.
pub(in crate::flow) struct BodyPremises<'body> {
    pub(in crate::flow) unit: &'body MirUnit,
    pub(in crate::flow) facts: &'body BodyFacts,
    pub(in crate::flow) terms: &'body BodyTerms<'body>,
    pub(in crate::flow) constants: &'body SemanticValueStore,
    pub(in crate::flow) clauses: BodyClauses<'body>,
    /// The inputs that the clauses speak of.
    pub(in crate::flow) inputs: Vec<BodyInput>,
    pub(in crate::flow) groups: FactGroups,
    /// The function that gives the length of a slice, and the type of its result.
    pub(in crate::flow) length: Option<(CallableInstanceData, ExecutionCallResult)>,
    pub(in crate::flow) trusted: TrustedTypes,
    /// The types whose values hold no references, when a cleanup of the body promises something.
    pub(in crate::flow) reference_free: BTreeSet<TypeId>,
    /// The calls that take an element from a cursor that ends.
    pub(in crate::flow) finite_steps: BTreeSet<MirOperationId>,
    /// How to count the elements of the sources of array generators, by the type of the cursor.
    pub(in crate::flow) source_counts: BTreeMap<TypeId, SourceCount>,
    /// What the conditions in the body's proofs say by naming calls to `const` functions.
    pub(in crate::flow) callees: CalleeBodies<'body>,
    pub(in crate::flow) implied: ImpliedFacts,
    pub(in crate::flow) cleanups: CleanupCalls,
    /// The operation that makes the frame which the body awaits, by the block where the body goes on after it.
    pub(in crate::flow) awaited: HashMap<MirBlockId, MirOperationId>,
    /// The call whose task the body observes, by the block where the body goes on after it awaits the observation.
    pub(in crate::flow) observed: HashMap<MirBlockId, ObservedTask>,
}

impl Decisions {
    fn prove_everything(&self) -> bool {
        self.unproven.is_empty() && self.postconditions.is_empty() && self.values.unproven().next().is_none()
    }
}

impl BodyPremises<'_> {
    /// Finds the facts of the whole body, and decides what its calls require and what its declaration promises.
    pub(in crate::flow) fn find(&self) -> Result<(KnownFacts, Decisions), SemanticValueStoreError> {
        let mut decisions = Decisions::default();
        let known = self.find_keeping(self.facts.order(), &KeptFacts::new(), None, Some(&mut decisions))?;

        // Most bodies prove everything without what their merges keep.
        if decisions.prove_everything() {
            return Ok((known, decisions));
        }

        let known = self.find_with_merges(self.facts.order(), known, &decisions.failed, true)?;
        let decisions = self.decide_all(&known)?;

        Ok((known, decisions))
    }

    /// Decides what the body's calls require and what its declaration promises, from facts of the whole body.
    fn decide_all(&self, known: &KnownFacts) -> Result<Decisions, SemanticValueStoreError> {
        let mut decisions = Decisions::default();

        for block in self.facts.order() {
            BlockPass::new(self, known, *block, Some(&mut decisions)).run()?;

            self.check_meeting_values(known, *block, &mut decisions)?;
        }

        Ok(decisions)
    }

    /// Finds the facts of some blocks in one pass, given what their merges keep. `blocks` has every block that leads to one
    /// of them, in order. `previous` has what an earlier pass found with other facts that the merges keep, and spares the
    /// work that doesn't depend on those. The pass also makes `decisions` when the caller wants them, which needs all of the
    /// work.
    pub(super) fn find_keeping(
        &self,
        blocks: &[MirBlockId],
        kept: &KeptFacts,
        previous: Option<&KnownFacts>,
        mut decisions: Option<&mut Decisions>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        assert!(
            previous.is_none() || decisions.is_none(),
            "a pass that decides visits every block"
        );

        let mut known = KnownFacts {
            blocks: self.unit.blocks().iter().map(|_| BlockFacts::default()).collect(),
            paths: self.cleanups.count(),
            first_paths: HashMap::new(),
            frames: HashMap::new(),
            settled: HashSet::new(),
        };

        // The dominator of a block and the blocks that lead to it, other than through a loop, come before it.
        for block in blocks {
            let mut start = if *block == self.unit.entry() {
                self.entry_facts()?
            } else if self.facts.entry_count(*block) == 1 {
                match previous {
                    Some(previous) => previous.blocks[block_index(*block)].start.clone(),
                    None => self.edge_facts(self.dominator(*block), *block),
                }
            } else if self.starts_loop(*block) {
                Vec::new()
            } else {
                let first = known.paths;

                let (met, paths) = self.met_facts(&known.blocks, *block, first);

                if paths > 0 {
                    known.first_paths.insert(*block, first);
                    known.paths += paths;
                }

                met
            };

            start.extend(kept.get(&block_index(*block)).into_iter().flatten().cloned());

            known.blocks[block_index(*block)].start = start;

            if let Some(previous) = previous.filter(|previous| previous.settled.contains(block)) {
                let frames = self.block(*block).operations().iter();

                known
                    .frames
                    .extend(frames.filter_map(|id| Some((*id, previous.frames.get(id)?.clone()))));

                known.blocks[block_index(*block)].operations = previous.blocks[block_index(*block)].operations.clone();
                known.settled.insert(*block);

                continue;
            }

            let found = BlockPass::new(self, &known, *block, decisions.as_deref_mut()).run()?;

            if found.is_settled {
                known.settled.insert(*block);
            }

            known.blocks[block_index(*block)].operations = found.operations;
            known.frames.extend(found.frames.into_iter().map(|call| (call.operation, call)));

            if let Some(decisions) = decisions.as_deref_mut() {
                self.check_meeting_values(&known, *block, decisions)?;
            }
        }

        Ok(known)
    }

    /// Returns what holds before a location.
    pub(in crate::flow) fn at(&self, known: &KnownFacts, location: BodyLocation) -> Facts {
        let mut facts = Facts::new([]);

        self.visit_facts_at(&known.blocks, location, &mut |fact| self.add(&mut facts, fact));

        facts
    }

    /// Visits what holds before a location, from the first fact that the body establishes on.
    pub(in crate::flow) fn visit_facts_at<F>(
        &self,
        blocks: &[BlockFacts<F>],
        location: BodyLocation,
        visit: &mut impl FnMut(&F),
    ) {
        let block = self.facts.block(location);

        self.visit_start_facts(blocks, block, visit);

        let passed = self
            .block(block)
            .operations()
            .iter()
            .take_while(|operation| BodyLocation::Operation(**operation) != location)
            .count();

        let passed = &self.block(block).operations()[..passed];

        for operation in &blocks[block_index(block)].operations {
            if passed.contains(&operation.operation) {
                let completes = self.completes(block, operation.operation, None);

                operation.holding(completes).for_each(&mut *visit);
            }
        }
    }

    /// Adds a fact with what holds because of the calls and the values that it names.
    pub(in crate::flow) fn add(&self, facts: &mut Facts, fact: &Fact) {
        if facts.add(fact) {
            self.add_implied(facts, &fact.0);
        }
    }

    /// Adds what holds because of the calls and the values that a condition names.
    pub(super) fn add_implied(&self, facts: &mut Facts, condition: &ExecutionCondition) {
        for fact in &*self.implied_by(condition) {
            facts.add(fact);
        }
    }

    /// Decides a condition from facts. `None` means that they neither prove nor refute it.
    pub(in crate::flow) fn decide(&self, facts: &mut Facts, goal: &ExecutionCondition) -> Option<bool> {
        self.add_implied(facts, goal);

        facts.decide(goal, &self.groups)
    }

    /// Whether facts prove a condition.
    pub(in crate::flow) fn prove(&self, facts: &mut Facts, goal: &ExecutionCondition) -> bool {
        self.add_implied(facts, goal);

        facts.prove(goal, &self.groups)
    }

    /// Returns what holds when a block starts.
    pub(super) fn at_start(&self, known: &KnownFacts, block: MirBlockId) -> Facts {
        let mut facts = Facts::new([]);

        self.visit_start_facts(&known.blocks, block, &mut |fact| self.add(&mut facts, fact));

        facts
    }

    /// Returns what holds once an edge from `from` to `to` is taken.
    pub(super) fn after_edge(&self, known: &KnownFacts, from: MirBlockId, to: MirBlockId) -> Facts {
        let mut facts = Facts::new([]);

        self.add_after_edge(known, from, to, &mut facts);

        facts
    }

    /// Adds what holds once an edge from `from` to `to` is taken.
    pub(super) fn add_after_edge(&self, known: &KnownFacts, from: MirBlockId, to: MirBlockId, facts: &mut Facts) {
        self.visit_edge_facts(&known.blocks, from, to, &mut |fact| self.add(facts, fact));
        self.edge_facts(from, to).iter().for_each(|fact| self.add(facts, fact));
    }

    /// Visits what holds at the end of `from` on the way to `to`, from the first fact that the body establishes on.
    pub(super) fn visit_edge_facts<F>(
        &self,
        blocks: &[BlockFacts<F>],
        from: MirBlockId,
        to: MirBlockId,
        visit: &mut impl FnMut(&F),
    ) {
        self.visit_start_facts(blocks, from, visit);

        for operation in &blocks[block_index(from)].operations {
            let completes = self
                .checked_outcome(from, operation.operation)
                .is_none_or(|checked| checked.completes_into(to));

            operation.holding(completes).for_each(&mut *visit);
        }
    }

    /// Returns what ordinary proofs learn from a condition that holds. They don't use its trusted parts, but a count that
    /// trusted evidence speaks of is within the size limit, and places that are the same storage contain the same.
    pub(super) fn held(&self, condition: &ExecutionCondition) -> impl Iterator<Item = Fact> {
        std::iter::once(condition.ordinary_part(true))
            .chain(self.groups.types().size_bounds(self.constants, condition))
            .chain(self.groups.types().same_contents(self.constants, condition))
            .map(|condition| (condition, true))
    }

    /// Visits what holds when a block starts, from the first fact that the body establishes on.
    pub(super) fn visit_start_facts<F>(&self, blocks: &[BlockFacts<F>], block: MirBlockId, visit: &mut impl FnMut(&F)) {
        let mut path = vec![block];

        while let Some(dominator) = self.facts.immediate_dominator(path[path.len() - 1]) {
            path.push(dominator);
        }

        for (position, block) in path.iter().enumerate().rev() {
            let added = &blocks[block_index(*block)];

            added.start.iter().for_each(&mut *visit);

            let Some(next) = position.checked_sub(1).map(|next| path[next]) else {
                break;
            };

            for operation in &added.operations {
                let completes = self.completes(*block, operation.operation, Some(next));

                operation.holding(completes).for_each(&mut *visit);
            }
        }
    }

    pub(super) fn operation(&self, id: MirOperationId) -> &MirOperation {
        self.unit.operation(id).unwrap_or_else(|| panic!("{id:?} belongs to its body"))
    }

    pub(in crate::flow) fn block(&self, block: MirBlockId) -> &MirBlock {
        self.unit
            .block(block)
            .unwrap_or_else(|| panic!("{block:?} belongs to its body"))
    }

    pub(super) fn dominator(&self, block: MirBlockId) -> MirBlockId {
        self.facts
            .immediate_dominator(block)
            .unwrap_or_else(|| panic!("{block:?} is reachable and not the entry"))
    }

    /// Whether an operation of a block completes on every path that leaves the block for `next`, the next block that all
    /// those paths share. `None` asks about the end of the block itself. Only the last operation can be a call whose
    /// failure the terminator still has to check.
    pub(super) fn completes(&self, block: MirBlockId, operation: MirOperationId, next: Option<MirBlockId>) -> bool {
        let Some(checked) = self.checked_outcome(block, operation) else {
            return true;
        };

        let Some(next) = next else {
            return false;
        };

        let completes = |predecessor: &MirBlockId| {
            if *predecessor == block {
                return checked.completes_into(next);
            }

            let target = checked.completion();

            (target == next || self.facts.predecessors(target) == [block]) && self.facts.dominates(target, *predecessor)
        };

        self.facts.predecessors(next).iter().all(completes)
    }

    /// Returns the check of an operation's outcome, when the terminator of its block makes one.
    pub(super) fn checked_outcome(&self, block: MirBlockId, operation: MirOperationId) -> Option<CheckedOutcome<'_>> {
        CheckedOutcome::of(self.block(block), operation)
    }
}

/// A terminator that checks how a call ended.
pub(super) struct CheckedOutcome<'body>(&'body MirTerminatorKind);

impl<'body> CheckedOutcome<'body> {
    /// Returns the check of an operation's outcome, when the terminator of its block makes one.
    pub(super) fn of(block: &'body MirBlock, operation: MirOperationId) -> Option<Self> {
        (block.operations().last() == Some(&operation))
            .then(|| block.terminator().kind())
            .filter(|terminator| matches!(terminator, MirTerminatorKind::CheckCallOutcome { .. }))
            .map(Self)
    }

    /// Returns the target of a completed call.
    fn completion(&self) -> MirBlockId {
        let MirTerminatorKind::CheckCallOutcome { completed, .. } = self.0 else {
            unreachable!("only a check of a call's outcome is wrapped");
        };

        completed.target()
    }

    /// Whether only a completed call leads straight to a block.
    pub(super) fn completes_into(&self, next: MirBlockId) -> bool {
        let MirTerminatorKind::CheckCallOutcome { panicked, cancelled, .. } = self.0 else {
            unreachable!("only a check of a call's outcome is wrapped");
        };

        self.completion() == next && ![panicked.target(), cancelled.target()].contains(&next)
    }
}
