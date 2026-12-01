use bray_bound_tree::BoundCallResult;
use bray_ir::{
    MirAsyncOperation, MirCall, MirCallTarget, MirCallableReference, MirCapacityError,
    MirFrameInitializer, MirFrameReference, MirOperand, MirOperationCommit, MirOperationKind,
    MirPlace, MirValueId,
};
use bray_symbols::{BorrowKind, TypeId};

/// Expands a selected invocation through the caller's ownership-aware operation sink.
#[expect(
    clippy::too_many_arguments,
    reason = "lifecycle calls preserve selected callable, receiver, result, destruction, and emission contracts"
)]
pub(crate) fn lower_lifecycle_call(
    callable: MirCallableReference,
    dispatch: Option<bray_symbols::TraitConstraintDispatch>,
    receiver_type: TypeId,
    place: MirPlace,
    borrow: Option<BorrowKind>,
    result: BoundCallResult,
    cleanup: bool,
    destruction: Option<MirOperand>,
    phase_behaviors: std::sync::Arc<bray_symbols::CallablePhaseBehaviors>,
    mut emit: impl FnMut(
        MirOperationKind,
        Option<TypeId>,
    ) -> Result<MirOperationCommit, MirCapacityError>,
) -> Result<MirValueId, MirCapacityError> {
    let receiver = match borrow {
        Some(kind) => {
            let commit = emit(
                MirOperationKind::Borrow { kind, place },
                Some(receiver_type),
            )?;

            MirOperand::Value(
                commit
                    .result()
                    .expect("value-producing MIR operation must publish a result"),
            )
        }
        None => MirOperand::Move(place),
    };

    let arguments = std::iter::once(receiver).chain(destruction);

    let mut call = MirCall::protocol(MirCallTarget::Direct(callable), result, arguments, [])
        .with_cleanup(cleanup)
        .with_phase_behaviors(phase_behaviors);

    if let Some(dispatch) = dispatch {
        call = call.with_trait_dispatch(dispatch);
    }

    let operation = match result {
        BoundCallResult::Immediate(_) => MirOperationKind::Call(call),
        BoundCallResult::LazyFuture(_) => MirOperationKind::Async(MirAsyncOperation::CreateFrame {
            frame: MirFrameReference::Erased,
            initializer: MirFrameInitializer::Callable(call),
        }),
    };

    let commit = emit(operation, Some(result.ty()))?;

    Ok(commit
        .result()
        .expect("value-producing MIR operation must publish a result"))
}
