use std::sync::Arc;

use bray_symbols::{
    CallableAbi, CallableInstanceData, ConstantTermId, TypeId, UnionVariantSymbolId,
};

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

/// The receiver identity for which pure, total, successful finalization was proved.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CompletedFinalizer {
    /// Every valid value of this type completes without running its finalizer.
    Type(TypeId),
    /// This stored value completes at the specified ownership end.
    Storage {
        /// Ownership-end occurrence carrying the proof.
        exit: crate::AnyBoundNodeId,
        /// Receiver storage whose current state satisfies the proof.
        access: crate::StorageAccessId,
    },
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

        let receiver = signature
            .receiver()
            .expect("checked lifecycle signature retains its receiver");

        Ok(Self {
            callable,
            abi: selected.abi(),
            phase_behaviors: Arc::new(
                selected
                    .phase_behaviors()
                    .clone()
                    .with_signature_cancellation(selected.abi()),
            ),
            receiver: receiver.mode().input_type(values, receiver.ty())?,
            result: crate::BoundCallResult::from_execution(
                values,
                symbols,
                selected.execution(),
                signature.result(),
            )?,
        })
    }

    /// Replaces the signature cancellation with the checked behavior of the lifecycle body.
    pub fn with_checked_cancellation(
        mut self,
        cancellation: bray_symbols::CurrentRunCancellation,
    ) -> Self {
        self.phase_behaviors = Arc::new(
            (*self.phase_behaviors)
                .clone()
                .with_invocation_current_run_cancellation(cancellation),
        );

        self
    }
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
    /// Resolve the initialized prefix of a generator.
    Generator(TypeId),
    /// Visit a raw buffer's initialized prefix or release its recognized representation.
    RawBuffer(TypeId),
    /// Release retained string bytes.
    ReleaseString,
    /// Destroy an owned panic report.
    DestroyReport,
    /// Resolve a task using the operation selected by the requested phase.
    Task,
    /// Resolve an inactive computation through its described captured state.
    Future,
}

impl LifecycleAction {
    /// Returns local invocations in execution order, preserving repeated calls.
    /// Structural children retain their own selected actions and cleanup allowances.
    pub fn local_calls(&self) -> impl Iterator<Item = LifecycleCallable> {
        let calls = match self {
            Self::Call(callable) => [Some(callable.clone()), None],
            Self::Owned {
                borrow, release, ..
            } => [Some(borrow.clone()), release.clone()],
            Self::None
            | Self::Resolve
            | Self::Members(_)
            | Self::Alternatives(_)
            | Self::Nullable(_)
            | Self::Array { .. }
            | Self::Generator(_)
            | Self::RawBuffer(_)
            | Self::ReleaseString
            | Self::DestroyReport
            | Self::Task
            | Self::Future => [None, None],
        };

        calls.into_iter().flatten()
    }
}
