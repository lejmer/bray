use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirOperationId};
use bray_symbols::TypeId;

use crate::ExecutionCondition;
use crate::execution_guarantees::Dependence;
use crate::flow::dataflow::{BodyLocation, ForwardResults};
use crate::flow::dense::{DenseIndex, DenseSet};
use crate::flow::known::changes::MemoryChange;
use crate::flow::known::find::{BlockFacts, BodyPremises, KnownFacts};
use crate::flow::known::memory::MemoryOrigins;
use crate::flow::known::operations::StartedCall;
use crate::flow::known::origins::{Extent, Origin, Origins};
use crate::flow::known::pointed::MemoryOwner;
use crate::flow::terms::{MetEdge, NamePoint};
use crate::flow::unproven::UnprovenRequirement;

/// A trusted condition that one place in the body establishes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct EvidenceId(u32);

impl DenseIndex for EvidenceId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("evidence ids fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX trusted conditions"))
    }
}

pub(super) struct Evidence {
    pub(super) condition: ExecutionCondition,
    pub(super) claims: Vec<Claim>,
    /// The values whose parts the condition speaks of. It holds only while the body still has each of them whole.
    pub(super) carriers: Vec<Carrier>,
    /// What the type of a value that the body gets requires of it, when the evidence is that.
    pub(super) by_type: Option<ByType>,
    /// The ranges of values that the evidence says share no value.
    pub(super) apart: Vec<[Extent; 2]>,
}

/// What the type of a value that the body gets, as an input or from a call, requires of it. A call can't make it false,
/// because a call that can't replace the value keeps the requirements of every value that it reaches.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum ByType {
    Condition,
    /// That the value owns memory. It proves only the value's own requirement.
    Ownership,
}

/// A value with one owner, and the parts of it that a trusted condition speaks of.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Carrier {
    pub(super) value: ExecutionCondition,
    pub(super) parts: Vec<Vec<StorageProjection>>,
}

/// What a trusted predicate in evidence says about raw memory.
pub(super) struct Claim {
    pub(super) dependence: Dependence,
    pub(super) memory: Origins,
    /// The type of the values that it speaks of.
    pub(super) value: Option<TypeId>,
    /// Whether those values are storage that is valid whatever it holds.
    pub(super) is_storage: bool,
    pub(super) is_ownership: bool,
    /// The value that requires it, when that value owns the memory.
    pub(super) owner: Option<MemoryOwner>,
    /// The values from a pointer on that it speaks of, when the predicate says which.
    pub(super) extent: Option<Extent>,
}

/// Memory that a call gave to the body as its owner.
pub(super) struct OwnedMemory {
    pub(super) origin: Origin,
    /// The promise with each trusted part taken as false, so it says when the call doesn't give the memory.
    pub(super) unless: ExecutionCondition,
}

/// What one location does to the evidence, in this order.
#[derive(Default)]
pub(super) struct Step {
    pub(super) changes: Vec<MemoryChange>,
    pub(super) completed: Vec<EvidenceId>,
}

/// A trusted condition that has to hold at a point of the body.
pub(super) struct Goal {
    pub(super) location: BodyLocation,
    /// The conditions that it is made of.
    pub(super) required: Vec<ExecutionCondition>,
    /// What a call that requires them says about them as evidence, for the proofs that assume it.
    pub(super) evidence: Vec<EvidenceId>,
    /// The value, when the goal is what the value's type requires of it. Only such a goal may use what the value's own
    /// type says it owns.
    pub(super) value: Option<GoalValue>,
    /// What the goal states, when the type of a value that the body didn't change itself requires it. The goal then holds
    /// as long as the body doesn't break it.
    pub(super) assumed: Option<AssumptionId>,
}

/// What the type of a value requires of it, which holds until the body changes the memory that it speaks of.
pub(super) struct Assumption {
    pub(super) condition: ExecutionCondition,
    pub(super) claims: Vec<Claim>,
    /// Where the value gets its name, unless it has the name from the start of the body.
    pub(super) named_at: Option<NamePoint>,
}

/// One of the assumptions of a body.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct AssumptionId(pub(super) usize);

/// The value that a goal about what a type requires is about.
pub(super) struct GoalValue {
    /// The value by its owner.
    pub(super) owner: ExecutionCondition,
    /// What the value contains, which tells whether an earlier goal was about the same value.
    pub(super) contents: ExecutionCondition,
    /// What the value was before the body changed it, when a term names that. It satisfied what its type requires.
    pub(super) original: Option<ExecutionCondition>,
}

/// A promise that a call makes only when a trusted condition holds at its start.
pub(super) struct Guard {
    pub(super) goal: Goal,
    /// What holds after the call when the goal does.
    pub(super) promised: Vec<EvidenceId>,
}

/// What the body says about its trusted conditions, whatever its proofs assume.
pub(super) struct TrustedConditions<'find, 'body> {
    pub(super) premises: &'find BodyPremises<'body>,
    /// With what it says about owners, when the evidence speaks of them.
    pub(super) known: Cow<'find, KnownFacts>,
    pub(super) origins: MemoryOrigins<'find, 'body>,
    /// The pointers to memory that the body owns because a call promised so.
    pub(super) owned: HashMap<ExecutionCondition, OwnedMemory>,
    pub(super) evidence: Vec<Evidence>,
    pub(super) entry: Vec<EvidenceId>,
    pub(super) steps: HashMap<BodyLocation, Step>,
    /// The variables whose scope ends right after an operation.
    pub(super) ended_after: HashMap<MirOperationId, Origins>,
    /// The variables whose scope ends when a block starts.
    pub(super) ended_at_start: HashMap<MirBlockId, Origins>,
    /// The variables whose scope ends when a block is left.
    pub(super) ended_at_end: HashMap<MirBlockId, Origins>,
    /// The goals of each call, by their positions in `goals`.
    pub(super) required: HashMap<MirOperationId, Vec<usize>>,
    /// First the goals of the calls, then those about the result and then those about values that the body changes.
    pub(super) goals: Vec<Goal>,
    /// What each goal may assume of the values that it names, because their types require it.
    pub(super) assumed: Vec<Vec<AssumptionId>>,
    pub(super) assumptions: Vec<Assumption>,
    /// The assumptions that a goal at a location checks again.
    pub(super) checked: HashMap<BodyLocation, Vec<AssumptionId>>,
    /// What the author of a trusted declaration vouches for at each place where the body completes normally.
    pub(super) vouched: HashMap<BodyLocation, Vec<ExecutionCondition>>,
    /// The promises that wait for a trusted condition from before their call.
    pub(super) guards: Vec<Guard>,
    /// The requirements that the goals of the calls stand for, in the same order.
    pub(super) requirements: Vec<UnprovenRequirement>,
    /// What each name that paths meet with stands for on each edge into a block, with the names of owners apart.
    pub(super) edges: HashMap<MirBlockId, Vec<MetEdge>>,
    pub(super) held: HeldValues,
    /// The calls that the body makes frames for, by the operation that makes each frame. Each completes where the
    /// body awaits its frame.
    pub(super) frames: HashMap<MirOperationId, StartedCall>,
    /// The edges that no execution takes, because nothing that ends a value before them can fail. Only found where the
    /// declaration vouches for a trusted condition, which it does for a normal completion alone.
    pub(super) untaken: HashSet<(MirBlockId, MirBlockId)>,
}

/// The values with one owner that the body has at each of its points.
#[derive(Default)]
pub(super) struct HeldValues {
    pub(super) at_start: HashMap<MirBlockId, Rc<[HeldValue]>>,
    pub(super) after: HashMap<MirOperationId, Rc<[HeldValue]>>,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct HeldValue {
    pub(super) value: ExecutionCondition,
    pub(super) ty: TypeId,
    /// Whether the body has the value itself. Otherwise it was an input, and its caller still has what the references in
    /// it reach.
    pub(super) is_whole: bool,
}

/// What the proofs take for granted besides what the body says.
#[derive(Default)]
pub(super) struct Assumptions {
    /// What holds where paths meet, because every path there establishes it.
    pub(super) kept: BTreeMap<MirBlockId, Vec<EvidenceId>>,
    /// The goals that nothing proves, so that another goal that needs the same isn't reported too.
    pub(super) goals: BTreeSet<usize>,
}

/// A condition that holds where evidence for it still stands. Without evidence, it holds wherever the body gets to.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct TrustedFact {
    pub(super) evidence: Option<EvidenceId>,
    pub(super) condition: ExecutionCondition,
}

/// The evidence at the points of a body.
pub(super) struct FoundEvidence {
    pub(super) blocks: Box<[BlockFacts<TrustedFact>]>,
    /// The evidence that the facts at the start of each block speak of.
    pub(super) mentioned: Box<[DenseSet<EvidenceId>]>,
    pub(super) standing: ForwardResults<Option<Standing>>,
}

/// What is left at one point of a body of the evidence that it has established on the way.
#[derive(Clone, Debug, Default)]
pub(super) struct Standing {
    /// What each carrier of the evidence is called now, or `None` where the evidence has ended.
    pub(super) evidence: BTreeMap<EvidenceId, Option<Rc<[ExecutionCondition]>>>,
    /// The memory that the body has handed to other code or stored in other memory.
    pub(super) shared: Origins,
    /// The evidence that doesn't hold before the cleanup that establishes it has ended without a failure, with the call
    /// that promises it.
    pub(super) waiting: BTreeMap<EvidenceId, MirOperationId>,
    /// What the body can't assume any more, because it changed the memory since it last checked it.
    pub(super) broken: BTreeSet<AssumptionId>,
}

impl Standing {
    /// Whether a fact holds here.
    pub(super) fn supports(&self, fact: &TrustedFact) -> bool {
        fact.evidence
            .is_none_or(|id| matches!(self.evidence.get(&id), Some(Some(_))) && !self.waiting.contains_key(&id))
    }
}
