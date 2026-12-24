use bray_ir::{
    MirCallTarget, MirDestructionDisposition, MirGeneratedLifecycleRole, MirHelperReference, MirOperationKind,
    MirOutgoingOwner,
};

use super::lifecycle_fixtures::{generated_lifecycle, standard_memory_request};
use super::targets::codegen_target;
use crate::{CancellationToken, Compilation};

const SLOT_BUFFER: &str = r#"
    module app;
    using internal std.memory;

    struct Front
    {
        mut count: usize;

        func next_slot(pos position: usize, capacity: usize) -> usize
            executes(total)
        {
            return self.count;
        }

        mut func vacate(pos index: usize)
            executes(total)
        {
            self.count = index;
        }
    }

    async func pause() {}

    struct Owner
    {
        async finalize() { await pause(); }
    }

    internal async func inspect(pos buffer: std.memory.SlotBuffer<Owner, Front>) {}

    internal func adopt<T>(pos slots: std.memory.RawBuffer<T>) -> std.memory.SlotBuffer<T, Front>
    {
        return
        {
            slots = slots,
            occupancy =
            {
                count = 0,
            },
        };
    }
"#;

#[test]
fn a_slot_buffer_admits_its_traversal_when_it_is_made() {
    let compilation = Compilation::load(standard_memory_request(SLOT_BUFFER, false));
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");

    let buffer = crate::test_support::source_function_parameter_type(&compilation, "inspect");

    let calls = compilation
        .owner_outgoing_calls(buffer, &CancellationToken::new())
        .expect("the admission of a slot buffer resolves");

    let frames = calls
        .iter()
        .map(|(instance, _, _)| instance.generated_lifecycle_reference())
        .collect::<Vec<_>>();

    assert_eq!(
        frames,
        [Some(&MirHelperReference::LifecycleFrame {
            role: MirGeneratedLifecycleRole::ReleaseBuffer,
            ty: buffer,
        })]
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "adopt");

    assert!(
        crate::test_support::lowered_mir(&lowered)
            .operations()
            .iter()
            .any(|operation| matches!(
                operation.kind(),
                MirOperationKind::AdmitOutgoing { owner: MirOutgoingOwner::Value(_), .. }
            )),
        "generic code keeps the admission, because the end of an element can suspend"
    );
}

#[test]
fn a_slot_buffer_gives_up_a_slot_before_its_element_ends_and_gives_back_all_capacity() {
    let compilation = Compilation::load(standard_memory_request(SLOT_BUFFER, false));
    let target = codegen_target(&compilation);
    let buffer = crate::test_support::source_function_parameter_type(&compilation, "inspect");

    let destruction = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Destroy(buffer, MirDestructionDisposition::Abandoned),
        140,
    );

    assert_eq!(destruction.validate(), Ok(()));

    let ends_element = |operation: &MirOperationKind| {
        matches!(operation, MirOperationKind::Destroy { .. } | MirOperationKind::Cleanup { .. })
    };

    let element_block = destruction
        .blocks_with_ids()
        .map(|(_, block)| {
            block
                .operations()
                .iter()
                .map(|id| destruction.operation(*id).expect("a block keeps its operations").kind())
                .collect::<Vec<_>>()
        })
        .find(|operations| operations.iter().any(|operation| ends_element(operation)))
        .expect("the destruction ends the elements");

    let end = element_block
        .iter()
        .position(|operation| ends_element(operation))
        .expect("the block ends an element");

    assert!(
        element_block[..end].iter().any(|operation| matches!(operation,
            MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Direct(_)))),
        "the occupancy gives up the slot first: {element_block:?}"
    );

    let discharges = destruction
        .operations()
        .iter()
        .filter(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::DischargeOutgoing { owner: MirOutgoingOwner::Value(_), .. }
            )
        })
        .count();

    assert_eq!(discharges, 2, "the memory and the slot buffer were admitted separately");
}
