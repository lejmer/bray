mod assumptions;
mod call_proof;
mod clause;
mod condition;
mod declaration;
mod evidence;
mod implication;
mod outputs;
pub(crate) use outputs::{ExecutionOutput, ExecutionOutputs, OutputGuard};
mod deferred;
mod model;
mod normalize;
mod place;
mod portable;
mod references;
mod snapshot;
mod solver;
mod witness;

pub(crate) use assumptions::ExecutionAssumptions;

#[cfg(test)]
pub(crate) use snapshot::owned_snapshot;
pub(crate) use snapshot::{common_components, inactive_component};

pub use bray_symbols::ExecutionProperty;
pub use call_proof::ExecutionCallProof;
pub use condition::{
    ExecutionCallResult, ExecutionCondition, ExecutionConditionKind, ExecutionDescriptorKind, ExecutionJoinSite,
    ExecutionObservationKind, ExecutionOperands,
};
pub(crate) use condition::{
    ExecutionProof, ExecutionProofCache, ExecutionSubstitution, GuardSubstitution, ObservationSet, RetainedSnapshots,
    SnapshotSubstitution, memoize_condition, memoize_observations,
};
pub use declaration::declared_execution_properties;
pub use deferred::{ExecutionDeferredInvocation, ExecutionDeferredValue};
pub(crate) use deferred::{FrameReportOwner, deferred_possible, deferred_selection};
pub(crate) use evidence::{ArgumentRegions, ExecutionFailureRow, MemoryAccessProof};
pub use evidence::{ExecutionCallEvidence, UnprovenExecutionCondition};
pub use implication::{
    execution_condition_follows, execution_condition_is_implied, map_execution_condition_references,
    remap_execution_condition_inputs, substitute_execution_condition,
};
pub use model::{
    DeclaredExecutionProperty, ExecutionCandidate, ExecutionCandidates, ExecutionCertification, ExecutionCleanup,
    ExecutionCompletionContract, ExecutionCompletionDependency, ExecutionDeclaration, ExecutionDependency,
    ExecutionDependencyTarget, ExecutionDomain, ExecutionObligation, ExecutionVerificationFailure,
};
pub(crate) use normalize::{
    Normalization, PatternMeaning, array_length, condition_literals, construction_condition, expression_condition,
    expression_place, pattern_conditions, pattern_value, selected_call_condition, sequence_length,
    storage_borrow_identity,
};
pub use normalize::{PredicateEntry, predicate_conditions_with_inputs};
pub(crate) use place::ExecutionStorageSelection;
pub(crate) use place::ExecutionValues;
pub use place::{ComponentPath, ExecutionPlace, PlaceRoot, ValueName, ValueOrigin};

pub(crate) use portable::{
    ConditionEncoder, OwnerInputs, TrustedArguments, before_call, decode as decode_condition, decode_body_facts,
    decode_completion, decode_trusted,
};
pub use portable::{execution_condition_from_term, execution_condition_from_type_term, execution_condition_term};

pub use clause::ExecutionClauseId;
#[cfg(test)]
pub(crate) use solver::ScalarType;
pub(crate) use solver::{Dependence, FactGroups, Facts, Range, ValueTypes, is_arithmetic, only_type_argument};

pub(crate) use witness::{
    AddressDependencies, ExecutionGuarantee, ExecutionWitness, ExecutionWitnesses, rename_witnesses,
};
