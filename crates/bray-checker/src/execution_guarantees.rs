mod clause;
mod condition;
mod declaration;
mod equality;
mod implication;
mod model;
mod normalize;
pub(crate) mod parts;
mod place;
mod portable;
mod solver;
mod statements;

pub use bray_symbols::ExecutionProperty;
pub use condition::{
    ConditionPosition, ExecutionCallResult, ExecutionCallee, ExecutionCondition, ExecutionConditionKind,
    ExecutionDescriptorKind, ExecutionObservationKind,
};
pub use declaration::declared_execution_properties;
pub use equality::compares_nullable_values;
pub use implication::{execution_condition_follows, remap_execution_condition_inputs};
pub use model::{
    DeclaredExecutionProperty, ExecutionDeclaration, ExecutionDomain, ExecutionObligation, ExecutionVerificationFailure,
};
pub(crate) use normalize::{PatternMeaning, array_length, sequence_length};
pub use normalize::{PredicateEntry, predicate_conditions_with_inputs, present_result_condition};
pub(crate) use place::ExecutionValues;
pub use place::{ExecutionPlace, PlaceRoot, ValueName, ValueOrigin};

pub(crate) use portable::{
    ConditionEncoder, OwnerInputs, TrustedArguments, before_call, decode as decode_condition, decode_body_facts,
    decode_completion, decode_references, decode_trusted,
};
pub use portable::{execution_condition_from_term, execution_condition_from_type_term, execution_condition_term};

pub use clause::ExecutionClauseId;
pub use solver::LanguagePredicates;
#[cfg(test)]
pub(crate) use solver::ScalarType;
pub(crate) use solver::{
    Dependence, FactGroups, Facts, Range, Reach, ValueTypes, is_arithmetic, literal_integer, only_type_argument,
};
pub(crate) use statements::Statement;
pub use statements::{denied_predicates, hidden_end};
