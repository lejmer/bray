use std::collections::{BTreeMap, BTreeSet};

use bray_codegen::{CodegenInstance, CodegenInstanceKey};
use bray_ir::{MirCallTarget, MirOperationKind, MirTerminatorKind, MirUnit};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::SemanticValueStore;

use super::super::specialization::ConcreteCodegenInstance;

/// Returns the generated lifecycles that can never enter current-run cancellation.
///
/// Cancellation reaches a synchronous lifecycle only through its own operations or through a
/// lifecycle it runs. A lifecycle stays in the set while it has no local cancellation source and
/// every lifecycle it depends on stays in the set, so mutual recursion cannot invent a source.
pub(in crate::compilation::product) fn cancellation_free_lifecycles<'a>(
    instances: impl IntoIterator<Item = (&'a CodegenInstance, &'a ConcreteCodegenInstance)>,
    values: &SemanticValueStore,
) -> BTreeSet<CodegenInstanceKey> {
    let lifecycles = instances
        .into_iter()
        .filter(|(_, owner)| owner.generated_lifecycle_reference().is_some())
        .map(|(instance, owner)| (instance.key().clone(), (instance, owner)))
        .collect::<BTreeMap<_, _>>();

    let mut free = lifecycles
        .iter()
        .filter(|(_, (instance, owner))| {
            !enters_cancellation_locally(instance.mir()) && !selects_hidden_value(instance.mir(), owner, values)
        })
        .map(|(key, _)| key.clone())
        .collect::<BTreeSet<_>>();

    loop {
        let lost = free
            .iter()
            .filter(|key| {
                lifecycles[*key].0.dependencies().iter().any(|dependency| {
                    lifecycles.contains_key(dependency.instance()) && !free.contains(dependency.instance())
                })
            })
            .cloned()
            .collect::<Vec<_>>();

        if lost.is_empty() {
            return free;
        }

        for key in lost {
            free.remove(&key);
        }
    }
}

/// Returns whether a lifecycle destroys the value that a box of a trait view hides, about which nothing is known here.
fn selects_hidden_value(mir: &MirUnit, owner: &ConcreteCodegenInstance, values: &SemanticValueStore) -> bool {
    mir.operations()
        .iter()
        .flat_map(|operation| operation.kind().helper_references())
        .any(|helper| owner.ends_hidden_box(&helper, values))
}

/// Returns whether a unit may observe or propagate current-run cancellation by itself,
/// apart from the lifecycles it runs.
fn enters_cancellation_locally(mir: &MirUnit) -> bool {
    let operations = mir.operations().iter().any(|operation| match operation.kind() {
        MirOperationKind::Async(_) | MirOperationKind::Host(_) => true,
        MirOperationKind::Call(call) => matches!(
            call.target(),
            MirCallTarget::Runtime(runtime) if matches!(
                runtime.role(),
                RuntimeAbiRole::CurrentRunCancellationObservation | RuntimeAbiRole::CurrentRunCancellationDelivery
            )
        ),
        _ => false,
    });

    operations
        || mir.blocks().iter().any(|block| match block.terminator().kind() {
            MirTerminatorKind::Goto(_)
            | MirTerminatorKind::Branch { .. }
            | MirTerminatorKind::PatternBranch { .. }
            | MirTerminatorKind::Switch { .. }
            | MirTerminatorKind::Return { .. }
            | MirTerminatorKind::Unreachable
            | MirTerminatorKind::BeginCleanup(_)
            | MirTerminatorKind::ContinueCleanup(_)
            | MirTerminatorKind::Panic { .. }
            | MirTerminatorKind::PropagatePanic { .. } => false,
            // Lowering leaves the cancelled route of a call that cannot cancel unreachable.
            MirTerminatorKind::CheckCallOutcome { cancelled, .. } => {
                let target = mir
                    .block(cancelled.target())
                    .expect("checked call outcome retains its cancelled route");

                !(target.operations().is_empty()
                    && matches!(target.terminator().kind(), MirTerminatorKind::Unreachable))
            }
            MirTerminatorKind::InlineAssembly(_)
            | MirTerminatorKind::Suspend { .. }
            | MirTerminatorKind::ForwardRunResult { .. }
            | MirTerminatorKind::PropagateCancellation { .. }
            | MirTerminatorKind::CancelCurrentRun { .. } => true,
        })
}
