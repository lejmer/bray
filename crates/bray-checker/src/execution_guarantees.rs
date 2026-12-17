mod assumptions;
mod call_proof;
mod clause;
mod condition;
mod declaration;
mod deferred;
mod evidence;
mod implication;
mod model;
mod normalize;
mod place;
mod portable;
mod solver;
mod witness;

pub(crate) use assumptions::ExecutionAssumptions;

pub use bray_symbols::ExecutionProperty;
pub use call_proof::ExecutionCallProof;
pub use condition::{
    ExecutionCallResult, ExecutionCondition, ExecutionConditionKind, ExecutionDescriptorKind, ExecutionJoinSite,
    ExecutionObservationKind, ExecutionOperands,
};
pub(crate) use condition::{ExecutionProof, ExecutionProofCache, ExecutionSubstitution};
pub use declaration::declared_execution_properties;
pub use deferred::{ExecutionDeferredInvocation, ExecutionDeferredValue};
pub use evidence::{ExecutionCallEvidence, UnprovenExecutionCondition};
pub use implication::{
    execution_condition_follows, execution_condition_is_implied, map_execution_condition_references,
    remap_execution_condition_inputs, substitute_execution_condition,
};
pub use model::{
    DeclaredExecutionProperty, ExecutionCandidate, ExecutionCleanup, ExecutionCompletionContract,
    ExecutionCompletionDependency, ExecutionDeclaration, ExecutionDependency, ExecutionDependencyTarget,
    ExecutionDomain, ExecutionObligation, ExecutionVerificationFailure,
};
pub(crate) use normalize::{PatternMeaning, array_length, sequence_length};
pub use normalize::{PredicateEntry, predicate_conditions_with_inputs};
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

pub(crate) use witness::{AddressDependencies, ExecutionWitness};
