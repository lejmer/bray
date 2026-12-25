use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols_derive::SemanticValue;

use crate::{GenericOwnerId, GenericSubstitutionId, SemanticIds, SymbolIds, SymbolOrdinal, TrustedCapabilitySymbolId};

/// The result of attempting to prove one semantic predicate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ProofOutcome {
    /// Available semantic evidence establishes the predicate.
    Proven,
    /// Available semantic evidence establishes that the predicate is false.
    Disproven,
    /// Available semantic evidence is insufficient to decide the predicate.
    Unknown,
    /// Earlier recovery prevents a sound proof.
    Recovered,
}

impl ProofOutcome {
    /// Combines ordered obligations using logical conjunction.
    pub const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Disproven, _) | (_, Self::Disproven) => Self::Disproven,
            (Self::Recovered, _) | (_, Self::Recovered) => Self::Recovered,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Proven, Self::Proven) => Self::Proven,
        }
    }
}

/// The exact generic declaration instance whose constraints must hold.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericConstraintObligationKey {
    owner: GenericOwnerId,
    substitution: GenericSubstitutionId,
}

impl GenericConstraintObligationKey {
    /// Creates an obligation for one exact generic declaration instance.
    pub const fn new(owner: GenericOwnerId, substitution: GenericSubstitutionId) -> Self {
        Self { owner, substitution }
    }

    /// Returns the constrained generic declaration.
    pub const fn owner(self) -> GenericOwnerId {
        self.owner
    }

    /// Returns the exact arguments used to instantiate the declaration.
    pub const fn substitution(self) -> GenericSubstitutionId {
        self.substitution
    }
}

/// The checking authority of a predicate, established with its semantic meaning.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub enum PredicateDomain {
    /// An ordinary value condition, which an assertion can check at runtime.
    #[semantic(tag = 1)]
    Value,
    /// A condition about which storage values lie in. The code shows it by itself, and neither an assertion nor trusted
    /// code can establish it.
    #[semantic(tag = 4)]
    Storage,
    /// A trusted obligation requiring caller evidence.
    #[semantic(tag = 2)]
    Trusted,
    /// A compiler-provided execution-context obligation.
    #[semantic(tag = 3)]
    Execution,
}

/// What a type condition states about a type. It follows from the type, and no declaration implements it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub enum TypeCondition {
    /// A value of the type can move to another thread.
    #[semantic(tag = 1)]
    Transferable,
    /// A value of the type holds no borrow and hides nothing that could hold one.
    #[semantic(tag = 2)]
    SelfContained,
    /// A value of the type can end anywhere.
    #[semantic(tag = 3)]
    Disposable,
    /// The target reads, writes and replaces a value of the type in one atomic step.
    #[semantic(tag = 4)]
    Atomic,
    /// The type is an integer type.
    #[semantic(tag = 5)]
    Integer,
}

impl TypeCondition {
    /// Returns the condition that a compiler-known predicate states, if it states one.
    pub const fn of_implementation(hook: bray_compiler_known::ImplementationHook) -> Option<Self> {
        match hook {
            bray_compiler_known::ImplementationHook::TransferableCondition => Some(Self::Transferable),
            bray_compiler_known::ImplementationHook::SelfContainedCondition => Some(Self::SelfContained),
            bray_compiler_known::ImplementationHook::DisposableCondition => Some(Self::Disposable),
            bray_compiler_known::ImplementationHook::AtomicCondition => Some(Self::Atomic),
            bray_compiler_known::ImplementationHook::IntegerCondition => Some(Self::Integer),
            _ => None,
        }
    }

    /// Returns the name of the predicate that states the condition.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Transferable => "transferable",
            Self::SelfContained => "self_contained",
            Self::Disposable => "disposable",
            Self::Atomic => "atomic",
            Self::Integer => "integer",
        }
    }

    /// Whether the condition is about how the target represents a value, instead of what the value contains.
    pub const fn is_about_representation(self) -> bool {
        matches!(self, Self::Atomic | Self::Integer)
    }
}

impl bray_diagnostics::DiagnosticNameSource for TypeCondition {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.name())
    }
}

/// A checked source-independent semantic predicate summary.
///
/// The full source-shaped checked expression remains owned by `bray-bound-tree`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct PredicateSemanticSummary<I: SemanticIds = SymbolIds> {
    condition: Option<I::ConstantTerm>,
    domain: PredicateDomain,
    /// The explicit message of an asserted entry, when the entry is asserted. A failed check
    /// without one names the condition, which only its report renders.
    assertion: Option<Option<I::ConstantValue>>,
}

impl<I: SemanticIds> Default for PredicateSemanticSummary<I> {
    fn default() -> Self {
        Self::new()
    }
}

impl<I: SemanticIds> PredicateSemanticSummary<I> {
    /// Creates a checked predicate summary.
    pub const fn new() -> Self {
        Self {
            condition: None,
            domain: PredicateDomain::Value,
            assertion: None,
        }
    }

    /// Retains whether a contract entry is asserted, as `Some` with the explicit string literal
    /// that its failed runtime check reports, if it has one.
    ///
    /// The assertion changes how the entry may be satisfied, not its condition.
    pub const fn with_assertion(mut self, assertion: Option<Option<I::ConstantValue>>) -> Self {
        self.assertion = assertion;

        self
    }

    /// Returns the explicit message, if any, when this contract entry is asserted.
    pub const fn assertion(self) -> Option<Option<I::ConstantValue>> {
        self.assertion
    }

    /// Retains checked predicate meaning and its checking domain.
    pub const fn with_condition(mut self, condition: Option<I::ConstantTerm>, domain: PredicateDomain) -> Self {
        self.condition = condition;
        self.domain = domain;

        self
    }

    /// Returns bounded predicate meaning in receiver-first callable argument order.
    pub const fn condition(self) -> Option<I::ConstantTerm> {
        self.condition
    }

    /// Returns the established checking authority.
    pub const fn domain(self) -> PredicateDomain {
        self.domain
    }

    /// Whether satisfying this predicate requires trusted caller evidence.
    pub const fn is_trusted(self) -> bool {
        matches!(self.domain, PredicateDomain::Trusted)
    }

    /// Whether an unproved requirement needs runtime evaluation. Only an asserted entry does.
    pub const fn requires_runtime_check(self) -> bool {
        self.assertion.is_some()
    }
}

impl PredicateSemanticSummary {
    /// Returns a direct execution-lane requirement that ordinary body-effect inference can propagate.
    pub fn execution_requirement(
        self,
        values: &crate::SemanticValueStore,
        symbols: &crate::AvailableCompilerKnownSymbols,
    ) -> Option<crate::CallableExecutionRequirement> {
        let mut term = self.condition?;

        loop {
            let data = values.constant_term_data(term);

            match data {
                crate::ConstantTermData::Typed { term: inner, .. } => term = *inner,
                crate::ConstantTermData::PredicateCall { predicate, .. }
                    if symbols
                        .symbol_implementation(predicate.definition().into_any())
                        .is_some_and(bray_compiler_known::ImplementationHook::is_execution_requirement) =>
                {
                    return Some(crate::CallableExecutionRequirement::new(predicate.definition().into_any()));
                }
                _ => return None,
            }
        }
    }
}

/// Source-independent meaning of one checked generic constraint.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedConstraintKind<I: SemanticIds = SymbolIds> {
    /// A constant predicate that must evaluate to true.
    #[semantic(tag = 1)]
    Predicate(PredicateSemanticSummary<I>),
    /// A subject type that must satisfy an exact applied trait.
    #[semantic(tag = 2)]
    TraitSatisfaction {
        /// The implementation-eligible subject type.
        subject: I::Ty,
        /// The required applied trait.
        application: I::TraitApplication,
    },
    /// Two type expressions that must resolve to the same semantic type.
    #[semantic(tag = 3)]
    TypeEquality {
        /// The left type.
        left: I::Ty,
        /// The right type.
        right: I::Ty,
    },
    /// A type condition that must hold for a subject type.
    #[semantic(tag = 4)]
    Condition {
        /// What must be true of the subject.
        condition: TypeCondition,
        /// The type that the condition is about.
        subject: I::Ty,
    },
}

/// One checked generic constraint in declaration order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Behavior)]
pub struct CheckedConstraint<I: SemanticIds = SymbolIds> {
    ordinal: SymbolOrdinal,
    kind: CheckedConstraintKind<I>,
}

impl<I: SemanticIds> CheckedConstraint<I> {
    /// Creates a checked generic constraint.
    pub const fn new(ordinal: SymbolOrdinal, predicate: PredicateSemanticSummary<I>) -> Self {
        Self {
            ordinal,
            kind: CheckedConstraintKind::Predicate(predicate),
        }
    }

    /// Creates a checked constraint that says what `kind` says.
    pub const fn from_kind(ordinal: SymbolOrdinal, kind: CheckedConstraintKind<I>) -> Self {
        Self { ordinal, kind }
    }

    /// Creates a checked trait-satisfaction constraint.
    pub const fn trait_satisfaction(ordinal: SymbolOrdinal, subject: I::Ty, application: I::TraitApplication) -> Self {
        Self {
            ordinal,
            kind: CheckedConstraintKind::TraitSatisfaction { subject, application },
        }
    }

    /// Creates a checked type-equality constraint.
    pub const fn type_equality(ordinal: SymbolOrdinal, left: I::Ty, right: I::Ty) -> Self {
        Self {
            ordinal,
            kind: CheckedConstraintKind::TypeEquality { left, right },
        }
    }

    /// Creates a checked type-condition constraint.
    pub const fn condition(ordinal: SymbolOrdinal, condition: TypeCondition, subject: I::Ty) -> Self {
        Self {
            ordinal,
            kind: CheckedConstraintKind::Condition { condition, subject },
        }
    }

    /// Returns the stable declaration-order position within the owning constraint list.
    pub const fn ordinal(self) -> SymbolOrdinal {
        self.ordinal
    }

    /// Returns the checked predicate meaning.
    pub const fn kind(self) -> CheckedConstraintKind<I> {
        self.kind
    }

    /// Returns predicate meaning when this is a constant predicate constraint.
    pub const fn predicate(self) -> Option<PredicateSemanticSummary<I>> {
        match self.kind {
            CheckedConstraintKind::Predicate(predicate) => Some(predicate),
            CheckedConstraintKind::TraitSatisfaction { .. }
            | CheckedConstraintKind::TypeEquality { .. }
            | CheckedConstraintKind::Condition { .. } => None,
        }
    }

    /// Returns the subject and application when this is a trait-satisfaction constraint.
    pub const fn trait_satisfaction_requirement(self) -> Option<(I::Ty, I::TraitApplication)> {
        match self.kind {
            CheckedConstraintKind::TraitSatisfaction { subject, application } => Some((subject, application)),
            CheckedConstraintKind::Predicate(_)
            | CheckedConstraintKind::TypeEquality { .. }
            | CheckedConstraintKind::Condition { .. } => None,
        }
    }

    /// Returns both sides when this is a type-equality constraint.
    pub const fn type_equality_requirement(self) -> Option<(I::Ty, I::Ty)> {
        match self.kind {
            CheckedConstraintKind::TypeEquality { left, right } => Some((left, right)),
            CheckedConstraintKind::Predicate(_)
            | CheckedConstraintKind::TraitSatisfaction { .. }
            | CheckedConstraintKind::Condition { .. } => None,
        }
    }

    /// Returns the condition and its subject when this is a type-condition constraint.
    pub const fn condition_requirement(self) -> Option<(TypeCondition, I::Ty)> {
        match self.kind {
            CheckedConstraintKind::Condition { condition, subject } => Some((condition, subject)),
            CheckedConstraintKind::Predicate(_)
            | CheckedConstraintKind::TraitSatisfaction { .. }
            | CheckedConstraintKind::TypeEquality { .. } => None,
        }
    }
}

/// Ordered checked constraints owned by one generic declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericConstraintSet {
    constraints: Arc<[CheckedConstraint]>,
}

impl GenericConstraintSet {
    /// Creates a checked constraint set in canonical declaration order.
    pub fn new(constraints: impl IntoIterator<Item = CheckedConstraint>) -> Self {
        Self { constraints: shared_slice(constraints) }
    }

    /// Returns checked constraints in declaration order.
    pub fn constraints(&self) -> &[CheckedConstraint] {
        &self.constraints
    }
}

/// The semantic role of one checked callable contract predicate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableContractClauseKind {
    /// A precondition required at the call boundary.
    #[semantic(tag = 1)]
    Requires,
    /// A postcondition established by successful completion.
    #[semantic(tag = 2)]
    Ensures,
    /// A static predicate required while selecting or instantiating the callable.
    #[semantic(tag = 3)]
    Static,
}

/// The checked meaning carried by one callable contract clause.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableContractClauseValue<I: SemanticIds = SymbolIds> {
    /// A predicate expression checked in the clause's contract context.
    #[semantic(tag = 1)]
    Predicate(PredicateSemanticSummary<I>),
    /// A subject type that must satisfy an exact applied trait.
    #[semantic(tag = 2)]
    TraitSatisfaction {
        /// The implementation-eligible subject type.
        subject: I::Ty,
        /// The required applied trait.
        application: I::TraitApplication,
    },
}

/// One checked callable contract clause.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableContractClause<I: SemanticIds = SymbolIds> {
    ordinal: SymbolOrdinal,
    kind: CallableContractClauseKind,
    value: CallableContractClauseValue<I>,
}

impl<I: SemanticIds> CallableContractClause<I> {
    /// Creates one checked callable contract clause.
    pub const fn new(
        ordinal: SymbolOrdinal,
        kind: CallableContractClauseKind,
        predicate: PredicateSemanticSummary<I>,
    ) -> Self {
        Self {
            ordinal,
            kind,
            value: CallableContractClauseValue::Predicate(predicate),
        }
    }

    /// Creates one checked static trait-satisfaction constraint.
    pub const fn trait_satisfaction(ordinal: SymbolOrdinal, subject: I::Ty, application: I::TraitApplication) -> Self {
        Self {
            ordinal,
            kind: CallableContractClauseKind::Static,
            value: CallableContractClauseValue::TraitSatisfaction { subject, application },
        }
    }

    /// Returns the stable declaration-order position within the owning contract list.
    pub const fn ordinal(self) -> SymbolOrdinal {
        self.ordinal
    }

    /// Returns the semantic clause role.
    pub const fn kind(self) -> CallableContractClauseKind {
        self.kind
    }

    /// Returns the checked clause meaning.
    pub const fn value(self) -> CallableContractClauseValue<I> {
        self.value
    }

    /// Returns predicate meaning when this clause contains a predicate expression.
    pub const fn predicate(self) -> Option<PredicateSemanticSummary<I>> {
        match self.value {
            CallableContractClauseValue::Predicate(predicate) => Some(predicate),
            CallableContractClauseValue::TraitSatisfaction { .. } => None,
        }
    }

    /// Returns the subject and application for a trait-satisfaction constraint.
    pub const fn trait_satisfaction_requirement(self) -> Option<(I::Ty, I::TraitApplication)> {
        match self.value {
            CallableContractClauseValue::TraitSatisfaction { subject, application } => Some((subject, application)),
            CallableContractClauseValue::Predicate(_) => None,
        }
    }
}

/// One trusted capability named by a callable `uses` clause.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct TrustedCapabilityRequirement<I: SemanticIds = SymbolIds> {
    ordinal: SymbolOrdinal,
    capability: I::Symbol<TrustedCapabilitySymbolId>,
}

impl<I: SemanticIds> TrustedCapabilityRequirement<I> {
    /// Creates a checked trusted-capability requirement.
    pub const fn new(ordinal: SymbolOrdinal, capability: I::Symbol<TrustedCapabilitySymbolId>) -> Self {
        Self { ordinal, capability }
    }

    /// Returns the stable declaration-order position within the owning capability list.
    pub const fn ordinal(&self) -> SymbolOrdinal {
        self.ordinal
    }

    /// Returns the exact resolved capability declaration.
    pub const fn capability(&self) -> &I::Symbol<TrustedCapabilitySymbolId> {
        &self.capability
    }
}

/// Checked callable contracts, trusted obligations, and portable dependencies.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Behavior, check = validate)]
pub struct CallableContractSet<I: SemanticIds = SymbolIds> {
    execution_contract: super::CallableExecutionContract<I>,
    invocation_preconditions: Arc<[CallableContractClause<I>]>,
    static_constraints: Arc<[CallableContractClause<I>]>,
    normal_completion_postconditions: Arc<[CallableContractClause<I>]>,
    phase_behaviors: super::CallablePhaseBehaviors<I>,
}

impl<I: SemanticIds> CallableContractSet<I> {
    /// Creates a checked callable contract with explicit invocation and completion phases.
    pub fn new(
        clauses: impl IntoIterator<Item = CallableContractClause<I>>,
        invocation_behavior: super::CallablePhaseBehavior<I>,
        deferred_execution_behavior: Option<super::CallablePhaseBehavior<I>>,
    ) -> Self {
        let mut invocation_preconditions = Vec::new();
        let mut static_constraints = Vec::new();
        let mut normal_completion_postconditions = Vec::new();

        for clause in clauses {
            match clause.kind() {
                CallableContractClauseKind::Requires => invocation_preconditions.push(clause),
                CallableContractClauseKind::Ensures => {
                    normal_completion_postconditions.push(clause);
                }
                CallableContractClauseKind::Static => static_constraints.push(clause),
            }
        }

        let phase_behaviors = match deferred_execution_behavior {
            Some(deferred) => super::CallablePhaseBehaviors::asynchronous(invocation_behavior, deferred),
            None => super::CallablePhaseBehaviors::synchronous(invocation_behavior),
        };

        let phase_behaviors = phase_behaviors.with_predicates(
            invocation_preconditions.iter().filter_map(|clause| clause.predicate()),
            normal_completion_postconditions.iter().filter_map(|clause| clause.predicate()),
        );

        Self {
            invocation_preconditions: shared_slice(invocation_preconditions),
            execution_contract: Default::default(),
            static_constraints: shared_slice(static_constraints),
            normal_completion_postconditions: shared_slice(normal_completion_postconditions),
            phase_behaviors,
        }
    }

    /// Checks that every clause has the role of its list and the phases retain exactly the declared predicates.
    fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        let clauses = [
            (&self.invocation_preconditions, CallableContractClauseKind::Requires),
            (&self.static_constraints, CallableContractClauseKind::Static),
            (&self.normal_completion_postconditions, CallableContractClauseKind::Ensures),
        ];

        let predicates = |clauses: &[CallableContractClause<I>]| {
            clauses.iter().filter_map(|clause| clause.predicate()).collect::<Vec<_>>()
        };

        if !clauses
            .iter()
            .all(|(clauses, kind)| clauses.iter().all(|clause| clause.kind == *kind))
        {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ContractClauseRole);
        }

        if self.phase_behaviors
            != self.phase_behaviors.clone().with_predicates(
                predicates(&self.invocation_preconditions),
                predicates(&self.normal_completion_postconditions),
            )
        {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ContractPhasePredicates);
        }

        Ok(())
    }

    /// Replaces the conditional execution promises of the phase that runs the callable body.
    pub fn with_execution_promises(
        mut self,
        promises: impl IntoIterator<Item = super::CallableExecutionPromise<I>>,
    ) -> Self {
        self.phase_behaviors = self.phase_behaviors.with_execution_promises(promises);

        self
    }

    /// Attaches normalized execution domains and their checked evidence.
    pub fn with_execution_contract(mut self, contract: super::CallableExecutionContract<I>) -> Self {
        self.execution_contract = contract;

        self
    }

    /// Returns normalized execution domains and their checked evidence.
    pub const fn execution_contract(&self) -> &super::CallableExecutionContract<I> {
        &self.execution_contract
    }

    /// Returns preconditions checked before callable invocation.
    pub fn invocation_preconditions(&self) -> &[CallableContractClause<I>] {
        &self.invocation_preconditions
    }

    /// Returns constraints checked while selecting or instantiating the callable.
    pub fn static_constraints(&self) -> &[CallableContractClause<I>] {
        &self.static_constraints
    }

    /// Returns postconditions established exclusively after normal completion.
    pub fn normal_completion_postconditions(&self) -> &[CallableContractClause<I>] {
        &self.normal_completion_postconditions
    }

    /// Returns behavior incurred while invoking the callable.
    pub fn invocation_behavior(&self) -> &super::CallablePhaseBehavior<I> {
        self.phase_behaviors.invocation()
    }

    /// Returns behavior retained by an async future until direct await or task execution.
    ///
    /// Starting the future transfers this contract unchanged to the produced task.
    pub fn deferred_execution_behavior(&self) -> Option<&super::CallablePhaseBehavior<I>> {
        self.phase_behaviors.deferred_execution()
    }

    /// Returns behavior for every callable execution phase.
    pub const fn phase_behaviors(&self) -> &super::CallablePhaseBehaviors<I> {
        &self.phase_behaviors
    }
}

/// The checked declaration state of a predicate symbol.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub enum PredicateDefinitionState<I: SemanticIds = SymbolIds> {
    /// A checked predicate meaning is available.
    #[semantic(tag = 1)]
    Defined(PredicateSemanticSummary<I>),
    /// A trait member requires a definition from an implementation.
    #[semantic(tag = 2)]
    Required,
    /// The trusted declaration intentionally hides its implementation.
    #[semantic(tag = 3)]
    OpaqueTrusted,
    /// Checking failed and diagnostics are retained by the query result.
    #[semantic(tag = 4)]
    Error,
}

#[cfg(test)]
mod tests {
    use super::{
        CallableContractClause, CallableContractClauseKind, CallableContractSet, GenericConstraintSet,
        PredicateDefinitionState, PredicateSemanticSummary, ProofOutcome,
    };
    use crate::{CallablePhaseBehavior, SymbolOrdinal};

    #[test]
    fn empty_constraint_sets_are_stable() {
        let constraints = GenericConstraintSet::new([]);

        assert!(constraints.constraints().is_empty());
    }

    #[test]
    fn predicate_proofs_combine_as_conjunctions() {
        assert_eq!(ProofOutcome::Proven.and(ProofOutcome::Proven), ProofOutcome::Proven);

        assert_eq!(ProofOutcome::Proven.and(ProofOutcome::Unknown), ProofOutcome::Unknown);

        assert_eq!(ProofOutcome::Unknown.and(ProofOutcome::Recovered), ProofOutcome::Recovered);

        assert_eq!(ProofOutcome::Recovered.and(ProofOutcome::Disproven), ProofOutcome::Disproven);
    }

    #[test]
    fn predicate_values_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<CallableContractSet>();
        assert_send_sync::<PredicateDefinitionState>();
    }

    #[test]
    fn callable_contracts_separate_invocation_and_normal_completion() {
        let predicate: PredicateSemanticSummary = PredicateSemanticSummary::new();

        let behavior = CallablePhaseBehavior::empty();

        let contract = CallableContractSet::new(
            [
                CallableContractClause::new(SymbolOrdinal::new(0), CallableContractClauseKind::Requires, predicate),
                CallableContractClause::new(SymbolOrdinal::new(1), CallableContractClauseKind::Ensures, predicate),
            ],
            CallablePhaseBehavior::empty(),
            Some(behavior),
        );

        assert_eq!(contract.invocation_preconditions().len(), 1);
        assert_eq!(contract.normal_completion_postconditions().len(), 1);

        assert_eq!(contract.invocation_behavior().predicate_requirements(), [predicate]);

        assert!(contract.invocation_behavior().predicate_guarantees().is_empty());

        assert_eq!(
            contract
                .deferred_execution_behavior()
                .expect("async body phase")
                .predicate_guarantees(),
            [predicate],
        );

        assert_eq!(
            contract.deferred_execution_behavior().map(CallablePhaseBehavior::may_unwind),
            Some(true)
        );
    }
    #[test]
    fn asserted_requirements_control_invocation_failure_without_changing_deferred_execution() {
        for (domain, asserted) in [
            (super::PredicateDomain::Value, false),
            (super::PredicateDomain::Value, true),
            (super::PredicateDomain::Storage, false),
            (super::PredicateDomain::Trusted, false),
            (super::PredicateDomain::Execution, false),
        ] {
            let predicate: PredicateSemanticSummary = PredicateSemanticSummary::new()
                .with_condition(None, domain)
                .with_assertion(asserted.then_some(None));

            for asynchronous in [false, true] {
                let phase = CallablePhaseBehavior::empty().with_may_unwind(false);

                let phases = if asynchronous {
                    crate::CallablePhaseBehaviors::asynchronous(phase.clone(), phase)
                } else {
                    crate::CallablePhaseBehaviors::synchronous(phase)
                }
                .with_predicates([predicate], []);

                assert_eq!(phases.invocation().has_runtime_requirements(), asserted);

                assert!(!phases.invocation().may_unwind());

                assert_eq!(predicate.is_trusted(), domain == super::PredicateDomain::Trusted);

                assert!(phases.deferred_execution().is_none_or(|body| !body.may_unwind()));

                assert_eq!(phases.invocation().predicate_requirements(), [predicate]);
            }
        }
    }
}
