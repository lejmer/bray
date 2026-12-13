use std::collections::{HashMap, HashSet};

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirCallTarget, MirCleanupPhase, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect,
    MirProjection, MirProjectionKind, MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit,
};
use bray_symbols::{CallablePhaseBehaviors, ExecutionProperty};

use crate::body::dataflow::BodyLocation;
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::initialization::{InitializationAnalysis, InitializationStatus};
use crate::body::loans::{BodyLoans, LoanAnalysis, LoanId, LoanState, Loans, is_behind_reference};

/// What the locations of a body can change besides the places that they name.
///
/// Code can write to storage of the body only through a mutable borrow that it gets, through a raw pointer, or because
/// the storage is static. What a shared borrow reaches stays as it is while the borrow is in use.
pub(super) struct Reach {
    /// The places that any other code may change, because they are static or the body makes a raw pointer to them.
    pub(super) exposed: Box<[MirPlace]>,
    /// The loans that each location may write through.
    written: HashMap<BodyLocation, Box<[LoanId]>>,
    /// The cleanups that find no value to end, so they run no code.
    idle: HashSet<MirOperationId>,
}

/// What the other code that an operation runs may write to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::body) enum OtherCode {
    /// It runs no other code, or code that writes to no place of the body.
    None,
    /// What the mutable borrows in its operands reach.
    WritesArguments,
    /// That, and every exposed place.
    WritesAnything,
}

impl Reach {
    pub(super) fn new(unit: &MirUnit, facts: &BodyFacts, body: &BodyLoans<'_>) -> Self {
        let BodyLoans { loans, held, .. } = body;
        let analysis = LoanAnalysis::new(unit, facts, loans);
        let idle = idle_cleanups(unit, facts, body);

        let mut exposed = unit
            .storages_with_ids()
            .filter(|(_, storage)| {
                matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
            })
            .map(|(id, storage)| MirPlace::new(id, [], storage.ty()))
            .collect::<Vec<_>>();

        let mut written = HashMap::new();

        for block in facts.order() {
            held.replay(&analysis, unit, *block, |location, state| {
                let mut reached = DenseSet::empty(loans.len());

                match location {
                    BodyLocation::Operation(id) => {
                        let operation = unit.operation(id).expect("a block lists operations of its body").kind();
                        let others = other_code(operation) != OtherCode::None && !idle.contains(&id);

                        let points = hands_out_pointer(unit, loans, id);

                        if others || points {
                            analysis.add_operation_loans(state, operation, &mut reached);
                        }

                        if evaluates_default(operation) && (loans.rules.default_changes_inputs)(id) {
                            for loan in reached.iter().collect::<Vec<_>>() {
                                state.add_storage_loans(loans, loans.loan(loan).place().storage(), &mut reached);
                            }
                        }

                        if points {
                            // Nothing may write through a pointer that comes from a shared borrow.
                            for loan in state.writable(loans, &reached) {
                                let place = pointed_into(unit, loans.loan(loan).place());

                                if !exposed.contains(&place) {
                                    exposed.push(place);
                                }
                            }
                        }

                        if !others {
                            reached.clear();
                        }

                        operation.for_each_place_effect(|storage, projections, effect| {
                            add_written(facts, body, state, (storage, projections, effect), others, &mut reached);
                        });
                    }
                    BodyLocation::Terminator(block) => {
                        let terminator = unit.block(block).expect("an ordered block belongs to its body").terminator();

                        // Other tasks run meanwhile, and they may hold any borrow that the body made.
                        if stops_the_body(terminator.kind()) {
                            for index in 0..loans.len() {
                                reached.insert(LoanId::from_index(index));
                            }
                        }

                        let mut add = |storage, projections: &[_], effect| {
                            add_written(facts, body, state, (storage, projections, effect), false, &mut reached);
                        };

                        terminator.kind().for_each_place_effect(&mut add);

                        terminator
                            .kind()
                            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut add));
                    }
                }

                let loans = state.writable(loans, &reached);

                if !loans.is_empty() {
                    written.insert(location, loans);
                }
            });
        }

        Self {
            exposed: exposed.into_iter().collect(),
            written,
            idle,
        }
    }

    /// Returns what the other code that an operation runs may write to.
    pub(super) fn other_code(&self, id: MirOperationId, operation: &MirOperationKind) -> OtherCode {
        if self.idle.contains(&id) {
            OtherCode::None
        } else {
            other_code(operation)
        }
    }

    /// Returns the loans that a location may write through.
    pub(super) fn written(&self, location: BodyLocation) -> &[LoanId] {
        self.written.get(&location).map_or(&[], |loans| loans)
    }
}

/// Returns the cleanups of places that hold no value on any path to them.
fn idle_cleanups(unit: &MirUnit, facts: &BodyFacts, body: &BodyLoans<'_>) -> HashSet<MirOperationId> {
    let analysis = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();

    let cleaned = |id: MirOperationId| match unit.operation(id).map(MirOperation::kind) {
        Some(MirOperationKind::Cleanup {
            phase: MirCleanupPhase::LifecycleResolution, place, ..
        }) => paths.exact(place.storage(), place.projections()),
        _ => None,
    };

    let mut idle = HashSet::new();

    for block in facts.order() {
        let operations = unit.block(*block).expect("an ordered block belongs to its body").operations();

        if operations.iter().all(|id| cleaned(*id).is_none()) {
            continue;
        }

        body.initialized.replay(&analysis, unit, *block, |location, state| {
            if let BodyLocation::Operation(id) = location
                && let Some(path) = cleaned(id)
                && state.status(paths, path) == InitializationStatus::Uninitialized
            {
                idle.insert(id);
            }
        });
    }

    idle
}

/// Returns everything that a raw pointer to a place may reach: the place itself, or the whole sequence when it is an
/// element, because an offset leads from one element to another.
fn pointed_into(unit: &MirUnit, place: &MirPlace) -> MirPlace {
    let is_element = |projection: &MirProjection| {
        matches!(
            projection.kind(),
            MirProjectionKind::ElementFromStart(_)
                | MirProjectionKind::ElementFromEnd(_)
                | MirProjectionKind::Index(_)
                | MirProjectionKind::Slice { .. }
        )
    };

    let projections = place.projections();

    let Some(element) = projections.iter().position(is_element) else {
        return place.clone();
    };

    let before = &projections[..element];

    let storage = || {
        unit.storage(place.storage())
            .expect("a loan's storage belongs to its body")
            .ty()
    };

    MirPlace::new(
        place.storage(),
        before.iter().cloned(),
        before.last().map_or_else(storage, MirProjection::result_type),
    )
}

/// Adds the loans through which a change of a place writes: those of the reference on the way to it, and when other
/// code makes the change, those of the changed value too.
fn add_written(
    facts: &BodyFacts,
    body: &BodyLoans<'_>,
    state: &LoanState,
    (storage, projections, effect): (MirStorageId, &[MirProjection], MirPlaceEffect),
    by_other_code: bool,
    into: &mut DenseSet<LoanId>,
) {
    if changes(effect) && (by_other_code || is_behind_reference(projections)) {
        let (storage, _) = facts.move_paths().named(storage, projections);

        state.add_storage_loans(&body.loans, storage, into);
    }
}

/// Whether an effect leaves another value in its place, or none.
pub(super) const fn changes(effect: MirPlaceEffect) -> bool {
    !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(_))
}

/// Returns what the other code that an operation runs may write to. A write through a raw pointer counts as other code.
fn other_code(operation: &MirOperationKind) -> OtherCode {
    let writes_anything = match operation {
        MirOperationKind::Call(call) => match call.target() {
            // A predicate only observes.
            MirCallTarget::Predicate(_) => false,
            // A cleanup shield only delays when the current run learns that it was cancelled.
            MirCallTarget::Runtime(runtime) if runtime.is_cleanup_shield() => false,
            // A `const` function counts as `pure`, but it may change what its parameters and its receiver reach. A
            // callable value doesn't say which of the two it promises.
            target if call.phase_behaviors().is_some_and(is_pure) => {
                return if call.constant().is_some() || matches!(target, MirCallTarget::Indirect { .. }) {
                    OtherCode::WritesArguments
                } else {
                    OtherCode::None
                };
            }
            _ => true,
        },
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup { phase, .. } => *phase == MirCleanupPhase::LifecycleResolution,
        MirOperationKind::Memory(memory) => {
            !only_observes(memory.kind())
                && !matches!(memory.kind(), CheckedMemoryOperationKind::Address { .. })
                && !memory.contract().is_some_and(|contract| is_pure(contract.behaviors()))
        }
        MirOperationKind::Async(_)
        | MirOperationKind::Host(_)
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. }
        | MirOperationKind::Destroy { .. } => true,
        _ => false,
    };

    if writes_anything {
        OtherCode::WritesAnything
    } else {
        OtherCode::None
    }
}

/// Whether an operation evaluates a default value. It borrows the inputs before it to look at them, but the default can
/// write through a mutable reference in one, as if it held the input itself.
pub(in crate::body) fn evaluates_default(operation: &MirOperationKind) -> bool {
    matches!(operation, MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::DefaultValue { .. }))
}

/// Whether a callee promises to change nothing that its caller can reach.
fn is_pure(behaviors: &CallablePhaseBehaviors) -> bool {
    behaviors.body().execution_properties().contains(&ExecutionProperty::Pure)
}

/// Whether the result of an operation is a raw pointer, which may reach what the operation got.
fn hands_out_pointer(unit: &MirUnit, loans: &Loans<'_>, operation: MirOperationId) -> bool {
    unit.operation(operation)
        .and_then(MirOperation::result)
        .and_then(|result| unit.value(result))
        .is_some_and(|result| loans.is_raw_pointer(result.ty()))
}

/// Whether a memory operation changes nothing.
const fn only_observes(operation: &CheckedMemoryOperationKind) -> bool {
    matches!(
        operation,
        CheckedMemoryOperationKind::SequenceLength
            | CheckedMemoryOperationKind::LayoutQuery { .. }
            | CheckedMemoryOperationKind::IsNull { .. }
            | CheckedMemoryOperationKind::RawBufferCapacity
            | CheckedMemoryOperationKind::RawBufferInitializedCount
            | CheckedMemoryOperationKind::ByteBufferRead
    )
}

/// Whether other code may run between a terminator and its successors.
pub(super) const fn stops_the_body(terminator: &MirTerminatorKind) -> bool {
    matches!(
        terminator,
        MirTerminatorKind::Suspend { .. } | MirTerminatorKind::InlineAssembly(_)
    )
}
