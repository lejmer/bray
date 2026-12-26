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
    conversion: Option<bray_symbols::TypeId>,
    completes_directly: bool,
    witnesses: Arc<[ImplementationInstanceId]>,
}

impl MirCallableSelection {
    /// Retains every selected dispatch input in deterministic witness order.
    pub fn new(
        reference: MirCallableReference,
        trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
        conversion: Option<bray_symbols::TypeId>,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        Self {
            reference,
            trait_dispatch,
            conversion,
            completes_directly: false,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Whether the call enters an async function that never suspends as an ordinary function.
    pub const fn completes_directly(&self) -> bool {
        self.completes_directly
    }

    /// Returns the declaration reference before concrete trait realization.
    pub const fn reference(&self) -> MirCallableReference {
        self.reference
    }

    /// Returns the checked generic dispatch relationship.
    pub const fn trait_dispatch(&self) -> Option<bray_symbols::ImplementationRequirementKey> {
        self.trait_dispatch
    }

    /// Returns the target type of the built-in conversion that realizes this call after specialization.
    pub const fn conversion(&self) -> Option<bray_symbols::TypeId> {
        self.conversion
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
    /// Selected callable that takes the hidden value itself. The table entry gets the address of the value and passes on
    /// what lies there, because a caller doesn't know how to pass a value whose type the view hides.
    Consuming(MirCallableSelection),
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
            Self::Callable(callable) | Self::Consuming(callable) | Self::DefaultValue { callable, .. } => callable,
        }
    }

    /// Returns the parameter provider when this entry evaluates an omitted argument.
    pub const fn default_provider(&self) -> Option<bray_symbols::DefaultValueProvider> {
        match self {
            Self::Callable(_) | Self::Consuming(_) => None,
            Self::DefaultValue { provider, .. } => {
                Some(bray_symbols::DefaultValueProvider::CallableParameter(*provider))
            }
        }
    }
}

/// What a box of a trait view keeps from the box of the stored value, whose type the view hides.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirHiddenOwner {
    /// The type of the box of the stored value. The view ends its value by destroying a box of this type, and once the
    /// value has left, it releases the storage of such a box.
    pub ty: bray_symbols::TypeId,
    /// The shared and the mutable borrow with which the storage policy reaches the stored value.
    pub borrows: [MirCallableSelection; 2],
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
    presents_result: bool,
    arguments: Arc<[MirCallArgument]>,
    phase_behaviors: Option<Arc<CallablePhaseBehaviors>>,
    contract: Option<Arc<CallableContractTemplate>>,
    constant: Option<Arc<MirConstantCall>>,
    dispatch_witnesses: Arc<[ImplementationInstanceId]>,
    trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
    conversion: Option<bray_symbols::TypeId>,
    takes_present_completion: bool,
    completes_directly: bool,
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

    /// Keeps whether the call returns the `T?` of a trait member where the declaration that it selected says `T`.
    pub const fn with_presented_result(mut self, presents_result: bool) -> Self {
        self.presents_result = presents_result;

        self
    }

    /// Whether the call returns the `T?` of a trait member where the declaration that it selected says `T`. The contract
    /// of that declaration speaks of the `T`.
    pub const fn presents_result(&self) -> bool {
        self.presents_result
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
            && self.conversion.is_none()
            && !self.has_non_unwinding_invocation()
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
        conversion: Option<bray_symbols::TypeId>,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            cleanup: false,
            invocation: bray_symbols::CallableInvocation::for_abi(target.abi()),
            target,
            result,
            presents_result: false,
            arguments: shared_slice(arguments),
            phase_behaviors: phase_behaviors.map(Arc::new),
            contract: None,
            constant: None,
            dispatch_witnesses: sorted_unique_shared_slice(dispatch_witnesses),
            trait_dispatch,
            conversion,
            takes_present_completion: false,
            completes_directly: false,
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
            presents_result: false,
            arguments: shared_slice(arguments.into_iter().enumerate().map(|(ordinal, value)| {
                MirCallArgument::positional(u32::try_from(ordinal).unwrap_or(u32::MAX), value)
            })),
            phase_behaviors: None,
            contract: None,
            constant: None,
            dispatch_witnesses: Arc::from([]),
            trait_dispatch: None,
            conversion: None,
            takes_present_completion: false,
            completes_directly: false,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Returns a call of a trait member that reaches the function which a trait view holds for the member.
    pub fn with_view_method(mut self, method: MirCallTarget) -> Self {
        self.target = method;
        self.trait_dispatch = None;

        self
    }

    /// Returns a protocol call dispatched through one surrounding generic constraint.
    pub const fn with_trait_dispatch(mut self, dispatch: bray_symbols::ImplementationRequirementKey) -> Self {
        self.trait_dispatch = Some(dispatch);

        self
    }

    /// Returns a call whose future produces `T`, while the frame of the async function that it calls completes with the
    /// present state of a `T?`.
    pub const fn with_present_completion(mut self) -> Self {
        self.takes_present_completion = true;

        self
    }

    /// Whether the future of the call takes the `T` out of the `T?` that the called async function completes with.
    pub const fn takes_present_completion(&self) -> bool {
        self.takes_present_completion
    }

    /// Returns the call that replaces an await of this one. It enters the async function, which never suspends, as an
    /// ordinary function that returns its completion.
    pub(crate) fn completing_directly(self, completion: bray_symbols::TypeId) -> Self {
        Self {
            result: BoundCallResult::Immediate(completion),
            // They describe the creation of a future.
            phase_behaviors: None,
            contract: None,
            completes_directly: true,
            ..self
        }
    }

    /// Whether the call enters an async function that never suspends as an ordinary function.
    pub const fn completes_directly(&self) -> bool {
        self.completes_directly
    }

    /// Returns a protocol call that a built-in conversion to `target` realizes after specialization.
    pub const fn with_conversion(mut self, target: bray_symbols::TypeId) -> Self {
        self.conversion = Some(target);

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
            presents_result: false,
            arguments: shared_slice(arguments),
            phase_behaviors: Some(Arc::new(phase_behaviors)),
            contract: contract.map(Arc::new),
            constant: None,
            dispatch_witnesses: sorted_unique_shared_slice(dispatch_witnesses),
            trait_dispatch,
            conversion: None,
            takes_present_completion: false,
            completes_directly: false,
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

        let selection = MirCallableSelection::new(
            *reference,
            self.trait_dispatch,
            self.conversion,
            self.dispatch_witnesses
                .iter()
                .copied()
                .chain(self.witnesses.iter().map(|selection| selection.witness())),
        );

        Some(MirCallableSelection {
            completes_directly: self.completes_directly,
            ..selection
        })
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

    /// Returns the target type of the built-in conversion available for concrete protocol realization.
    pub const fn conversion(&self) -> Option<bray_symbols::TypeId> {
        self.conversion
    }

    /// Returns exact implementation requirements and witnesses in canonical order.
    pub fn witnesses(&self) -> &[SelectedImplementationWitness] {
        &self.witnesses
    }
}
