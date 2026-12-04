mod assumptions;
mod clause;
mod call_proof;
mod boolean;
mod condition;
mod declaration;
mod implication;
mod ordered_facts;
mod evidence;
mod outputs;
pub(crate) use outputs::{ExecutionOutput, ExecutionOutputs, OutputGuard};
mod deferred;
mod model;
mod normalize;
mod place;
mod portable;
mod proof_inputs;
mod references;
mod snapshot;
mod trusted_implication;
mod witness;

pub(crate) use assumptions::ExecutionAssumptions;

pub(crate) use snapshot::{common_components, inactive_component};
#[cfg(test)]
pub(crate) use snapshot::owned_snapshot;

pub use bray_symbols::ExecutionProperty;
pub use condition::{ExecutionCondition, ExecutionConditionKind, ExecutionDescriptorKind, ExecutionJoinSite, ExecutionOperands, ExecutionObservationKind};
pub(crate) use condition::{ ExecutionProof, ExecutionProofCache, ExecutionSubstitution, GuardSubstitution, SnapshotSubstitution, ObservationSet, RetainedSnapshots, memoize_condition, memoize_observations};
pub(crate) use proof_inputs::{ExecutionProofInputDomain, NormalizedProofInputs};
pub use declaration::declared_execution_properties;
pub use implication::{
    execution_condition_is_implied, map_execution_condition_references,
    remap_execution_condition_inputs, substitute_execution_condition,
};
pub use call_proof::ExecutionCallProof;
pub use evidence::{ExecutionCallEvidence, UnprovenExecutionCondition};
pub(crate) use evidence::{ExecutionFailureRow, MemoryAccessProof};
pub use deferred::{ExecutionDeferredInvocation, ExecutionDeferredValue};
pub(crate) use deferred::{FrameReportOwner, deferred_selection, deferred_possible};
pub use model::{
    DeclaredExecutionProperty, ExecutionCandidate, ExecutionCandidates,
    ExecutionCertification, ExecutionCleanup, ExecutionCompletionContract,
    ExecutionCompletionDependency, ExecutionDeclaration, ExecutionDependency,
    ExecutionDependencyTarget, ExecutionDomain, ExecutionObligation, ExecutionVerificationFailure,
};
pub(crate) use normalize::{
    condition_literals, construction_condition, expression_condition, expression_place,
    pattern_conditions, pattern_value, selected_call_condition, storage_borrow_identity,
};
pub use normalize::{execution_conditions, predicate_conditions, predicate_conditions_with_inputs};
pub(crate) use place::ExecutionValues;
pub(crate) use place::ExecutionStorageSelection;
pub use place::{ComponentPath, ExecutionPlace, PlaceRoot, ValueName, ValueOrigin};

pub use portable::{
    execution_condition_from_term, execution_condition_from_type_term, execution_condition_term,
};

pub use clause::ExecutionClauseId;

pub(crate) use trusted_implication::trusted_condition_closure;

pub(crate) use witness::{
    AddressDependencies, ExecutionGuarantee, ExecutionWitness, ExecutionWitnesses, rename_witnesses,
};
