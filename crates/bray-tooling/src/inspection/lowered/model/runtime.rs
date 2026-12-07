use bray_ir::{
    MirAsyncOperation, MirFrameInitializer, MirFrameReference, MirHostOperation, MirRuntimeReference,
    MirTaskTerminalState,
};

use super::data::MirInspectionModelError;
use super::operation::{MirInspectionContext, OperationParts};
use super::selection::{call_parts, callable_reference};
use super::text::{digest_text, format_abi};

pub(super) fn async_operation(
    operation: &MirAsyncOperation,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<&'static str, MirInspectionModelError> {
    let kind = match operation {
        MirAsyncOperation::CreateFrame { frame, initializer } => {
            frame_reference("frame", *frame, parts);

            match initializer {
                MirFrameInitializer::Callable(call) => {
                    parts.attribute("initializer", "callable");
                    call_parts(call, parts, context)?;
                }
                MirFrameInitializer::TaskObservation { task, result, request_cancellation, .. } => {
                    parts.attribute("initializer", "task_observation");
                    parts.attribute("request_cancellation", *request_cancellation);
                    parts.operand("task", task, context)?;
                    parts.r#type("completion", result.completion_type(), context)?;
                    parts.r#type("result", result.future_type(), context)?;
                }
            }

            "create_frame"
        }
        MirAsyncOperation::MoveInactiveFrame { frame, source, destination } => {
            frame_reference("frame", *frame, parts);
            parts.place("source", source, context)?;
            parts.place("destination", destination, context)?;

            "move_inactive_frame"
        }
        MirAsyncOperation::ResumeFrame { state, storage, runtime, frame } => {
            parts.attribute("frame", digest_text(frame.digest()));
            parts.attribute("state", state.raw());
            parts.attribute("storage", storage.slot());
            runtime_reference("runtime", *runtime, parts);

            "resume_frame"
        }
        MirAsyncOperation::ComposeAwaitedFrame { parent, child, resume_state, frame, composition } => {
            parts.attribute(
                "composition",
                match composition {
                    bray_ir::MirFrameComposition::Completion(_) => "completion",
                    bray_ir::MirFrameComposition::Abandon => "abandonment",
                    bray_ir::MirFrameComposition::Quiesce => "quiescence",
                },
            );

            if let Some(completion) = composition.completion() {
                parts.attribute("completion_storage", completion.slot());
            }

            parts.attribute("parent_frame", digest_text(parent.digest()));
            parts.attribute("resume_state", resume_state.raw());
            frame_reference("child_frame", *child, parts);
            parts.operand("frame", frame, context)?;

            "compose_awaited_frame"
        }
        MirAsyncOperation::CommitAwaitedCompletion { child, completion } => {
            if let Some(completion) = completion {
                parts.attribute("completion_storage", completion.slot());
            }

            frame_reference("child_frame", *child, parts);

            "commit_awaited_completion"
        }
        MirAsyncOperation::StartTask { frame, value, allocation, start } => {
            frame_reference("frame", *frame, parts);
            runtime_reference("allocation_runtime", *allocation, parts);
            runtime_reference("start_runtime", *start, parts);
            parts.operand("frame", value, context)?;

            "start_task"
        }
        MirAsyncOperation::RequestTaskCancellation { task, runtime } => {
            runtime_reference("runtime", *runtime, parts);
            parts.place("task", task, context)?;

            "request_task_cancellation"
        }
        MirAsyncOperation::ObserveFrameCancellation => "observe_frame_cancellation",
        MirAsyncOperation::ObserveCurrentRunCancellation { runtime } => {
            runtime_reference("runtime", *runtime, parts);

            "observe_current_run_cancellation"
        }
        MirAsyncOperation::ResolveTask { task, runtime, .. } => {
            runtime_reference("runtime", *runtime, parts);
            parts.place("task", task, context)?;

            "resolve_task"
        }
        MirAsyncOperation::PublishTerminalState { state, runtime } => {
            runtime_reference("runtime", *runtime, parts);

            match state {
                MirTaskTerminalState::Completed { value, report } => {
                    parts.attribute("state", "completed");
                    parts.operand("value", value, context)?;

                    if let Some(report) = report {
                        parts.operand("report", report, context)?;
                    }
                }
                MirTaskTerminalState::Cancelled(report) => {
                    parts.attribute("state", "cancelled");
                    parts.operand("report", report, context)?;
                }
                MirTaskTerminalState::Panicked(report) => {
                    parts.attribute("state", "panicked");
                    parts.operand("report", report, context)?;
                }
            }

            "publish_terminal_state"
        }
        MirAsyncOperation::BroadcastInactiveFrame { frame, runtime } => {
            parts.operand("frame", frame, context)?;
            runtime_reference("runtime", *runtime, parts);

            "broadcast_inactive_frame"
        }
        MirAsyncOperation::ResolveInactiveFrame { frame, runtime } => {
            parts.operand("frame", frame, context)?;
            runtime_reference("runtime", *runtime, parts);

            "resolve_inactive_frame"
        }
        MirAsyncOperation::QuiesceInactiveFrame { frame, runtime } => {
            parts.operand("frame", frame, context)?;
            runtime_reference("runtime", *runtime, parts);

            "quiesce_inactive_frame"
        }
        MirAsyncOperation::DestroyInactiveFrame { frame, runtime } => {
            parts.operand("frame", frame, context)?;
            runtime_reference("runtime", *runtime, parts);

            "destroy_inactive_frame"
        }
        MirAsyncOperation::TransferCleanupIncident { incident, report, producer, invocation, runtime } => {
            callable_reference("producer", *producer, parts, context);
            parts.r#type("invocation_result", invocation.ty(), context)?;
            runtime_reference("runtime", *runtime, parts);
            parts.place("incident", incident, context)?;
            parts.place("report", report, context)?;

            "transfer_cleanup_incident"
        }
        MirAsyncOperation::DestroyTerminalTask { task } => {
            parts.operand("task", task, context)?;

            "destroy_terminal_task"
        }
    };

    Ok(kind)
}

fn frame_reference(role: &str, frame: MirFrameReference, parts: &mut OperationParts) {
    match frame {
        MirFrameReference::Known(frame) => {
            parts.attribute(format!("{role}_kind"), "known");
            parts.attribute(role, digest_text(frame.digest()));
        }
        MirFrameReference::Erased => parts.attribute(format!("{role}_kind"), "erased"),
    }
}

pub(super) fn runtime_reference(role: &str, runtime: MirRuntimeReference, parts: &mut OperationParts) {
    parts.attribute(role, runtime.role().as_str());

    let version = runtime.abi_version();

    parts.attribute(format!("{role}_abi"), format_abi(version.major(), version.minor()));
}

pub(super) fn host_operation(operation: &MirHostOperation, parts: &mut OperationParts) -> &'static str {
    match operation {
        MirHostOperation::InitializeRuntime { runtime } => {
            runtime_reference("runtime", *runtime, parts);

            "initialize_runtime"
        }
        MirHostOperation::MaterializeStatic { place } => {
            parts.attribute("storage", place.storage().slot());

            "materialize_static"
        }
        MirHostOperation::SelectTestEntry { entry, runtime } => {
            parts.attribute("entry", entry.slot());
            runtime_reference("runtime", *runtime, parts);

            "select_test_entry"
        }
        MirHostOperation::ExecuteRoot { entry, root, execution, runtime } => {
            parts.attribute("entry", entry.slot());
            parts.attribute("root_kind", root.kind().as_str());

            match execution {
                bray_runtime_interface::RootExecution::Synchronous => {
                    parts.attribute("execution", "synchronous");
                }
                bray_runtime_interface::RootExecution::Asynchronous { frame } => {
                    parts.attribute("execution", "asynchronous");
                    parts.attribute("frame", digest_text(frame.digest()));
                }
            }

            runtime_reference("runtime", *runtime, parts);

            "execute_root"
        }
        MirHostOperation::ObserveRootTerminal { entry, runtime } => {
            parts.attribute("entry", entry.slot());
            runtime_reference("runtime", *runtime, parts);

            "observe_root_terminal"
        }
        MirHostOperation::ResolveRootTerminal { entry, error: _, completion, panic, entry_failure } => {
            parts.attribute("entry", entry.slot());
            runtime_reference("completion", *completion, parts);
            runtime_reference("panic", *panic, parts);
            runtime_reference("entry_failure", *entry_failure, parts);

            "resolve_root_terminal"
        }
        MirHostOperation::ReportCleanupIncidents { runtime } => {
            runtime_reference("runtime", *runtime, parts);

            "report_cleanup_incidents"
        }
        MirHostOperation::BeginProductEntry => "begin_product_entry",
        MirHostOperation::BeginStaticCleanup => "begin_static_cleanup",
        MirHostOperation::StructuredShutdown { execution, runtime } => {
            if let Some(execution) = execution {
                runtime_reference("execution", *execution, parts);
            }

            runtime_reference("runtime", *runtime, parts);

            "structured_shutdown"
        }
    }
}
