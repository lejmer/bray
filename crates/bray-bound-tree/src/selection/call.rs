use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_compiler_known::ImplementationHook;
use bray_symbols::{
    CallableAbi, CallableContractTemplate, CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId,
    CallablePhaseBehaviors, ImplementationInstanceId, ImplementationRequirementKey, ReceiverMode,
    ReceiverParameterSymbolId, SymbolOrdinal,
};

use crate::{BoundCallableTarget, BoundExpressionId, BoundResolvedCall, SelectedConversion};

/// The checked receiver passed to one selected callable.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedReceiver {
    expression: BoundExpressionId,
    parameter: ReceiverParameterSymbolId,
    mode: ReceiverMode,
    source_type: bray_symbols::TypeId,
    target_type: bray_symbols::TypeId,
}

impl SelectedReceiver {
    /// Creates one receiver-to-parameter mapping.
    pub const fn new(
        expression: BoundExpressionId,
        parameter: ReceiverParameterSymbolId,
        mode: ReceiverMode,
        source_type: bray_symbols::TypeId,
        target_type: bray_symbols::TypeId,
    ) -> Self {
        Self {
            expression,
            parameter,
            mode,
            source_type,
            target_type,
        }
    }

    /// Returns the receiver expression occurrence.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the selected callable's receiver parameter.
    pub const fn parameter(&self) -> ReceiverParameterSymbolId {
        self.parameter
    }

    /// Returns the selected callable's receiver mode.
    pub const fn mode(&self) -> ReceiverMode {
        self.mode
    }

    /// Returns the receiver expression's checked type.
    pub const fn source_type(&self) -> bray_symbols::TypeId {
        self.source_type
    }

    /// Returns the selected callable's receiver type.
    pub const fn target_type(&self) -> bray_symbols::TypeId {
        self.target_type
    }

    /// Returns the passed value type, including the selected receiver borrow.
    pub fn input_type(
        &self,
        values: &bray_symbols::SemanticValueStore,
    ) -> Result<bray_symbols::TypeId, bray_symbols::SemanticValueStoreError> {
        self.mode.input_type(values, self.target_type)
    }
}

/// One exact implementation requirement and its selected witness.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SelectedImplementationWitness {
    requirement: ImplementationRequirementKey,
    witness: ImplementationInstanceId,
}

impl SelectedImplementationWitness {
    /// Creates an exact requirement-to-witness association.
    pub const fn new(requirement: ImplementationRequirementKey, witness: ImplementationInstanceId) -> Self {
        Self { requirement, witness }
    }

    /// Returns the implementation requirement being satisfied.
    pub const fn requirement(self) -> ImplementationRequirementKey {
        self.requirement
    }

    /// Returns the selected implementation witness.
    pub const fn witness(self) -> ImplementationInstanceId {
        self.witness
    }
}

/// One explicit or defaulted value in call evaluation order.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SelectedArgument {
    /// A source argument mapped to a fixed parameter or the variadic tail.
    Explicit {
        /// The argument expression occurrence.
        expression: BoundExpressionId,
        /// The exact declaration parameter, when one exists.
        parameter: Option<CallableParameterSymbolId>,
        /// The parameter ordinal, or the source ordinal for a variadic argument.
        ordinal: u32,
        /// The checked conversion into the parameter type.
        conversion: SelectedConversion,
        /// The declared borrow parameter reborrowed for this call, before type substitution.
        reborrow: Option<bray_symbols::BorrowKind>,
    },
    /// An omitted parameter supplied by its declaration-owned default provider.
    Default {
        /// The exact omitted parameter.
        parameter: CallableParameterSymbolId,
        /// The selected parameter's declaration-order ordinal.
        ordinal: u32,
        /// The declaration-owned default provider evaluated by the call.
        provider: CallableParameterDefaultProviderSymbolId,
        /// The substituted parameter type produced by this default.
        ty: bray_symbols::TypeId,
    },
}

/// One exact callable, ABI, implementation witnesses, and normalized argument mapping.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedCall {
    callable_type: bray_symbols::TypeId,
    constness: bray_symbols::CallableConstness,
    invocation: bray_symbols::CallableInvocation,
    resolution: BoundResolvedCall,
    abi: CallableAbi,
    phase_behaviors: Arc<CallablePhaseBehaviors>,
    contract: Option<Arc<CallableContractTemplate>>,
    implementation_hook: Option<ImplementationHook>,
    receiver: Option<SelectedReceiver>,
    arguments: Arc<[SelectedArgument]>,
    witnesses: Arc<[SelectedImplementationWitness]>,
    dispatch_implementation: Option<bray_symbols::ImplementationInstanceId>,
    /// The trait view as the subject that implements its trait, for a call through one.
    view_requirement: Option<bray_symbols::ImplementationRequirementKey>,
}

impl SelectedCall {
    /// Retains the declaration's selected body or native invocation mechanism.
    pub const fn with_invocation(mut self, invocation: bray_symbols::CallableInvocation) -> Self {
        self.invocation = invocation;

        self
    }

    /// Returns the selected mechanism for a direct call to this declaration.
    pub const fn invocation(&self) -> bray_symbols::CallableInvocation {
        self.invocation
    }

    /// Creates a complete callable selection.
    #[expect(
        clippy::too_many_arguments,
        reason = "the constructor takes exactly the required fields of the selection record, and builder methods set the optional ones"
    )]
    pub fn new(
        resolution: BoundResolvedCall,
        callable_type: bray_symbols::TypeId,
        constness: bray_symbols::CallableConstness,
        abi: CallableAbi,
        phase_behaviors: CallablePhaseBehaviors,
        receiver: Option<SelectedReceiver>,
        arguments: impl IntoIterator<Item = SelectedArgument>,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            callable_type,
            constness,
            invocation: bray_symbols::CallableInvocation::for_abi(abi),
            resolution,
            abi,
            phase_behaviors: Arc::new(phase_behaviors),
            contract: None,
            implementation_hook: None,
            receiver,
            arguments: shared_slice(arguments),
            dispatch_implementation: None,
            view_requirement: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Whether invocation evaluates any omitted declaration-owned parameter defaults.
    pub fn evaluates_defaults(&self) -> bool {
        self.arguments
            .iter()
            .any(|argument| matches!(argument, SelectedArgument::Default { .. }))
    }

    /// Whether runtime invocation captures its actual inputs in private slots.
    /// Predicate observations do not transfer values into an executing callee.
    pub fn stages_inputs(&self) -> bool {
        !matches!(self.target(), BoundCallableTarget::Predicate(_))
    }

    /// Returns the exact selected callable target and result behavior.
    pub const fn resolution(&self) -> &BoundResolvedCall {
        &self.resolution
    }

    /// Returns the instantiated signature used during candidate selection.
    pub const fn callable_type(&self) -> bray_symbols::TypeId {
        self.callable_type
    }

    /// Returns the callable ABI participating in the selected call contract.
    pub const fn abi(&self) -> CallableAbi {
        self.abi
    }

    /// Returns the const contract of the selected callable surface.
    pub const fn constness(&self) -> bray_symbols::CallableConstness {
        self.constness
    }

    /// Returns the complete checked invocation and deferred-execution behavior.
    pub fn phase_behaviors(&self) -> &CallablePhaseBehaviors {
        &self.phase_behaviors
    }

    /// Whether the selected surface can propagate current-run cancellation.
    /// Only unconditional totality supplies this guarantee before body behavior is checked.
    pub fn may_enter_current_run_cancellation(&self) -> bool {
        self.abi() == CallableAbi::Bray
            && !matches!(self.resolution().result(), crate::BoundCallResult::LazyFuture(_))
            && (!matches!(
                self.target(),
                BoundCallableTarget::Declaration(_) | BoundCallableTarget::TraitView { .. }
            ) || self.resolution().trait_dispatch().is_some()
                || !self
                    .phase_behaviors()
                    .invocation()
                    .execution_properties()
                    .contains(&bray_symbols::ExecutionProperty::Total))
    }

    /// Returns the checked receiver mapping for an instance call.
    pub const fn receiver(&self) -> Option<&SelectedReceiver> {
        self.receiver.as_ref()
    }

    /// Retains the selected declaration's source or imported contract clauses.
    pub fn with_contract(mut self, contract: Option<CallableContractTemplate>) -> Self {
        self.contract = contract.map(Arc::new);

        self
    }

    /// Returns contract clauses for a declaration-backed call.
    pub fn contract(&self) -> Option<&CallableContractTemplate> {
        match &self.contract {
            Some(contract) => Some(contract.as_ref()),
            None => None,
        }
    }

    /// Retains compiler-provided behavior selected for this exact declaration.
    pub const fn with_implementation_hook(mut self, hook: Option<ImplementationHook>) -> Self {
        self.implementation_hook = hook;

        self
    }

    /// Returns compiler-provided behavior selected for this exact declaration.
    pub const fn implementation_hook(&self) -> Option<ImplementationHook> {
        self.implementation_hook
    }

    /// Returns the future or task operation that the call performs, if any.
    pub const fn task_operation(&self) -> Option<crate::AsyncTaskOperationKind> {
        match self.implementation_hook {
            Some(ImplementationHook::FutureStart) => Some(crate::AsyncTaskOperationKind::Start),
            Some(ImplementationHook::TaskJoin) => Some(crate::AsyncTaskOperationKind::Join),
            Some(ImplementationHook::TaskCancel) => Some(crate::AsyncTaskOperationKind::Cancel),
            _ => None,
        }
    }

    /// Returns the receiver-first ordinal of a declared parameter.
    pub fn parameter_ordinal(&self, parameter: u32) -> SymbolOrdinal {
        SymbolOrdinal::new(parameter + u32::from(self.receiver.is_some()))
    }

    /// Returns the evaluated value supplying one declared parameter.
    pub fn parameter_site(&self, expression: BoundExpressionId, parameter: u32) -> Option<crate::BoundExecutionSite> {
        if self.stages_inputs() {
            return Some(crate::BoundExecutionSite::CallInput {
                expression,
                ordinal: self.parameter_ordinal(parameter),
            });
        }

        self.arguments.iter().find_map(|argument| match argument {
            SelectedArgument::Explicit { expression, ordinal, .. } if *ordinal == parameter => {
                Some((*expression).into())
            }
            _ => None,
        })
    }

    /// Returns explicit arguments in source order followed by defaults in parameter order.
    pub fn arguments(&self) -> &[SelectedArgument] {
        &self.arguments
    }

    /// Retains the implementation supplying the member body, separate from generic proofs.
    pub fn with_member_dispatch(mut self, member: Option<&crate::MemberTarget>) -> Self {
        self.set_member_dispatch(member);

        self
    }

    fn set_member_dispatch(&mut self, member: Option<&crate::MemberTarget>) {
        self.view_requirement = member
            .and_then(crate::MemberTarget::trait_view_dispatch)
            .map(|dispatch| dispatch.requirement);

        self.dispatch_implementation = match member.map(crate::MemberTarget::witnesses).unwrap_or(&[]) {
            [] => None,
            [witness] => Some(witness.witness()),
            witnesses => panic!("selected member has one dispatch witness, actual: {witnesses:?}"),
        };
    }

    /// Returns the implementation supplying the callable body, excluding generic proof witnesses.
    pub const fn dispatch_implementation(&self) -> Option<bray_symbols::ImplementationInstanceId> {
        self.dispatch_implementation
    }

    /// Returns which implementation supplies the body, when the callable belongs to a trait.
    pub fn implementation(&self) -> Option<bray_symbols::CallImplementation> {
        self.dispatch_implementation
            .map(bray_symbols::CallImplementation::Selected)
            .or_else(|| self.resolution.trait_dispatch().map(bray_symbols::CallImplementation::Required))
            .or_else(|| self.view_requirement.map(bray_symbols::CallImplementation::Required))
    }

    /// Returns exact implementation requirements and witnesses in canonical order.
    pub fn witnesses(&self) -> &[SelectedImplementationWitness] {
        &self.witnesses
    }

    pub(crate) fn set_declaration_source(&mut self, callable: bray_symbols::CallableInstanceData) {
        self.resolution.set_declaration_source(callable);
    }

    pub(crate) fn set_trait_view_source(&mut self, method: &crate::MemberTarget) {
        self.set_member_dispatch(Some(method));

        self.resolution.set_trait_view_source(method);
        self.witnesses = sorted_unique_shared_slice(method.witnesses().iter().copied());
    }

    /// Returns the exact declared, anonymous, or indirect call target.
    pub const fn target(&self) -> BoundCallableTarget {
        self.resolution.target()
    }
}
