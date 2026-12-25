use std::sync::Arc;

use bray_symbols::{CallableAbi, CallableInstanceData, ConstantTermId, TypeId, UnionVariantSymbolId};

/// The ownership operation whose implementation is selected by checking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecyclePhase {
    /// Invoke whole-value graceful finalization.
    Finalize,
    /// Resolve child runs while retaining an error for later incident destruction.
    Quiesce,
    /// Destroy the remaining represented value.
    Destroy,
    /// Broadcast cancellation before resolving owners.
    Cancel,
    /// Finalize and destroy an owner.
    Resolve,
}

/// One selected lifecycle invocation with its substituted signature.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct LifecycleCallable {
    /// Exact selected implementation.
    pub callable: CallableInstanceData,
    /// Calling convention of the selected implementation.
    pub abi: CallableAbi,
    /// Receiver argument type, including its borrow mode.
    pub receiver: TypeId,
    /// Checked immediate result or inactive future produced by the invocation.
    pub result: crate::BoundCallResult,
    /// Checked behavior of invocation and deferred execution.
    pub phase_behaviors: Arc<bray_symbols::CallablePhaseBehaviors>,
}

impl LifecycleCallable {
    /// Retains a checked lifecycle selection without resolving its signature again.
    pub fn from_signature(
        values: &bray_symbols::SemanticValueStore,
        symbols: &bray_symbols::AvailableCompilerKnownSymbols,
        callable: CallableInstanceData,
        signature: &bray_symbols::CallableSignature,
    ) -> Result<Self, bray_symbols::SemanticValueStoreError> {
        let data = values.type_data(signature.callable_type());

        let bray_symbols::TypeData::Callable(selected) = data else {
            panic!("checked lifecycle signature retains its callable type");
        };

        let receiver = signature.receiver().expect("checked lifecycle signature retains its receiver");

        Ok(Self {
            callable,
            abi: selected.abi(),
            phase_behaviors: Arc::new(selected.phase_behaviors().clone()),
            receiver: receiver.mode().input_type(values, receiver.ty())?,
            result: crate::BoundCallResult::from_execution(values, symbols, selected.execution(), signature.result())?,
        })
    }
}

/// The parts of a recognized slot buffer and the methods of its occupancy that say which of its slots hold an element.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlotBufferLifecycle {
    /// Type of the raw buffer that owns the memory of the slots, whose own prefix stays empty.
    pub buffer: TypeId,
    /// Type of an element.
    pub element: TypeId,
    /// Type of the value that records which slots hold an element.
    pub occupancy: TypeId,
    /// Returns the end of the next slot to visit, or zero after the last one.
    pub next: LifecycleCallable,
    /// Records that a slot holds no element any more.
    pub vacate: LifecycleCallable,
}

/// The selected local action for one type and lifecycle phase.
/// Child types retain separate ownership identities and are selected on demand.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LifecycleAction {
    /// This phase has no work.
    None,
    /// Invoke the selected whole-value implementation.
    Call(LifecycleCallable),
    /// Resolve whole-value finalization followed by destruction.
    Resolve,
    /// Visit represented members in reverse declaration order.
    Members(Arc<[TypeId]>),
    /// Visit only the active union payload.
    Alternatives(Arc<[(UnionVariantSymbolId, Arc<[TypeId]>)]>),
    /// Visit the payload only when present.
    Nullable(TypeId),
    /// Traverse elements in reverse index order.
    Array {
        /// Element type selected for each iteration.
        element: TypeId,
        /// Checked symbolic extent.
        length: ConstantTermId,
    },
    /// Resolve an owned target through its storage policy.
    Owned {
        /// Concrete storage policy type.
        storage: TypeId,
        /// Type of the stored owner.
        target: TypeId,
        /// Selected mutable projection of the initialized target.
        borrow: LifecycleCallable,
        /// Selected storage release after compiler-owned target destruction.
        release: Option<LifecycleCallable>,
    },
    /// Destroy the value that a box of a trait view hides, as the view itself knows how.
    Hidden,
    /// Resolve the initialized prefix of a generator.
    Generator(TypeId),
    /// Visit a raw buffer's initialized prefix or release its recognized representation.
    RawBuffer(TypeId),
    /// Visit the slots of a buffer that hold an element, or end them with the memory and the occupancy.
    SlotBuffer(SlotBufferLifecycle),
    /// Release retained string bytes.
    ReleaseString,
    /// Destroy an owned panic report.
    DestroyReport,
    /// Resolve a task with this completion type, using the operation selected by the requested phase.
    Task(TypeId),
    /// Resolve an inactive computation through its described captured state.
    Future,
}

impl LifecycleAction {
    /// Returns whether the action works on elements in memory that the value owns.
    pub const fn visits_buffer(&self) -> bool {
        matches!(self, Self::RawBuffer(_) | Self::Generator(_) | Self::SlotBuffer(_))
    }

    /// Returns local invocations that can fail or wait, in execution order, preserving repeated calls.
    /// Structural children retain their own selected actions and cleanup allowances.
    pub fn local_calls(&self) -> impl Iterator<Item = LifecycleCallable> {
        let calls = match self {
            Self::Call(callable) => [Some(callable.clone()), None],
            Self::Owned { borrow, release, .. } => [Some(borrow.clone()), release.clone()],
            Self::None
            | Self::Resolve
            | Self::Members(_)
            | Self::Alternatives(_)
            | Self::Nullable(_)
            | Self::Array { .. }
            | Self::Hidden
            | Self::Generator(_)
            | Self::RawBuffer(_)
            | Self::SlotBuffer(_)
            | Self::ReleaseString
            | Self::DestroyReport
            | Self::Task(_)
            | Self::Future => [None, None],
        };

        calls.into_iter().flatten()
    }
}
