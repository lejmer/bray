use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_symbols::{
    AnySymbolId, CurrentRunCancellation, LifecycleObligationKind, SemanticIds, SemanticValue, SymbolIds, SymbolKind,
    SymbolOrdinal,
};

use super::{CheckedTemplateNodeId, CheckedTemplateOperation};

/// The declaration-owned semantic behavior represented by a checked template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateKind {
    /// A parameter, field, or payload runtime default.
    #[semantic(tag = 1)]
    RuntimeDefault,
    /// A compile-time constant definition.
    #[semantic(tag = 2)]
    ConstantDefinition,
    /// A product-static constant initializer.
    #[semantic(tag = 7)]
    ProductStaticInitializer,
    /// An exact-thread static constant initializer.
    #[semantic(tag = 8)]
    ThreadLocalStaticInitializer,
    /// A reusable predicate definition.
    #[semantic(tag = 3)]
    PredicateDefinition,
    /// A generic declaration constraint.
    #[semantic(tag = 4)]
    GenericConstraint,
    /// A callable precondition, postcondition, or static contract clause.
    #[semantic(tag = 5)]
    CallableContract,
    /// A checked const-callable body retained for cross-package evaluation.
    #[semantic(tag = 6)]
    ConstantCallableBody,
}

impl CheckedTemplateKind {
    /// Returns whether this template category can be owned by the supplied declaration kind.
    pub const fn accepts_owner(self, owner: SymbolKind) -> bool {
        match self {
            Self::RuntimeDefault => matches!(
                owner,
                SymbolKind::CallableParameterDefaultProvider
                    | SymbolKind::StructFieldDefaultProvider
                    | SymbolKind::UnionPayloadDefaultProvider
            ),
            Self::ConstantDefinition => matches!(
                owner,
                SymbolKind::Constant | SymbolKind::TraitConstantMember | SymbolKind::TraitConstantFulfillment
            ),
            Self::ProductStaticInitializer | Self::ThreadLocalStaticInitializer => {
                matches!(owner, SymbolKind::Static)
            }
            Self::PredicateDefinition => matches!(
                owner,
                SymbolKind::Predicate | SymbolKind::TraitPredicateMember | SymbolKind::TraitPredicateFulfillment
            ),
            Self::GenericConstraint => owner.can_be_source_declared(),
            Self::CallableContract => matches!(owner, SymbolKind::CallableContract) || owner.is_callable(),
            Self::ConstantCallableBody => owner.is_callable(),
        }
    }
}

/// The closed role of one explicit checked-template input.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateInputKind<I: SemanticIds = SymbolIds> {
    /// A generic type parameter.
    #[semantic(tag = 1)]
    GenericType(I::Symbol<AnySymbolId>),
    /// A generic constant parameter.
    #[semantic(tag = 2)]
    GenericConstant(I::Symbol<AnySymbolId>),
    /// The receiver accepted by a declaration-owned provider.
    #[semantic(tag = 3)]
    Receiver,
    /// A callable parameter addressed by declaration-stable ordinal.
    #[semantic(tag = 4)]
    Parameter(SymbolOrdinal),
    /// The result visible while checking a postcondition.
    #[semantic(tag = 5)]
    PostconditionResult,
}

/// One typed contextual or generic input declared by a checked template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateInput<I: SemanticIds = SymbolIds> {
    kind: CheckedTemplateInputKind<I>,
    ty: I::Ty,
    state_output: Option<CheckedTemplateNodeId>,
}

impl<I: SemanticIds> CheckedTemplateInput<I> {
    /// Creates an explicit typed template input.
    pub const fn new(kind: CheckedTemplateInputKind<I>, ty: I::Ty) -> Self {
        Self { kind, ty, state_output: None }
    }

    /// Retains the final value of a formal mutable referent interpreted as a value snapshot.
    pub const fn with_state_output(mut self, output: Option<CheckedTemplateNodeId>) -> Self {
        self.state_output = output;

        self
    }

    /// Returns the final value of this mutable input frame, when present.
    pub const fn state_output(&self) -> Option<CheckedTemplateNodeId> {
        self.state_output
    }

    /// Returns the input's stable semantic role.
    pub const fn kind(&self) -> &CheckedTemplateInputKind<I> {
        &self.kind
    }

    /// Returns the checked input type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }
}

macro_rules! define_stable_requirement {
    ($name:ident, $documentation:literal) => {
        #[doc = $documentation]
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
        pub struct $name<I: SemanticIds = SymbolIds>(I::Symbol<AnySymbolId>);

        impl<I: SemanticIds> $name<I> {
            /// Creates a requirement from its declaration.
            pub const fn new(declaration: I::Symbol<AnySymbolId>) -> Self {
                Self(declaration)
            }

            /// Returns the required declaration's identity.
            pub const fn declaration(&self) -> &I::Symbol<AnySymbolId> {
                &self.0
            }
        }
    };
}

define_stable_requirement!(
    CheckedTemplateEffect,
    "One checked effect required or produced while evaluating a template."
);
define_stable_requirement!(
    CheckedTemplateCapability,
    "One checked capability required while evaluating a template."
);
define_stable_requirement!(
    CheckedTemplateTrustedObligation,
    "One checked trusted obligation retained by a template."
);
define_stable_requirement!(
    CheckedTemplateExecutionRequirement,
    "One checked execution-lane predicate required while evaluating a template."
);

/// Execution-context behavior retained by a checked template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateExecution<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    properties: Arc<[bray_symbols::ExecutionProperty]>,
    constant_eligible: bool,
    may_unwind: bool,
    #[semantic(set)]
    requirements: Arc<[CheckedTemplateExecutionRequirement<I>]>,
    current_run_cancellation: CurrentRunCancellation,
}

impl<I: SemanticIds> CheckedTemplateExecution<I> {
    /// Creates normalized execution-context behavior.
    pub fn new(
        requirements: impl IntoIterator<Item = CheckedTemplateExecutionRequirement<I>>,
        current_run_cancellation: CurrentRunCancellation,
    ) -> Self {
        Self {
            properties: Arc::from([]),
            constant_eligible: false,
            may_unwind: true,
            requirements: sorted_unique_shared_slice(requirements),
            current_run_cancellation,
        }
    }

    /// Retains universal execution proofs established by the owning analysis.
    pub fn with_certification(
        mut self,
        properties: impl IntoIterator<Item = bray_symbols::ExecutionProperty>,
        constant_eligible: bool,
        may_unwind: bool,
    ) -> Self {
        self.properties = sorted_unique_shared_slice(properties);
        self.constant_eligible = constant_eligible;
        self.may_unwind = may_unwind;

        self
    }

    /// Returns certified ordinary execution properties in semantic-set order.
    pub fn properties(&self) -> &[bray_symbols::ExecutionProperty] {
        &self.properties
    }

    /// Whether the owning analysis established the stricter constant-evaluation restrictions.
    pub const fn constant_eligible(&self) -> bool {
        self.constant_eligible
    }

    /// Whether evaluation can propagate panic or cancellation.
    pub const fn may_unwind(&self) -> bool {
        self.may_unwind
    }

    /// Returns execution-lane requirements in canonical semantic-set order.
    pub fn requirements(&self) -> &[CheckedTemplateExecutionRequirement<I>] {
        &self.requirements
    }

    /// Returns whether evaluation can enter cancellation for its current run.
    pub const fn current_run_cancellation(&self) -> CurrentRunCancellation {
        self.current_run_cancellation
    }
}
define_stable_requirement!(
    CheckedTemplateWitness,
    "One selected implementation required by a checked template."
);

/// Portable checked behavior retained at a declaration boundary.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateBehavior<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    effects: Arc<[CheckedTemplateEffect<I>]>,
    #[semantic(set)]
    capabilities: Arc<[CheckedTemplateCapability<I>]>,
    #[semantic(set)]
    trusted_obligations: Arc<[CheckedTemplateTrustedObligation<I>]>,
    execution: CheckedTemplateExecution<I>,
    #[semantic(set)]
    lifecycle_obligations: Arc<[LifecycleObligationKind]>,
    dependency_contract: I::DependencyContract,
    result_dependencies: I::DependencyContract,
    #[semantic(set)]
    witnesses: Arc<[CheckedTemplateWitness<I>]>,
}

impl<I: SemanticIds> CheckedTemplateBehavior<I> {
    /// Creates portable behavior as canonical sorted semantic sets.
    #[expect(
        clippy::too_many_arguments,
        reason = "portable behavior retains independent effects, authority, lifecycle and dependency sets"
    )]
    pub fn new(
        effects: impl IntoIterator<Item = CheckedTemplateEffect<I>>,
        capabilities: impl IntoIterator<Item = CheckedTemplateCapability<I>>,
        trusted_obligations: impl IntoIterator<Item = CheckedTemplateTrustedObligation<I>>,
        execution: CheckedTemplateExecution<I>,
        lifecycle_obligations: impl IntoIterator<Item = LifecycleObligationKind>,
        dependency_contract: I::DependencyContract,
        result_dependencies: I::DependencyContract,
        witnesses: impl IntoIterator<Item = CheckedTemplateWitness<I>>,
    ) -> Self {
        Self {
            effects: sorted_unique_shared_slice(effects),
            capabilities: sorted_unique_shared_slice(capabilities),
            trusted_obligations: sorted_unique_shared_slice(trusted_obligations),
            execution,
            lifecycle_obligations: sorted_unique_shared_slice(lifecycle_obligations),
            dependency_contract,
            result_dependencies,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns the complete checked execution behavior of this template.
    pub const fn execution(&self) -> &CheckedTemplateExecution<I> {
        &self.execution
    }

    /// Returns checked effects in canonical semantic-set order.
    pub fn effects(&self) -> &[CheckedTemplateEffect<I>] {
        &self.effects
    }

    /// Returns checked capabilities in canonical semantic-set order.
    pub fn capabilities(&self) -> &[CheckedTemplateCapability<I>] {
        &self.capabilities
    }

    /// Returns trusted obligations in canonical semantic-set order.
    pub fn trusted_obligations(&self) -> &[CheckedTemplateTrustedObligation<I>] {
        &self.trusted_obligations
    }

    /// Returns execution-lane requirements in canonical semantic-set order.
    pub fn execution_requirements(&self) -> &[CheckedTemplateExecutionRequirement<I>] {
        self.execution.requirements()
    }

    /// Returns lifecycle obligations in canonical semantic-set order.
    pub fn lifecycle_obligations(&self) -> &[LifecycleObligationKind] {
        &self.lifecycle_obligations
    }

    /// Returns the normalized portable dependency contract.
    pub const fn dependency_contract(&self) -> I::DependencyContract {
        self.dependency_contract
    }

    /// Returns whether evaluation can enter cancellation for its current run.
    pub const fn current_run_cancellation(&self) -> CurrentRunCancellation {
        self.execution.current_run_cancellation()
    }

    /// Returns selected implementation witnesses in canonical semantic-set order.
    pub fn witnesses(&self) -> &[CheckedTemplateWitness<I>] {
        &self.witnesses
    }

    /// Returns dependencies retained by the produced value after evaluation completes.
    pub const fn result_dependencies(&self) -> I::DependencyContract {
        self.result_dependencies
    }
}

/// The exact lazy boolean evaluation rule of a short-circuit operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateShortCircuitKind {
    /// Evaluates the right operand only when the left operand is true.
    #[semantic(tag = 1)]
    And,
    /// Evaluates the right operand only when the left operand is false.
    #[semantic(tag = 2)]
    Or,
}

/// Deterministic materialization work retained with one checked constant term.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateConstantUsage {
    aggregate_elements: u64,
    literal_bytes: u64,
    expansions: u64,
}

impl CheckedTemplateConstantUsage {
    /// Creates an explicit constant materialization summary.
    pub const fn new(aggregate_elements: u64, literal_bytes: u64, expansions: u64) -> Self {
        Self { aggregate_elements, literal_bytes, expansions }
    }

    /// Returns aggregate elements materialized while producing the term.
    pub const fn aggregate_elements(self) -> u64 {
        self.aggregate_elements
    }

    /// Returns source literal bytes decoded while producing the term.
    pub const fn literal_bytes(self) -> u64 {
        self.literal_bytes
    }

    /// Returns elements produced through constant expansion.
    pub const fn expansions(self) -> u64 {
        self.expansions
    }
}

/// One typed normalized operation in deterministic dependency order.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(check = validate)]
pub struct CheckedTemplateNode<I: SemanticIds = SymbolIds> {
    unsigned_integer_bits: Option<std::num::NonZeroU8>,
    operation: CheckedTemplateOperation<I>,
    ty: I::Ty,
}

impl<I: SemanticIds> CheckedTemplateNode<I> {
    /// Creates one typed checked-template operation.
    pub const fn new(operation: CheckedTemplateOperation<I>, ty: I::Ty) -> Self {
        Self { operation, ty, unsigned_integer_bits: None }
    }

    /// Retains the owning analysis's unsigned value-width proof without changing the declared type.
    pub const fn with_unsigned_integer_bits(mut self, bits: Option<std::num::NonZeroU8>) -> Self {
        self.unsigned_integer_bits = bits;

        assert!(
            self.has_supported_integer_bits(),
            "u64 value bounds require at most 64 unsigned bits"
        );

        self
    }

    const fn has_supported_integer_bits(&self) -> bool {
        match self.unsigned_integer_bits {
            Some(bits) => bits.get() <= 64,
            None => true,
        }
    }

    const fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        if self.has_supported_integer_bits() {
            Ok(())
        } else {
            Err(bray_diagnostics::DiagnosticSemanticValueDefect::TemplateIntegerWidth)
        }
    }

    /// Returns the established unsigned value width used by native exact arithmetic.
    pub const fn unsigned_integer_bits(&self) -> Option<std::num::NonZeroU8> {
        self.unsigned_integer_bits
    }

    /// Returns the normalized operation.
    pub const fn operation(&self) -> &CheckedTemplateOperation<I> {
        &self.operation
    }

    /// Returns the checked result type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }
}

/// One explicitly materialized template-local temporary.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateTemporary<I: SemanticIds = SymbolIds> {
    initializer: CheckedTemplateNodeId,
    ty: I::Ty,
}

impl<I: SemanticIds> CheckedTemplateTemporary<I> {
    /// Creates storage for one already-checked initializer value.
    pub const fn new(initializer: CheckedTemplateNodeId, ty: I::Ty) -> Self {
        Self { initializer, ty }
    }

    /// Returns the node whose value initializes this temporary.
    pub const fn initializer(self) -> CheckedTemplateNodeId {
        self.initializer
    }

    /// Returns the checked temporary type.
    pub const fn ty(self) -> I::Ty {
        self.ty
    }
}

/// An asserted postcondition that a check of a template names, as a failed check shows it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplatePostcondition<I: SemanticIds = SymbolIds> {
    condition: Option<I::ConstantTerm>,
    receiver: bool,
    parameters: Arc<[bray_symbols::CallableParameterName]>,
}

impl<I: SemanticIds> CheckedTemplatePostcondition<I> {
    /// Describes a postcondition of a callable with `parameters`, after its receiver if it has
    /// one. Only a postcondition asserted without a message has its `condition`, which reads
    /// the receiver first and then the parameters.
    pub fn new(
        condition: Option<I::ConstantTerm>,
        receiver: bool,
        parameters: impl IntoIterator<Item = bray_symbols::CallableParameterName>,
    ) -> Self {
        Self {
            condition,
            receiver,
            parameters: shared_slice(parameters),
        }
    }

    /// Returns the condition of a postcondition asserted without a message.
    pub const fn condition(&self) -> Option<I::ConstantTerm> {
        self.condition
    }

    /// Returns whether the condition reads a receiver before the parameters.
    pub const fn receiver(&self) -> bool {
        self.receiver
    }

    /// Returns the names of the parameters that the condition reads, in order.
    pub fn parameters(&self) -> &[bray_symbols::CallableParameterName] {
        &self.parameters
    }
}

/// An immutable source-independent checked declaration-owned template.
///
/// Operation identities are template-local. Types, constants and declarations belong to the ID
/// space.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Template)]
pub struct CheckedTemplate<I: SemanticIds = SymbolIds> {
    kind: CheckedTemplateKind,
    inputs: Arc<[CheckedTemplateInput<I>]>,
    nodes: Arc<[CheckedTemplateNode<I>]>,
    temporaries: Arc<[CheckedTemplateTemporary<I>]>,
    result: CheckedTemplateNodeId,
    behavior: CheckedTemplateBehavior<I>,
    /// The postconditions that its checks name by position: those of a callable body's own
    /// callable, and then those of each template that it applies.
    postconditions: Arc<[CheckedTemplatePostcondition<I>]>,
}

impl<I: SemanticIds> CheckedTemplate<I> {
    /// Owns a complete checked graph produced with valid local identities and semantic types.
    /// The producer establishes these phase contracts before publication.
    pub fn from_checked_parts(
        kind: CheckedTemplateKind,
        inputs: impl IntoIterator<Item = CheckedTemplateInput<I>>,
        nodes: impl IntoIterator<Item = CheckedTemplateNode<I>>,
        temporaries: impl IntoIterator<Item = CheckedTemplateTemporary<I>>,
        result: CheckedTemplateNodeId,
        behavior: CheckedTemplateBehavior<I>,
    ) -> Self {
        Self {
            kind,
            inputs: shared_slice(inputs),
            nodes: shared_slice(nodes),
            temporaries: shared_slice(temporaries),
            result,
            behavior,
            postconditions: Arc::from([]),
        }
    }

    /// Names the postconditions that the checks of the template name by position.
    #[must_use]
    pub fn with_postconditions(
        mut self,
        postconditions: impl IntoIterator<Item = CheckedTemplatePostcondition<I>>,
    ) -> Self {
        self.postconditions = shared_slice(postconditions);

        self
    }

    /// Returns the declaration-owned semantic category.
    pub const fn kind(&self) -> CheckedTemplateKind {
        self.kind
    }

    /// Returns explicit generic and contextual inputs in binding order.
    pub fn inputs(&self) -> &[CheckedTemplateInput<I>] {
        &self.inputs
    }

    /// Returns normalized operations in deterministic dependency order.
    ///
    /// Consumers begin with [`Self::result`] and follow operation semantics. Table order alone is
    /// not an evaluation schedule because conditional and short-circuit children are lazy.
    pub fn nodes(&self) -> &[CheckedTemplateNode<I>] {
        &self.nodes
    }

    /// Returns explicitly materialized temporaries in deterministic allocation order.
    pub fn temporaries(&self) -> &[CheckedTemplateTemporary<I>] {
        &self.temporaries
    }

    /// Returns the operation producing the template result.
    pub const fn result(&self) -> CheckedTemplateNodeId {
        self.result
    }

    /// Returns, for each input in binding order, whether evaluating the result reads it.
    /// Producers bind inputs to nodes that nothing may use, so only the result's dependencies
    /// count.
    pub fn read_inputs(&self) -> Vec<bool> {
        let index = |raw: u32| usize::try_from(raw).expect("checked template identity fits host");
        let mut read = vec![false; self.inputs.len()];
        let mut visited = vec![false; self.nodes.len()];
        let mut pending = vec![self.result];

        while let Some(node) = pending.pop() {
            if std::mem::replace(&mut visited[index(node.raw())], true) {
                continue;
            }

            match self.nodes[index(node.raw())].operation() {
                CheckedTemplateOperation::Input(input) => read[index(input.raw())] = true,
                CheckedTemplateOperation::Temporary(temporary) => {
                    pending.push(self.temporaries[index(temporary.raw())].initializer());
                }
                operation => operation
                    .try_for_each_node_reference(|child| {
                        pending.push(child);

                        Ok::<_, std::convert::Infallible>(())
                    })
                    .unwrap_or_else(|never| match never {}),
            }
        }

        read
    }

    /// Returns effects, capabilities, dependencies, and implementation witnesses.
    pub const fn behavior(&self) -> &CheckedTemplateBehavior<I> {
        &self.behavior
    }

    /// Returns the postconditions that the checks of the template name by position.
    pub fn postconditions(&self) -> &[CheckedTemplatePostcondition<I>] {
        &self.postconditions
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::{
        AnySymbolId, DependencyContractTemplateData, FunctionSymbolId, LifecycleObligationKind, SemanticValueStore,
        SymbolId,
    };

    use super::{
        CheckedTemplateBehavior, CheckedTemplateCapability, CheckedTemplateEffect, CheckedTemplateExecution,
        CheckedTemplateExecutionRequirement, CheckedTemplateTrustedObligation, CheckedTemplateWitness,
    };

    #[test]
    fn behavior_sets_are_canonical_across_permutations_and_duplicates() {
        let dependencies = dependencies();

        let [first, second] =
            [0, 1].map(|id| AnySymbolId::Function(FunctionSymbolId::from_symbol_id(SymbolId::new(id))));

        let repeated: CheckedTemplateBehavior = CheckedTemplateBehavior::new(
            [
                CheckedTemplateEffect::new(second),
                CheckedTemplateEffect::new(first),
                CheckedTemplateEffect::new(first),
            ],
            [
                CheckedTemplateCapability::new(second),
                CheckedTemplateCapability::new(first),
                CheckedTemplateCapability::new(second),
            ],
            [
                CheckedTemplateTrustedObligation::new(first),
                CheckedTemplateTrustedObligation::new(second),
                CheckedTemplateTrustedObligation::new(first),
            ],
            CheckedTemplateExecution::new(
                [
                    CheckedTemplateExecutionRequirement::new(second),
                    CheckedTemplateExecutionRequirement::new(first),
                    CheckedTemplateExecutionRequirement::new(second),
                ],
                bray_symbols::CurrentRunCancellation::MayEnter,
            ),
            [
                LifecycleObligationKind::Joining,
                LifecycleObligationKind::Destruction,
                LifecycleObligationKind::Joining,
            ],
            dependencies,
            dependencies,
            [
                CheckedTemplateWitness::new(second),
                CheckedTemplateWitness::new(first),
                CheckedTemplateWitness::new(second),
            ],
        );

        let canonical: CheckedTemplateBehavior = CheckedTemplateBehavior::new(
            [
                CheckedTemplateEffect::new(first),
                CheckedTemplateEffect::new(second),
            ],
            [
                CheckedTemplateCapability::new(first),
                CheckedTemplateCapability::new(second),
            ],
            [
                CheckedTemplateTrustedObligation::new(second),
                CheckedTemplateTrustedObligation::new(first),
            ],
            CheckedTemplateExecution::new(
                [
                    CheckedTemplateExecutionRequirement::new(first),
                    CheckedTemplateExecutionRequirement::new(second),
                ],
                bray_symbols::CurrentRunCancellation::MayEnter,
            ),
            [
                LifecycleObligationKind::Destruction,
                LifecycleObligationKind::Joining,
            ],
            dependencies,
            dependencies,
            [
                CheckedTemplateWitness::new(first),
                CheckedTemplateWitness::new(second),
            ],
        );

        assert_eq!(repeated, canonical);
        assert_eq!(repeated.effects().len(), 2);
        assert_eq!(repeated.execution_requirements().len(), 2);
        assert_eq!(repeated.capabilities().len(), 2);
        assert_eq!(repeated.trusted_obligations().len(), 2);
        assert_eq!(repeated.lifecycle_obligations().len(), 2);
        assert_eq!(repeated.witnesses().len(), 2);
    }

    fn dependencies() -> bray_symbols::DependencyContractTemplateId {
        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store identity must be available");
        };

        let Ok(dependencies) = store.intern_dependency_contract_template(DependencyContractTemplateData::new([]))
        else {
            panic!("empty dependency contract must be valid");
        };

        dependencies
    }
}
