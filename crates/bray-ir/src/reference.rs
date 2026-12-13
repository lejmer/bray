use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_runtime_interface::{RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::{
    CallableAbi, CallableContractTemplate, CallableInstanceData, CallableParameterSymbolId, CallablePhaseBehaviors,
    ImplementationInstanceId, ReceiverParameterSymbolId, StructFieldSymbolId, UnionPayloadFieldSymbolId,
};

use bray_bound_tree::{BoundCallResult, SelectedImplementationWitness};

use crate::{MirImportedExecutableKey, MirOperand};

/// Stable reference to one source-backed or imported anonymous callable body.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirAnonymousCallableReference {
    /// A nested source semantic unit.
    Bound(bray_bound_tree::BoundUnitKey),
    /// A nested executable template reconstructed from a package implementation artifact.
    Imported(MirImportedExecutableKey),
}

impl MirAnonymousCallableReference {
    /// Creates a reference to one nested source semantic unit.
    pub const fn bound(unit: bray_bound_tree::BoundUnitKey) -> Self {
        Self::Bound(unit)
    }

    /// Creates a reference to one nested imported executable template.
    pub const fn imported(key: MirImportedExecutableKey) -> Self {
        Self::Imported(key)
    }
}

/// Exact declared field selected by a MIR projection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirFieldReference {
    /// A field declared by a struct.
    Struct(StructFieldSymbolId),
    /// A field in one union variant payload.
    UnionPayload(UnionPayloadFieldSymbolId),
}

/// One exact substituted callable selected before MIR construction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirCallableReference {
    instance: CallableInstanceData,
    abi: CallableAbi,
}

impl MirCallableReference {
    /// Creates an exact callable reference and its checked calling convention.
    pub const fn new(instance: CallableInstanceData, abi: CallableAbi) -> Self {
        Self { instance, abi }
    }

    /// Returns the selected callable instance.
    pub const fn instance(self) -> CallableInstanceData {
        self.instance
    }

    /// Returns the selected calling convention.
    pub const fn abi(self) -> CallableAbi {
        self.abi
    }
}

/// The complete checked selection of one direct call, independent of its evaluated inputs.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirCallableSelection {
    reference: MirCallableReference,
    trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
    intrinsic: Option<MirCallIntrinsic>,
    witnesses: Arc<[ImplementationInstanceId]>,
}

impl MirCallableSelection {
    /// Retains every selected dispatch input in deterministic witness order.
    pub fn new(
        reference: MirCallableReference,
        trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
        intrinsic: Option<MirCallIntrinsic>,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        Self {
            reference,
            trait_dispatch,
            intrinsic,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns the declaration reference before concrete trait realization.
    pub const fn reference(&self) -> MirCallableReference {
        self.reference
    }

    /// Returns the checked generic dispatch relationship.
    pub const fn trait_dispatch(&self) -> Option<bray_symbols::ImplementationRequirementKey> {
        self.trait_dispatch
    }

    /// Returns the checked intrinsic alternative for concrete specialization.
    pub const fn intrinsic(&self) -> Option<MirCallIntrinsic> {
        self.intrinsic
    }

    /// Returns every selected implementation witness.
    pub fn witnesses(&self) -> &[ImplementationInstanceId] {
        &self.witnesses
    }
}

/// One executable address retained by a trait-view implementation table.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirTraitViewEntry {
    /// Selected callable fulfillment or instantiated trait default body.
    Callable(MirCallableSelection),
    /// Parameter initializer owned by the trait declaration and its selected witness.
    DefaultValue {
        /// Trait callable context selecting substitutions and the implementation witness.
        callable: MirCallableSelection,
        /// Declaration-owned parameter initializer.
        provider: bray_symbols::CallableParameterDefaultProviderSymbolId,
    },
}

impl MirTraitViewEntry {
    /// Returns the exact declared callable context of this table entry.
    pub const fn callable(&self) -> &MirCallableSelection {
        match self {
            Self::Callable(callable) | Self::DefaultValue { callable, .. } => callable,
        }
    }

    /// Returns the parameter provider when this entry evaluates an omitted argument.
    pub const fn default_provider(&self) -> Option<bray_symbols::DefaultValueProvider> {
        match self {
            Self::Callable(_) => None,
            Self::DefaultValue { provider, .. } => {
                Some(bray_symbols::DefaultValueProvider::CallableParameter(*provider))
            }
        }
    }
}

/// One exact private runtime ABI requirement selected during lowering.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirRuntimeReference {
    role: RuntimeAbiRole,
    abi_version: RuntimeAbiVersion,
}

impl MirRuntimeReference {
    /// Creates a runtime reference from its closed role and ABI version.
    pub const fn new(role: RuntimeAbiRole, abi_version: RuntimeAbiVersion) -> Self {
        Self { role, abi_version }
    }

    /// Returns the private runtime ABI role.
    pub const fn role(self) -> RuntimeAbiRole {
        self.role
    }

    /// Returns the required private runtime ABI version.
    pub const fn abi_version(self) -> RuntimeAbiVersion {
        self.abi_version
    }

    /// Whether the reference starts or ends a cleanup shield, which delays when the current run learns that it was
    /// cancelled.
    pub const fn is_cleanup_shield(self) -> bool {
        matches!(
            self.role,
            RuntimeAbiRole::CleanupShieldEnter | RuntimeAbiRole::CleanupShieldLeave
        )
    }
}

/// Declaration context selecting a default provider's specialization and witnesses.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirDefaultOwner {
    /// A callable parameter default, including type-form parameters.
    Callable(MirCallableSelection),
    /// A field default of a constructed named type.
    Type {
        /// Selected field-bearing construction.
        target: bray_bound_tree::ConstructionTarget,
        /// Constructed type carrying its specialization.
        ty: bray_symbols::TypeId,
    },
}

/// Exact callable mechanism selected for one MIR call.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirCallTarget {
    /// A concrete Bray callable instance.
    Direct(MirCallableReference),
    /// An admitted factory for selected represented-owner lifecycle work.
    Lifecycle {
        /// Concrete role executed by the generated frame.
        role: crate::MirGeneratedLifecycleRole,
        /// Owner borrowed by the generated frame.
        ty: bray_symbols::TypeId,
    },
    /// A declaration-owned default evaluated before its caller transfers inputs.
    DefaultValue {
        /// Exact declaration context selecting the provider specialization.
        owner: MirDefaultOwner,
        /// Selected declaration-owned provider.
        provider: bray_symbols::DefaultValueProvider,
    },
    /// One complete checked predicate evaluated without consuming observed inputs.
    Predicate(crate::MirPredicateReference),
    /// One private runtime ABI operation.
    Runtime(MirRuntimeReference),
    /// A checked callable value.
    Indirect {
        /// Evaluated callable value.
        callee: MirOperand,
        /// Calling convention carried by the callable type.
        abi: CallableAbi,
    },
}

impl MirCallTarget {
    /// Returns the checked calling convention used by this target.
    pub const fn abi(&self) -> CallableAbi {
        match self {
            Self::Direct(reference) => reference.abi(),
            Self::DefaultValue { .. } | Self::Predicate(_) | Self::Lifecycle { .. } => CallableAbi::Bray,
            Self::Runtime(_) => CallableAbi::Bray,
            Self::Indirect { abi, .. } => *abi,
        }
    }
}

/// One evaluated receiver or argument.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirCallArgument {
    /// An evaluated instance receiver.
    Receiver {
        /// Exact receiver parameter.
        parameter: ReceiverParameterSymbolId,
        /// Evaluated and converted receiver value.
        value: MirOperand,
    },
    /// An evaluated source argument.
    Explicit {
        /// Exact declaration parameter when the call is declaration-backed.
        parameter: Option<CallableParameterSymbolId>,
        /// Declaration-order parameter position.
        ordinal: u32,
        /// Evaluated and converted argument value.
        value: MirOperand,
    },
}

impl MirCallArgument {
    /// Creates one positional argument for a compiler-selected call.
    pub const fn positional(ordinal: u32, value: MirOperand) -> Self {
        Self::Explicit { parameter: None, ordinal, value }
    }

    /// Returns the evaluated input operand.
    pub const fn value(&self) -> &MirOperand {
        match self {
            Self::Receiver { value, .. } | Self::Explicit { value, .. } => value,
        }
    }
}

/// One explicit call with ordered inputs and retained checked behavior.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirCall {
    invocation: bray_symbols::CallableInvocation,
    cleanup: bool,
    target: MirCallTarget,
    result: BoundCallResult,
    arguments: Arc<[MirCallArgument]>,
    phase_behaviors: Option<Arc<CallablePhaseBehaviors>>,
    contract: Option<Arc<CallableContractTemplate>>,
    constant: Option<Arc<MirConstantCall>>,
    dispatch_witnesses: Arc<[ImplementationInstanceId]>,
    trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
    intrinsic: Option<MirCallIntrinsic>,
    witnesses: Arc<[SelectedImplementationWitness]>,
}

/// Which `const` function a call selected. Two such calls with equal arguments have equal results.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirConstantCall {
    callable: CallableInstanceData,
    implementation: Option<bray_symbols::CallImplementation>,
    witnesses: Arc<[ImplementationInstanceId]>,
}

impl MirConstantCall {
    /// Keeps the selected declaration, the implementation that supplies its body and those of its constraints.
    pub fn new(
        callable: CallableInstanceData,
        implementation: Option<bray_symbols::CallImplementation>,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        Self {
            callable,
            implementation,
            witnesses: shared_slice(witnesses),
        }
    }

    /// Returns the selected declaration.
    pub const fn callable(&self) -> CallableInstanceData {
        self.callable
    }

    /// Returns the implementation that supplies the body of a trait's function.
    pub const fn implementation(&self) -> Option<bray_symbols::CallImplementation> {
        self.implementation
    }

    /// Returns the implementations that satisfy the constraints of the declaration.
    pub fn witnesses(&self) -> &[ImplementationInstanceId] {
        &self.witnesses
    }
}

/// A compiler-defined operation that may realize a generic protocol call after specialization.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirCallIntrinsic {
    /// A scalar unary operation.
    Unary(crate::MirUnaryOperator),
    /// A scalar binary operation.
    Binary(crate::MirBinaryOperator),
    /// A scalar three-way comparison producing the compiler-known ordering representation.
    Comparison {
        /// Variant returned when the left operand is less than the right operand.
        less: bray_symbols::UnionVariantSymbolId,
        /// Variant returned when both operands compare equal.
        equal: bray_symbols::UnionVariantSymbolId,
        /// Variant returned when the left operand is greater than the right operand.
        greater: bray_symbols::UnionVariantSymbolId,
    },
    /// A compiler-defined conversion to the retained target type.
    Conversion(bray_symbols::TypeId),
}

impl MirCall {
    /// Transforms evaluated inputs in source order while retaining parameter and dispatch metadata.
    pub fn try_map_inputs<E>(mut self, mut map: impl FnMut(&MirOperand) -> Result<MirOperand, E>) -> Result<Self, E> {
        for argument in Arc::make_mut(&mut self.arguments) {
            let value = match argument {
                MirCallArgument::Receiver { value, .. } | MirCallArgument::Explicit { value, .. } => value,
            };

            *value = map(value)?;
        }

        Ok(self)
    }

    /// Retains the declaration's selected body or native invocation mechanism.
    pub const fn with_invocation(mut self, invocation: bray_symbols::CallableInvocation) -> Self {
        self.invocation = invocation;

        self
    }

    /// Keeps which `const` function the call selected, if it selected one.
    pub fn with_constant(mut self, constant: Option<MirConstantCall>) -> Self {
        self.constant = constant.map(Arc::new);

        self
    }

    /// Returns which `const` function the call selected, if it selected one.
    pub fn constant(&self) -> Option<&MirConstantCall> {
        self.constant.as_deref()
    }

    /// Returns the selected mechanism for a direct call to this declaration.
    pub const fn invocation(&self) -> bray_symbols::CallableInvocation {
        self.invocation
    }

    pub(crate) fn remap_local_ids(&mut self, mappings: &impl crate::unit::local_id_remap::MirLocalIdMapping) {
        self.result = match self.result {
            BoundCallResult::Immediate(ty) => BoundCallResult::Immediate(mappings.ty(ty)),
            BoundCallResult::LazyFuture(future) => {
                BoundCallResult::LazyFuture(bray_bound_tree::BoundFutureConstruction::new(
                    mappings.ty(future.completion_type()),
                    mappings.ty(future.future_type()),
                ))
            }
        };

        match &mut self.target {
            MirCallTarget::Direct(reference)
            | MirCallTarget::Predicate(crate::MirPredicateReference::Clause { callable: reference, .. }) => {
                *reference = mappings.callable(*reference)
            }
            MirCallTarget::Predicate(crate::MirPredicateReference::Condition { input_types, .. }) => {
                for ty in Arc::make_mut(input_types) {
                    *ty = mappings.ty(*ty);
                }
            }
            MirCallTarget::Lifecycle { ty, .. } => *ty = mappings.ty(*ty),
            _ => {}
        }

        if let MirCallTarget::Indirect { callee, .. } = &mut self.target {
            callee.remap_local_ids(mappings);
        }

        for argument in Arc::make_mut(&mut self.arguments) {
            match argument {
                MirCallArgument::Receiver { value, .. } | MirCallArgument::Explicit { value, .. } => {
                    value.remap_local_ids(mappings)
                }
            }
        }
    }

    /// Marks an invocation of a mandatory local action backed by its owner's admission.
    pub const fn with_cleanup(mut self, cleanup: bool) -> Self {
        self.cleanup = cleanup;

        self
    }

    /// Retains the checked signature behavior of a compiler-selected protocol invocation.
    pub fn with_phase_behaviors(mut self, behavior: Arc<CallablePhaseBehaviors>) -> Self {
        self.phase_behaviors = Some(behavior);

        self
    }

    /// Returns whether this invocation consumes a local action's outgoing allowance.
    pub const fn is_cleanup(&self) -> bool {
        self.cleanup
    }

    /// Returns whether checked invocation behavior excludes panic and cancellation.
    pub fn has_non_unwinding_invocation(&self) -> bool {
        self.phase_behaviors().is_some_and(|behavior| {
            !behavior.invocation().may_unwind()
                || behavior
                    .invocation()
                    .execution_properties()
                    .contains(&bray_symbols::ExecutionProperty::Total)
        })
    }

    /// Returns whether this invocation can enter cancellation of the current run, which only a declared `total` excludes
    /// for a Bray call.
    pub fn may_enter_current_run_cancellation(&self) -> bool {
        !matches!(self.result, BoundCallResult::Immediate(_))
            || self.invocation == bray_symbols::CallableInvocation::Bray && !self.has_non_unwinding_invocation()
    }

    /// Returns whether this call can propagate a panic through the synchronous Bray ABI.
    pub fn may_propagate_panic(&self) -> bool {
        self.invocation == bray_symbols::CallableInvocation::Bray
            && !matches!(self.target, MirCallTarget::Runtime(_))
            && matches!(self.result, BoundCallResult::Immediate(_))
            && self.intrinsic.is_none()
            && !self.has_non_unwinding_invocation()
    }

    /// Returns whether this call can complete normally and still leave a report of a cleanup incident to its caller,
    /// which only a declared execution property excludes.
    pub fn may_report_completion(&self) -> bool {
        self.invocation == bray_symbols::CallableInvocation::Bray
            && !matches!(self.target, MirCallTarget::Runtime(_) | MirCallTarget::Predicate(_))
            && matches!(self.result, BoundCallResult::Immediate(_))
            && self.intrinsic.is_none()
            && self
                .phase_behaviors()
                .is_none_or(|behavior| behavior.invocation().may_report_completion())
    }

    /// Creates a checked call reconstructed from a compiled dependency.
    #[expect(
        clippy::too_many_arguments,
        reason = "an imported call restores each serialized field, with no source selection to derive them from"
    )]
    pub fn imported(
        target: MirCallTarget,
        result: BoundCallResult,
        arguments: impl IntoIterator<Item = MirCallArgument>,
        phase_behaviors: Option<CallablePhaseBehaviors>,
        dispatch_witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
        intrinsic: Option<MirCallIntrinsic>,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            cleanup: false,
            invocation: bray_symbols::CallableInvocation::for_abi(target.abi()),
            target,
            result,
            arguments: shared_slice(arguments),
            phase_behaviors: phase_behaviors.map(Arc::new),
            contract: None,
            constant: None,
            dispatch_witnesses: sorted_unique_shared_slice(dispatch_witnesses),
            trait_dispatch,
            intrinsic,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns the position of an argument among the inputs of the callee, where a receiver comes first.
    ///
    /// A call that the compiler selected has only positional arguments, so its receiver is the first of them.
    pub fn input_position(&self, argument: &MirCallArgument) -> u32 {
        match argument {
            MirCallArgument::Receiver { .. } => 0,
            MirCallArgument::Explicit { ordinal, .. } => {
                let has_receiver = self
                    .arguments
                    .iter()
                    .any(|argument| matches!(argument, MirCallArgument::Receiver { .. }));

                ordinal + u32::from(has_receiver)
            }
        }
    }

    /// Creates a compiler-selected protocol call with positional arguments.
    pub fn protocol(
        target: MirCallTarget,
        result: BoundCallResult,
        arguments: impl IntoIterator<Item = MirOperand>,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            cleanup: false,
            invocation: bray_symbols::CallableInvocation::for_abi(target.abi()),
            target,
            result,
            arguments: shared_slice(arguments.into_iter().enumerate().map(|(ordinal, value)| {
                MirCallArgument::positional(u32::try_from(ordinal).unwrap_or(u32::MAX), value)
            })),
            phase_behaviors: None,
            contract: None,
            constant: None,
            dispatch_witnesses: Arc::from([]),
            trait_dispatch: None,
            intrinsic: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns a protocol call dispatched through one surrounding generic constraint.
    pub const fn with_trait_dispatch(mut self, dispatch: bray_symbols::ImplementationRequirementKey) -> Self {
        self.trait_dispatch = Some(dispatch);

        self
    }

    /// Returns a protocol call with its compiler-defined concrete realization retained.
    pub const fn with_intrinsic(mut self, intrinsic: MirCallIntrinsic) -> Self {
        self.intrinsic = Some(intrinsic);

        self
    }

    /// Creates a source call from its complete checked selection.
    #[expect(
        clippy::too_many_arguments,
        reason = "a source call copies the target, result, arguments, contract and dispatch of its checked selection"
    )]
    pub fn selected(
        target: MirCallTarget,
        result: BoundCallResult,
        arguments: impl IntoIterator<Item = MirCallArgument>,
        phase_behaviors: CallablePhaseBehaviors,
        contract: Option<CallableContractTemplate>,
        dispatch_witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            cleanup: false,
            invocation: bray_symbols::CallableInvocation::for_abi(target.abi()),
            target,
            result,
            arguments: shared_slice(arguments),
            phase_behaviors: Some(Arc::new(phase_behaviors)),
            contract: contract.map(Arc::new),
            constant: None,
            dispatch_witnesses: sorted_unique_shared_slice(dispatch_witnesses),
            trait_dispatch,
            intrinsic: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns the exact selected call target.
    pub const fn target(&self) -> &MirCallTarget {
        &self.target
    }

    /// Projects the complete direct selection without retaining evaluated argument operands.
    pub fn callable_selection(&self) -> Option<MirCallableSelection> {
        let MirCallTarget::Direct(reference) = self.target() else {
            return None;
        };

        Some(MirCallableSelection::new(
            *reference,
            self.trait_dispatch,
            self.intrinsic,
            self.dispatch_witnesses
                .iter()
                .copied()
                .chain(self.witnesses.iter().map(|selection| selection.witness())),
        ))
    }

    /// Returns whether invocation executes immediately or creates a lazy future.
    pub const fn result(&self) -> BoundCallResult {
        self.result
    }

    /// Returns checked inputs in evaluation order.
    pub fn arguments(&self) -> &[MirCallArgument] {
        &self.arguments
    }

    /// Returns the checked invocation and deferred-execution behavior when source selection supplied it.
    pub fn phase_behaviors(&self) -> Option<&CallablePhaseBehaviors> {
        self.phase_behaviors.as_deref()
    }

    /// Returns source or imported callable contract clauses when declaration-backed.
    pub fn contract(&self) -> Option<&CallableContractTemplate> {
        self.contract.as_deref()
    }

    /// Returns dispatch witnesses retained by the selected callable target.
    pub fn dispatch_witnesses(&self) -> &[ImplementationInstanceId] {
        &self.dispatch_witnesses
    }

    /// Returns the generic constraint supplying callable dispatch.
    pub const fn trait_dispatch(&self) -> Option<bray_symbols::ImplementationRequirementKey> {
        self.trait_dispatch
    }

    /// Returns the compiler-defined operation available for concrete protocol realization.
    pub const fn intrinsic(&self) -> Option<MirCallIntrinsic> {
        self.intrinsic
    }

    /// Returns exact implementation requirements and witnesses in canonical order.
    pub fn witnesses(&self) -> &[SelectedImplementationWitness] {
        &self.witnesses
    }
}
