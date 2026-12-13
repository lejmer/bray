use std::collections::{BTreeSet, HashMap};

use bray_ir::{MirBlockId, MirOperationId};
use bray_symbols::TypeId;

use crate::ExecutionCondition;
use crate::body::dataflow::BodyLocation;
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::known::memory::{MemoryChange, MemoryOrigins, Origins};
use crate::body::obligations::UnprovenRequirement;
use crate::execution_guarantees::Dependence;

/// A trusted condition that something in the body establishes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    /// Where the body gives a value in the condition its name. The evidence says nothing about the value that has the
    /// name when the body gets there again.
    pub(super) renamed: BTreeSet<Definition>,
}

/// What a trusted predicate in evidence says about raw memory.
pub(super) struct Claim {
    pub(super) dependence: Dependence,
    pub(super) memory: Origins,
    /// The type of the values that it speaks of.
    pub(super) value: Option<TypeId>,
    pub(super) is_ownership: bool,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Definition {
    At(BodyLocation),
    StartOf(MirBlockId),
}

/// What one location does to the evidence, in this order.
#[derive(Default)]
pub(super) struct Step {
    pub(super) started: Vec<EvidenceId>,
    pub(super) changes: Vec<MemoryChange>,
    pub(super) completed: Vec<EvidenceId>,
}

/// A trusted condition that a call requires.
pub(super) struct Goal {
    pub(super) required: ExecutionCondition,
    pub(super) requirement: UnprovenRequirement,
}

/// Evidence about a merged value, and what has to hold for the value that an edge brings.
pub(super) type MergedEvidence = (EvidenceId, Vec<ExecutionCondition>);

/// The evidence of a body and what its operations do to it.
pub(super) struct EvidenceFlow<'find, 'body> {
    pub(super) premises: &'find BodyPremises<'body>,
    pub(super) known: &'find KnownFacts,
    pub(super) origins: MemoryOrigins<'find, 'body>,
    pub(super) evidence: Vec<Evidence>,
    pub(super) ids: HashMap<ExecutionCondition, EvidenceId>,
    pub(super) entry: Vec<EvidenceId>,
    pub(super) steps: HashMap<BodyLocation, Step>,
    pub(super) goals: HashMap<MirOperationId, Vec<Goal>>,
    /// The conditions about merged values that hold once the edge between two blocks is taken, if the conditions with
    /// them hold for the values that the edge brings.
    pub(super) merged: HashMap<(MirBlockId, MirBlockId), Vec<MergedEvidence>>,
}

/// The evidence at one point of a body.
#[derive(Clone)]
pub(super) struct Available {
    pub(super) evidence: DenseSet<EvidenceId>,
    /// The memory that the body has handed to other code or stored in other memory.
    pub(super) shared: Origins,
}
