use bray_codegen::{
    CodegenCallableSignature, CodegenInstance, CodegenParameterMapping, CodegenResultMapping, CodegenSymbolKey,
    CodegenTypeKind, TargetAddressSpaceKind,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirFrameReference, MirHelperReference, MirRuntimeReference};
use bray_runtime_interface::{ProtectedAsyncFrameId, RuntimeAbiRole, RuntimeAbiType};
use bray_symbols::CallableAbi;
use bray_testing::test_mir_unit;

use super::targets::codegen_target;
use super::type_fixtures::realized_types;

use crate::compilation::product::realization::support::direct_helper_symbol;
use crate::test_support::compilation;

#[test]
fn task_control_compiler_signatures_match_their_native_contracts() {
    let compilation = compilation(
        r#"
            module app;

            func main()
            {
            }
        "#,
    );

    let ty = |kind| match kind {
        RuntimeAbiType::Pointer => compilation
            .codegen_opaque_pointer_type()
            .expect("task control pointers have their opaque representation"),
        RuntimeAbiType::U8 => compilation
            .codegen_representation_type(RepresentationRole::ScalarU8)
            .expect("task control byte representation resolves"),
        RuntimeAbiType::U32 => compilation
            .codegen_representation_type(RepresentationRole::ScalarU32)
            .expect("task control status representation resolves"),
        RuntimeAbiType::U64 => compilation
            .codegen_representation_type(RepresentationRole::ScalarU64)
            .expect("task control identity representation resolves"),
        RuntimeAbiType::Usize => compilation
            .codegen_representation_type(RepresentationRole::ScalarUsize)
            .expect("task control address representation resolves"),
        kind => panic!("task control uses scalar or pointer ABI values: {kind:?}"),
    };

    let roles = [
        RuntimeAbiRole::TaskControlCreation,
        RuntimeAbiRole::TaskControlAdmission,
        RuntimeAbiRole::TaskControlRetention,
        RuntimeAbiRole::TaskControlArenaRelease,
        RuntimeAbiRole::TaskControlCancellation,
        RuntimeAbiRole::TaskControlSnapshot,
        RuntimeAbiRole::TaskControlPublication,
        RuntimeAbiRole::TaskControlDispatch,
        RuntimeAbiRole::TaskControlObservation,
        RuntimeAbiRole::TaskControlDestruction,
        RuntimeAbiRole::TaskControlReferenceRelease,
        RuntimeAbiRole::TaskControlCallbackEntry,
        RuntimeAbiRole::TaskControlCallbackExit,
        RuntimeAbiRole::TaskControlWait,
        RuntimeAbiRole::TaskControlRetirement,
        RuntimeAbiRole::TaskControlComposition,
    ];

    let catalogued = RuntimeAbiRole::ALL
        .into_iter()
        .filter(|role| role.as_str().starts_with("task_control_"))
        .collect::<std::collections::BTreeSet<_>>();

    assert_eq!(catalogued, std::collections::BTreeSet::from(roles));

    for role in roles {
        let native = role.native_signature().expect("task control has a native boundary");

        let parameters = native
            .parameters()
            .iter()
            .map(|kind| CodegenParameterMapping::direct(ty(*kind), None, []));

        let result = match native.result() {
            RuntimeAbiType::Void => CodegenResultMapping::Void,
            kind => CodegenResultMapping::direct(ty(kind), None, []),
        };

        let expected = CodegenCallableSignature::new(parameters, result, CallableAbi::C, false);

        let actual = compilation
            .codegen_runtime_signature(role)
            .unwrap_or_else(|error| panic!("{role:?} compiler contract realizes: {error:?}"));

        assert_eq!(actual, expected, "{role:?}");
    }
}

#[test]
fn generated_helpers_map_to_exact_runtime_and_frame_roles() {
    let owner = CodegenInstance::non_generic(test_mir_unit(1));
    let frame = ProtectedAsyncFrameId::new([7; 32]);

    let runtime = |role| CodegenSymbolKey::Runtime(MirRuntimeReference::new(role, owner.key().target().runtime_abi()));

    let cases = [
        (
            MirHelperReference::PanicReport,
            runtime(RuntimeAbiRole::PanicReportConstruction),
        ),
        (
            MirHelperReference::ComposeAwaitedFrame(MirFrameReference::Erased),
            runtime(RuntimeAbiRole::AwaitedFrameComposition),
        ),
        (
            MirHelperReference::CommitAwaitedCompletion(MirFrameReference::Known(frame)),
            runtime(RuntimeAbiRole::FrameCompletionMove),
        ),
        (
            MirHelperReference::CommitAwaitedCompletion(MirFrameReference::Erased),
            runtime(RuntimeAbiRole::FrameCompletionMove),
        ),
        (
            MirHelperReference::DestroyTerminalTask,
            runtime(RuntimeAbiRole::TaskDestruction),
        ),
    ];

    for (reference, expected) in cases {
        assert_eq!(direct_helper_symbol(&owner, &reference), Some(expected));
    }
}

#[test]
fn cancellation_observation_runtime_helper_returns_boolean() {
    let compilation = compilation("module app; func main() {}");

    let signature = compilation
        .codegen_runtime_signature(RuntimeAbiRole::CurrentRunCancellationObservation)
        .expect("cancellation observation signature must realize");

    let boolean = compilation
        .codegen_representation_type(RepresentationRole::ScalarBool)
        .expect("boolean representation must realize");

    assert!(signature.parameters().is_empty());

    assert_eq!(signature.result(), &CodegenResultMapping::direct(boolean, None, []));
}

#[test]
fn panic_report_transfer_runtime_helpers_use_the_owned_report_and_status_types() {
    let compilation = compilation("module app; func main() {}");

    let report = compilation
        .codegen_representation_type(RepresentationRole::PanicReport)
        .expect("panic report representation must realize");

    let status = compilation
        .codegen_representation_type(RepresentationRole::ScalarU32)
        .expect("status representation must realize");

    for role in [
        RuntimeAbiRole::PanicReporting,
        RuntimeAbiRole::PanicReportDestruction,
    ] {
        let signature = compilation
            .codegen_runtime_signature(role)
            .unwrap_or_else(|error| panic!("{role:?} signature must realize: {error:?}"));

        assert_eq!(signature.parameters(), [CodegenParameterMapping::direct(report, None, [])]);

        assert_eq!(signature.result(), &CodegenResultMapping::direct(status, None, []));
    }
}

#[test]
fn task_event_runtime_helpers_use_event_and_status_scalars() {
    let compilation = compilation("module app; func main() {}");

    let event = compilation
        .codegen_representation_type(RepresentationRole::ScalarUsize)
        .expect("task event representation must realize");

    let status = compilation
        .codegen_representation_type(RepresentationRole::ScalarU32)
        .expect("status representation must realize");

    let creation = compilation
        .codegen_runtime_signature(RuntimeAbiRole::TaskEventCreation)
        .expect("task event creation signature must realize");

    let signal = compilation
        .codegen_runtime_signature(RuntimeAbiRole::TaskEventSignal)
        .expect("task event signal signature must realize");

    let destruction = compilation
        .codegen_runtime_signature(RuntimeAbiRole::TaskEventDestruction)
        .expect("task event destruction signature must realize");

    assert!(creation.parameters().is_empty());

    assert_eq!(creation.result(), &CodegenResultMapping::direct(event, None, []));

    for signature in [signal, destruction] {
        assert_eq!(signature.parameters(), [CodegenParameterMapping::direct(event, None, [])]);

        assert_eq!(signature.result(), &CodegenResultMapping::direct(status, None, []));
    }
}

#[test]
fn task_event_deadline_runtime_helpers_use_wide_deadlines_and_identities() {
    let compilation = compilation("module app; func main() {}");

    let event = compilation
        .codegen_representation_type(RepresentationRole::ScalarUsize)
        .expect("task event representation must realize");

    let wide = compilation
        .codegen_representation_type(RepresentationRole::ScalarU64)
        .expect("deadline representation must realize");

    let status = compilation
        .codegen_representation_type(RepresentationRole::ScalarU32)
        .expect("status representation must realize");

    let registration = compilation
        .codegen_runtime_signature(RuntimeAbiRole::TaskEventDeadlineRegistration)
        .expect("deadline registration signature must realize");

    assert_eq!(
        registration.parameters(),
        [
            CodegenParameterMapping::direct(event, None, []),
            CodegenParameterMapping::direct(wide, None, [])
        ]
    );

    assert_eq!(registration.result(), &CodegenResultMapping::direct(wide, None, []));

    let withdrawal = compilation
        .codegen_runtime_signature(RuntimeAbiRole::TaskEventDeadlineWithdrawal)
        .expect("deadline withdrawal signature must realize");

    assert_eq!(withdrawal.parameters(), [CodegenParameterMapping::direct(wide, None, [])]);

    assert_eq!(withdrawal.result(), &CodegenResultMapping::direct(status, None, []));
}

#[test]
fn frame_completion_signatures_demand_concrete_opaque_pointers() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let signature = compilation
        .codegen_runtime_signature(RuntimeAbiRole::FrameCompletionMove)
        .expect("frame completion signature must realize");

    let pointer = compilation
        .codegen_opaque_pointer_type()
        .expect("frame completion uses concrete opaque pointers");

    assert_eq!(
        signature,
        CodegenCallableSignature::new(
            [
                CodegenParameterMapping::direct(pointer, None, []),
                CodegenParameterMapping::direct(pointer, None, [])
            ],
            CodegenResultMapping::Void,
            CallableAbi::C,
            false,
        )
    );

    let element = compilation
        .compiler_known_type(RepresentationRole::ScalarU8)
        .expect("byte representation must resolve");

    let mappings = realized_types(&compilation, &target, [pointer]);

    assert!(matches!(
        mappings[&pointer].kind(),
        CodegenTypeKind::Pointer {
            target,
            address_space: TargetAddressSpaceKind::Default,
        } if *target == element
    ));
}
