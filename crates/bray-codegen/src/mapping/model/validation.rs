use std::collections::BTreeSet;

use crate::{CodegenSymbolKey, CodegenSymbolMapping, CodegenUnit, FOREIGN_CALLBACK_RUNTIME_ROLES};
use bray_ir::{
    MirAsyncOperation, MirFrameInitializer, MirHostOperation, MirOperationKind,
    MirRuntimeReference, MirSourceAnchor, MirTerminatorKind,
};
use bray_runtime_interface::RuntimeAbiRole;

/// Returns source anchors directly demanded by one code generation unit.
pub fn demanded_debug_sources(unit: &CodegenUnit) -> BTreeSet<MirSourceAnchor> {
    unit.mir_units()
        .flat_map(|mir| {
            mir.blocks()
                .iter()
                .map(bray_ir::MirBlock::source)
                .chain(mir.storages().iter().map(bray_ir::MirStorage::source))
                .chain(mir.values().iter().map(bray_ir::MirValue::source))
                .chain(mir.operations().iter().map(bray_ir::MirOperation::source))
                .chain(mir.blocks().iter().map(|block| block.terminator().source()))
        })
        .cloned()
        .collect()
}

/// Returns private runtime symbols directly demanded by one code generation unit.
pub fn demanded_runtime_references(unit: &CodegenUnit) -> BTreeSet<MirRuntimeReference> {
    unit.mir_units()
        .flat_map(demanded_runtime_references_for_mir)
        .collect()
}

/// Returns private runtime symbols directly demanded by one MIR definition.
pub fn demanded_runtime_references_for_mir(
    mir: &bray_ir::MirUnit,
) -> BTreeSet<MirRuntimeReference> {
    let runtime_abi = mir.target().runtime_abi();
    let boundary_panic = boundary_panic_propagation_is_demanded(mir);

    let asynchronous_root = mir.operations().iter().any(|operation| {
        matches!(
            operation.kind(),
            MirOperationKind::Host(MirHostOperation::ExecuteRoot {
                execution: bray_runtime_interface::RootExecution::Asynchronous { .. },
                ..
            })
        )
    });

    let owns_collection = mir
        .operations()
        .iter()
        .any(|operation| operation.kind().owns_cleanup_collection());

    // A test host configures its execution through its adapter before lane startup.
    let configures_test_execution = matches!(
        mir.kind(),
        bray_ir::MirUnitKind::ExecutableHost(host)
            if host.requirements().requires_role(RuntimeAbiRole::TestExecutionConfiguration)
    );

    mir.operations()
        .iter()
        .flat_map(|operation| operation_runtime_references(operation.kind(), runtime_abi))
        .chain(mir.blocks().iter().flat_map(|block| {
            terminator_runtime_references(block.terminator().kind(), runtime_abi)
        }))
        .chain(
            mir.operations()
                .iter()
                .flat_map(|operation| operation.kind().helper_references())
                .filter_map(|helper| helper.runtime_role())
                .map(|role| MirRuntimeReference::new(role, runtime_abi))
                .map(Some),
        )
        .chain(
            mir.operations()
                .iter()
                .filter_map(|operation| match operation.kind() {
                    MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                        initializer, ..
                    }) => frame_creation_runtime_role(initializer),
                    _ => None,
                })
                .map(|role| Some(MirRuntimeReference::new(role, runtime_abi))),
        )
        .chain(boundary_panic.then_some(Some(MirRuntimeReference::new(
            bray_runtime_interface::RuntimeAbiRole::PanicPropagation,
            runtime_abi,
        ))))
        .chain(
            [
                RuntimeAbiRole::OutgoingActivation,
                RuntimeAbiRole::ActivationPublication,
                RuntimeAbiRole::CleanupStorageRelease,
            ]
            .into_iter()
            .filter(|_| mir.frame_descriptor().is_some())
            .map(|role| Some(MirRuntimeReference::new(role, runtime_abi))),
        )
        .chain(
            [
                RuntimeAbiRole::OutgoingAdmission,
                RuntimeAbiRole::OutgoingDischarge,
                // A rejected root frame still broadcasts and resolves its inactive cleanup.
                RuntimeAbiRole::InactiveFrameBroadcast,
                RuntimeAbiRole::InactiveFrameResolution,
            ]
            .into_iter()
            .filter(|_| asynchronous_root)
            .map(|role| Some(MirRuntimeReference::new(role, runtime_abi))),
        )
        .chain(
            [
                RuntimeAbiRole::CleanupShieldEnter,
                RuntimeAbiRole::CleanupShieldLeave,
            ]
            .into_iter()
            .filter(|_| owns_collection)
            .map(|role| Some(MirRuntimeReference::new(role, runtime_abi))),
        )
        .chain(configures_test_execution.then_some(Some(MirRuntimeReference::new(
            RuntimeAbiRole::TestExecutionConfiguration,
            runtime_abi,
        ))))
        .flatten()
        .collect()
}

fn boundary_panic_propagation_is_demanded(mir: &bray_ir::MirUnit) -> bool {
    mir.blocks().iter().any(|block| {
        let checked_call = matches!(
            block.terminator().kind(),
            MirTerminatorKind::CheckCallOutcome { .. }
        )
        .then(|| block.operations().last().copied())
        .flatten();

        block.operations().iter().any(|operation| {
            Some(*operation) != checked_call
                && mir.operation(*operation).is_some_and(|operation| {
                    matches!(
                        operation.kind(),
                        MirOperationKind::Call(call) if call.may_propagate_panic()
                    )
                })
        })
    })
}

/// Returns runtime roles required by an operation's frame initializer mapping.
pub fn frame_creation_runtime_role(initializer: &MirFrameInitializer) -> Option<RuntimeAbiRole> {
    match initializer {
        MirFrameInitializer::Callable(_) => None,
        MirFrameInitializer::TaskObservation { .. } => {
            Some(RuntimeAbiRole::TaskObservationCreation)
        }
    }
}

/// Returns runtime roles required by a mapped callable symbol.
pub fn mapped_symbol_runtime_roles(
    native_entry: Option<bray_runtime_interface::NativeEntryKind>,
    native_outcome_boundary: bool,
) -> impl Iterator<Item = RuntimeAbiRole> {
    FOREIGN_CALLBACK_RUNTIME_ROLES
        .into_iter()
        .filter(move |role| match native_entry {
            Some(bray_runtime_interface::NativeEntryKind::ForeignCallback) => true,
            Some(
                bray_runtime_interface::NativeEntryKind::ThreadStorageExit
                | bray_runtime_interface::NativeEntryKind::RuntimeStatus
                | bray_runtime_interface::NativeEntryKind::RuntimeIdentity
                | bray_runtime_interface::NativeEntryKind::RuntimeValue,
            ) => *role == RuntimeAbiRole::PanicReporting,
            Some(bray_runtime_interface::NativeEntryKind::EntryStatus) => {
                *role == RuntimeAbiRole::PanicReporting
            }
            None => false,
        })
        .chain(
            std::iter::once(RuntimeAbiRole::PanicReportSuppression).filter(move |_| {
                native_entry == Some(bray_runtime_interface::NativeEntryKind::EntryStatus)
            }),
        )
        .chain(
            std::iter::once(RuntimeAbiRole::PanicPropagation)
                .filter(move |_| native_outcome_boundary),
        )
}

/// Returns runtime symbols demanded by the unit and its mapped callable symbols.
pub fn mapped_runtime_references(
    unit: &CodegenUnit,
    symbols: &[CodegenSymbolMapping],
    callables: &[crate::CodegenCallableMapping],
) -> BTreeSet<MirRuntimeReference> {
    let mut references = demanded_runtime_references(unit);

    let native_entries = symbols.iter().filter_map(|symbol| {
        matches!(
            symbol.key(),
            CodegenSymbolKey::Instance(instance)
                if unit.instances().iter().any(|member| member.key() == instance)
        )
        .then(|| {
            symbol
                .native_entry()
                .map(crate::CodegenNativeEntryMapping::kind)
        })
        .flatten()
    });

    let native_outcome_boundary = symbols.iter().any(|symbol| {
        matches!(symbol.key(), CodegenSymbolKey::Instance(instance)
        if unit.instances().iter().any(|member| {
            member.key() == instance
                && (symbol.signature().abi() != bray_symbols::CallableAbi::Bray
                    || member.protected_frame_identity().is_some()
                    || (matches!(member.key().template(), bray_ir::MirUnitKey::GeneratedLifecycle(_))
                        && !symbol.signature().has_panic_report_context()))
        }))
    });

    references.extend(
        native_entries
            .map(Some)
            .chain([None])
            .flat_map(|entry| mapped_symbol_runtime_roles(entry, native_outcome_boundary))
            .map(|role| MirRuntimeReference::new(role, unit.target().runtime_abi())),
    );

    references.extend(
        callables
            .iter()
            .filter_map(|callable| match callable.intrinsic_operation() {
                Some(crate::IntrinsicCall::Binary(operator)) => operator.runtime_role(),
                _ => None,
            })
            .map(|role| MirRuntimeReference::new(role, unit.target().runtime_abi())),
    );

    references
}

fn operation_runtime_references(
    operation: &MirOperationKind,
    abi: bray_runtime_interface::RuntimeAbiVersion,
) -> impl Iterator<Item = Option<MirRuntimeReference>> {
    let references = match operation {
        MirOperationKind::TakeIncomingReport { .. } => [None, None, None],
        MirOperationKind::AdmitOutgoing { runtime, .. }
        | MirOperationKind::DischargeOutgoing { runtime, .. }
        | MirOperationKind::SuppressReport { runtime, .. } => [Some(*runtime), None, None],
        MirOperationKind::Async(
            MirAsyncOperation::BroadcastInactiveFrame { runtime, .. }
            | MirAsyncOperation::ResolveInactiveFrame { runtime, .. }
            | MirAsyncOperation::QuiesceInactiveFrame { runtime, .. }
            | MirAsyncOperation::DestroyInactiveFrame { runtime, .. },
        ) => [
            Some(*runtime),
            Some(MirRuntimeReference::new(
                bray_runtime_interface::RuntimeAbiRole::ActivationCallback,
                abi,
            )),
            Some(MirRuntimeReference::new(
                bray_runtime_interface::RuntimeAbiRole::ActivationActionReadiness,
                abi,
            )),
        ],
        MirOperationKind::Memory(operation) => {
            let mut roles = operation.runtime_roles();

            std::array::from_fn(|_| roles.next().map(|role| MirRuntimeReference::new(role, abi)))
        }
        MirOperationKind::Binary { operator, .. } => [
            operator
                .runtime_role()
                .map(|role| MirRuntimeReference::new(role, abi)),
            None,
            None,
        ],
        MirOperationKind::Call(call) if call.is_cleanup() => [
            Some(MirRuntimeReference::new(
                bray_runtime_interface::RuntimeAbiRole::OutgoingActivation,
                abi,
            )),
            Some(MirRuntimeReference::new(
                bray_runtime_interface::RuntimeAbiRole::OutgoingRetirement,
                abi,
            )),
            None,
        ],
        MirOperationKind::Call(call) => match call.target() {
            bray_ir::MirCallTarget::Runtime(runtime) => [Some(*runtime), None, None],
            bray_ir::MirCallTarget::Direct(_)
            | bray_ir::MirCallTarget::Lifecycle { .. }
            | bray_ir::MirCallTarget::DefaultValue { .. }
            | bray_ir::MirCallTarget::Predicate(_)
            | bray_ir::MirCallTarget::Indirect { .. } => [None, None, None],
        },
        MirOperationKind::Async(MirAsyncOperation::TransferCleanupIncident { runtime, .. }) => [
            Some(*runtime),
            Some(MirRuntimeReference::new(
                RuntimeAbiRole::CleanupStorageClaim,
                abi,
            )),
            Some(MirRuntimeReference::new(
                RuntimeAbiRole::CleanupStorageRelease,
                abi,
            )),
        ],
        MirOperationKind::Async(MirAsyncOperation::StartTask {
            allocation, start, ..
        }) => [
            Some(*allocation),
            Some(*start),
            Some(MirRuntimeReference::new(
                RuntimeAbiRole::TaskAdmissionFailure,
                abi,
            )),
        ],
        MirOperationKind::Async(MirAsyncOperation::CreateFrame {
            initializer: bray_ir::MirFrameInitializer::TaskObservation { runtime, .. },
            ..
        }) => [Some(*runtime), None, None],
        MirOperationKind::Host(MirHostOperation::ResolveRootTerminal {
            completion,
            panic,
            entry_failure,
            ..
        }) => [Some(*completion), Some(*panic), Some(*entry_failure)],
        MirOperationKind::Async(
            MirAsyncOperation::ResumeFrame { runtime, .. }
            | MirAsyncOperation::RequestTaskCancellation { runtime, .. }
            | MirAsyncOperation::ObserveCurrentRunCancellation { runtime }
            | MirAsyncOperation::ResolveTask { runtime, .. },
        )
        | MirOperationKind::Host(
            MirHostOperation::InitializeRuntime { runtime }
            | MirHostOperation::ExecuteRoot { runtime, .. }
            | MirHostOperation::SelectTestEntry { runtime, .. }
            | MirHostOperation::ObserveRootTerminal { runtime, .. }
            | MirHostOperation::ReportCleanupIncidents { runtime },
        ) => [Some(*runtime), None, None],
        MirOperationKind::Host(MirHostOperation::StructuredShutdown { execution, runtime }) => {
            [Some(*runtime), *execution, None]
        }
        MirOperationKind::AnonymousCallable(_)
        | MirOperationKind::DeclaredCallable(_)
        | MirOperationKind::Store { .. }
        | MirOperationKind::Borrow { .. }
        | MirOperationKind::TraitView { .. }
        | MirOperationKind::TraitViewMethod { .. }
        | MirOperationKind::Unary { .. }
        | MirOperationKind::Aggregate(_)
        | MirOperationKind::Construct(_)
        | MirOperationKind::Convert { .. }
        | MirOperationKind::NumericConversion { .. }
        | MirOperationKind::NullableQuery(_)
        | MirOperationKind::PatternProjection { .. }
        | MirOperationKind::Text(_)
        | MirOperationKind::PanicReport(_)
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::Destroy { .. }
        | MirOperationKind::Cleanup { .. }
        | MirOperationKind::Host(
            MirHostOperation::MaterializeStatic { .. }
            | MirHostOperation::BeginProductEntry
            | MirHostOperation::BeginStaticCleanup,
        )
        | MirOperationKind::Async(
            MirAsyncOperation::CreateFrame {
                initializer: bray_ir::MirFrameInitializer::Callable(_),
                ..
            }
            | MirAsyncOperation::PublishTerminalState { .. }
            | MirAsyncOperation::MoveInactiveFrame { .. }
            | MirAsyncOperation::ComposeAwaitedFrame { .. }
            | MirAsyncOperation::CommitAwaitedCompletion { .. }
            | MirAsyncOperation::ObserveFrameCancellation
            | MirAsyncOperation::DestroyTerminalTask { .. },
        ) => [None, None, None],
    };

    let owner_release = match operation {
        MirOperationKind::Async(MirAsyncOperation::StartTask { .. }) => {
            Some(RuntimeAbiRole::TaskDestruction)
        }
        MirOperationKind::Async(MirAsyncOperation::TransferCleanupIncident { .. }) => {
            Some(RuntimeAbiRole::ProviderReferenceRelease)
        }
        _ => None,
    };

    references
        .into_iter()
        .chain(owner_release.map(|role| Some(MirRuntimeReference::new(role, abi))))
}

fn terminator_runtime_references(
    terminator: &MirTerminatorKind,
    runtime_abi: bray_runtime_interface::RuntimeAbiVersion,
) -> [Option<MirRuntimeReference>; 3] {
    match terminator {
        MirTerminatorKind::Suspend {
            registration, wake, ..
        } => [Some(*registration), Some(*wake), None],
        MirTerminatorKind::PropagatePanic { runtime, .. }
        | MirTerminatorKind::PropagateCancellation { runtime, .. } => [Some(*runtime), None, None],
        MirTerminatorKind::Return {
            report: Some(_), ..
        } => [
            Some(MirRuntimeReference::new(
                RuntimeAbiRole::PanicReporting,
                runtime_abi,
            )),
            None,
            None,
        ],
        MirTerminatorKind::Goto(_)
        | MirTerminatorKind::Branch { .. }
        | MirTerminatorKind::PatternBranch { .. }
        | MirTerminatorKind::RangeIterate { .. }
        | MirTerminatorKind::Switch { .. }
        | MirTerminatorKind::InlineAssembly(_)
        | MirTerminatorKind::Return { .. }
        | MirTerminatorKind::Unreachable
        | MirTerminatorKind::ForwardRunResult { .. }
        | MirTerminatorKind::CheckCallOutcome { .. }
        | MirTerminatorKind::TakeCallReport { .. }
        | MirTerminatorKind::BeginCleanup(_)
        | MirTerminatorKind::ContinueCleanup(_)
        | MirTerminatorKind::Panic { .. }
        | MirTerminatorKind::CancelCurrentRun { .. } => [None, None, None],
    }
}

#[cfg(test)]
mod tests {
    use bray_runtime_interface::{BinarySymbolName, RuntimeAbiRole};
    use std::collections::BTreeSet;

    use crate::test_support::codegen_request;
    use crate::{
        CodegenLinkage, CodegenNativeEntryMapping, CodegenSymbolMapping, mapped_runtime_references,
    };

    #[test]
    fn indirect_frame_creation_uses_its_callable_value() {
        let call = bray_ir::MirCall::imported(
            bray_ir::MirCallTarget::Indirect {
                callee: bray_ir::MirOperand::Value(bray_ir::MirValueId::from_slot(
                    bray_ir::MirUnitId::new(0),
                    0,
                )),
                abi: bray_symbols::CallableAbi::Bray,
            },
            bray_bound_tree::BoundCallResult::Immediate(bray_testing::test_mir_type()),
            [],
            None,
            [],
            None,
            None,
            [],
        );

        assert_eq!(
            super::frame_creation_runtime_role(&bray_ir::MirFrameInitializer::Callable(call)),
            None,
        );
    }

    #[test]
    fn callback_runtime_roles_follow_explicit_native_entry() {
        let fixture = codegen_request();
        let request = fixture.request();

        let symbol = request
            .mappings()
            .symbols()
            .first()
            .unwrap_or_else(|| panic!("fixture must map one symbol"));

        let direct = CodegenSymbolMapping::new(
            symbol.key().clone(),
            symbol.name().clone(),
            CodegenLinkage::Fallback,
            symbol.signature().clone(),
        );

        let references =
            mapped_runtime_references(request.unit(), std::slice::from_ref(&direct), &[]);

        assert!(
            !references
                .iter()
                .any(|reference| reference.role() == RuntimeAbiRole::ForeignCallbackExecution)
        );

        let callback = direct.with_native_entry(CodegenNativeEntryMapping::new(
            BinarySymbolName::try_new("native_callback")
                .unwrap_or_else(|| panic!("native callback symbol must validate")),
            CodegenLinkage::Export,
        ));

        let references = mapped_runtime_references(request.unit(), &[callback], &[]);

        for role in crate::FOREIGN_CALLBACK_RUNTIME_ROLES {
            assert!(references.iter().any(|reference| reference.role() == role));
        }
    }

    #[test]
    fn terminal_thread_callbacks_report_panics_without_recursive_attachment() {
        for kind in [
            bray_runtime_interface::NativeEntryKind::ThreadStorageExit,
            bray_runtime_interface::NativeEntryKind::RuntimeStatus,
            bray_runtime_interface::NativeEntryKind::RuntimeIdentity,
        ] {
            let roles: BTreeSet<_> =
                super::mapped_symbol_runtime_roles(Some(kind), false).collect();

            assert_eq!(roles, BTreeSet::from([RuntimeAbiRole::PanicReporting]));
        }
    }

    #[test]
    fn entry_cleanup_preserves_body_reports_without_recursive_entry() {
        let roles: BTreeSet<_> = super::mapped_symbol_runtime_roles(
            Some(bray_runtime_interface::NativeEntryKind::EntryStatus),
            false,
        )
        .collect();

        assert_eq!(
            roles,
            BTreeSet::from([
                RuntimeAbiRole::PanicReporting,
                RuntimeAbiRole::PanicReportSuppression,
            ])
        );
    }

    #[test]
    fn fixed_native_outcome_boundaries_demand_terminal_propagation() {
        let roles: BTreeSet<_> = super::mapped_symbol_runtime_roles(None, true).collect();

        assert_eq!(roles, BTreeSet::from([RuntimeAbiRole::PanicPropagation]));
    }

    #[test]
    fn hidden_outcome_context_alone_does_not_demand_terminal_reporting() {
        let fixture = codegen_request();
        let request = fixture.request();

        let symbol = request
            .mappings()
            .symbols()
            .first()
            .unwrap_or_else(|| panic!("fixture must map one symbol"));

        let direct = CodegenSymbolMapping::new(
            symbol.key().clone(),
            symbol.name().clone(),
            CodegenLinkage::Fallback,
            symbol.signature().clone().with_panic_report_context(),
        );

        let references = mapped_runtime_references(request.unit(), &[direct], &[]);

        assert!(
            !references
                .iter()
                .any(|reference| reference.role() == RuntimeAbiRole::PanicPropagation)
        );
    }
}
