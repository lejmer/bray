//! Semantic checking for bound Bray programs.

#![forbid(unsafe_code)]

mod asynchronous;
mod atomic;
mod behavior;
mod constant;
mod context;
mod diagnostic;
mod execution_guarantees;
pub mod flow;
mod lifecycle;
mod memory;
mod outcome;
pub use portable_condition::portable_condition;
pub use predicate::predicate_block_diagnostics;
pub use storage::{closed_type_is_copyable, takes_place_value, type_is_copyable, type_is_copyable_in_context};
pub use typing::numeric::{normalize_numeric_phase_requirements, normalize_numeric_requirements};
mod portable_condition;
mod predicate;
mod representation;
pub use representation::representation_type_for_context;
mod semantic_context;
mod service;
mod storage;
pub use storage::{
    ArgumentChange, MisalignedBorrow, argument_change_diagnostics, escaping_borrow_diagnostics,
    hidden_callable_store_diagnostics, incomplete_end_diagnostics, kept_value_diagnostics,
    misaligned_borrow_diagnostics, mutual_borrow_diagnostics, projected_storage_type, rejected_access_diagnostics,
    terminal_breach_diagnostics, unfinished_end_diagnostics, unrestored_move_diagnostics,
};
mod target;
mod trusted_contracts;
mod typing;
mod unit;

pub use trusted_contracts::PredicateConditionInput;
#[cfg(test)]
mod test_support;

pub use asynchronous::plan_storage_cleanup;
pub use atomic::atomic_target_representation;
pub(crate) use constant::ConstantLiteralError;
pub use constant::{
    CheckedConstantTerms, CheckedConstantTermsBuildError, ConstantCallContract, ConstantCallRequest,
    ConstantCallResolution, ConstantCallResolver, ConstantCallTarget, ConstantContractEntry, ConstantEvaluationLimits,
    ConstantEvaluationUsage, ConstantForm, ConstantMemoryLayout, ConstantReferenceResolution, ConstantSpelling,
    ConstantTemplateResolver, ConstantTermInput, EvaluatedConstantCall, TemplateSource, constant_cycle_diagnostic,
    constant_eligibility_diagnostic, contract_argument_names, evaluate_constant_call,
    evaluate_constant_definition_template, evaluate_constant_expression_template, evaluate_constant_intrinsic,
    evaluate_constant_layout_intrinsic, evaluate_constant_term, evaluate_generic_constraint_template,
    evaluate_static_initializer_template, fold_machine_integer_binary, fold_machine_integer_truncate,
    fold_machine_integer_unary, resolve_callable_signature_template, resolve_trait_application_template,
    resolve_type_expression_template,
};
pub use context::{
    CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource,
    GenericConstraintScope, ImplementationHookResolution,
};
pub use diagnostic::{
    declaration_path, diagnostic_borrow_kind, diagnostic_declaration_path, diagnostic_generic_argument,
    diagnostic_generic_parameter, diagnostic_type, diagnostic_type_within, is_default_storage,
};
pub(crate) use execution_guarantees::PlaceRoot;
pub use execution_guarantees::{
    ExecutionClauseId, ExecutionCondition, ExecutionConditionKind, ExecutionDeclaration, ExecutionDomain,
    ExecutionObligation, ExecutionPlace, ExecutionProperty, ExecutionVerificationFailure, PredicateEntry, ValueName,
    ValueOrigin, compares_nullable_values, declared_execution_properties, execution_condition_follows,
    execution_condition_from_term, execution_condition_from_type_term, execution_condition_term, hidden_end,
    predicate_conditions_with_inputs, present_result_condition, remap_execution_condition_inputs,
};
pub use lifecycle::{
    LifecycleSelectionContext, declared_execution_requirements, invocation_execution_requirements,
    select_lifecycle_action,
};
pub use outcome::CheckerOutcome;
pub use semantic_context::{DeclaredUnitContext, SemanticUnitContext, semantic_unit_context};
pub use service::{
    BodyBehaviorCollector, ConstantChecker, DefaultBodyBehaviorCollector, DefaultConstantChecker,
    DefaultExpressionSemanticChecker, DefaultMemoryOperationChecker, DefaultPatternChecker, DefaultSemanticSelector,
    DefaultStoragePlanner, DefaultTargetValidityChecker, ExpressionSemanticChecker, MemoryOperationChecker,
    PatternChecker, SemanticSelector, StoragePlanner, TargetValidityChecker,
};
pub use target::{
    TargetAbiValue, TargetAggregateAbi, TargetCallableAbiRequirement, TargetValidity, TargetValidityContext,
    TargetValidityRequest, TargetValidityRequirement,
};
pub use typing::expression::{
    ExpressionCheckInput, NestedCallableEvidence, VariableOrder, VariableSource, VariableTypes,
    active_constraint_evidence, call_result, check_generic_arguments, constrains_implementing_type, constraint_follows,
    declared_constraint_outcome, generic_constraint_outcome,
};
pub use typing::generator::generator_observations;
pub use typing::inference::{ExpressionTypeEvidence, ExpressionTypeExpectation, ExpressionTypeInput};
pub use typing::normalization::{TypeNormalizer, normalize_callable_signature, normalize_type_valued_members};
pub use typing::pattern::{
    GuardConstantEvidence, PatternCheckInput, PatternConstantEvidence, PatternSource, PatternSubjectType,
};
pub use typing::representation::{
    DeclaredStorageMember, DeclaredTypeDefinition, DeclaredUnionVariant, RepresentationIntegerType, StoredParts,
    TypeRepresentationContext, check_declared_type_representation, invalid_stored_type_diagnostic, stored_type_problem,
};
pub(crate) use typing::selection::{
    CallableCandidate, CallableCandidateState, CallableSelectionRequest, ReceiverSelection,
};
pub use typing::selection::{
    CandidateSelection, CompilerKnownOperationEvidence, ConstructionInputSurface, ImplementationSelectionEvidence,
    IterationSourceCandidate, IterationSourceSelectionRequest, OperationCandidate, OperationCandidateState,
    OperationSelectionRequest, ReceiverCapability, SelectionFailure, built_in_conversion_plan,
    built_in_conversion_plan_for_context, built_in_operator_supported, callable_contract_conversion_is_valid,
    compiler_known_operation_role, composite_conversion_children, construction_input_expectations,
    conversion_hides_end, integer_input_limits, integer_operator_requirements, is_built_in_conversion,
};
pub(crate) use unit::CheckerUnitRoot;
pub use unit::CheckerUnitView;
