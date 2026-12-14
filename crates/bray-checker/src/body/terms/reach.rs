use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirCall, MirCallTarget, MirCleanupPhase, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect,
    MirProjection, MirProjectionKind, MirStorage, MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit,
};
use bray_symbols::{
    CallableConstness, CallablePhaseBehaviors, ExecutionProperty, SemanticValueStore, TypeData, TypeId,
};

use crate::body::dataflow::BodyLocation;
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::initialization::{InitializationAnalysis, InitializationStatus};
use crate::body::loans::{BodyLoans, LoanAnalysis, LoanId, LoanState, Loans};
use crate::body::writes::WriteSet;

/// What the locations of a body can change besides the places that they name.
///
/// Code can write to storage of the body only through a mutable borrow that it gets, through a raw pointer, or because
/// the storage is static. What a shared borrow reaches stays as it is while the borrow is in use.
pub(super) struct Reach {
    /// The places that any other code may change, because they are static or the body makes a raw pointer to them.
    pub(super) exposed: Box<[MirPlace]>,
    /// The loans that each location may write through, with the parts of the borrowed place that stay the same.
    written: HashMap<BodyLocation, Box<[WrittenLoan]>>,
    /// What the other code that each operation runs may change, for those that may change something.
    others: HashMap<MirOperationId, WriteSet>,
    /// The operations that may change the exposed places.
    exposing: HashSet<MirOperationId>,
    /// The operations that run code which may hand out what lies outside the body.
    ambient: HashSet<MirOperationId>,
}

/// A loan that a location may write through.
pub(super) struct WrittenLoan {
    pub(super) loan: LoanId,
    /// The parts of the borrowed place that no write at the location changes.
    pub(super) kept: Option<Arc<[StorageProjection]>>,
}

/// The loans that the code at a location gets, with the type of the value that brings them, when it is known.
struct GivenLoans {
    len: usize,
    by_type: Vec<(Option<TypeId>, DenseSet<LoanId>)>,
}

impl GivenLoans {
    fn new(loans: &Loans<'_>) -> Self {
        Self { len: loans.len(), by_type: Vec::new() }
    }

    /// Returns the loans that come with values of a type.
    fn with(&mut self, ty: Option<TypeId>) -> &mut DenseSet<LoanId> {
        let position = self.by_type.iter().position(|(given, _)| *given == ty).unwrap_or_else(|| {
            self.by_type.push((ty, DenseSet::empty(self.len)));

            self.by_type.len() - 1
        });

        &mut self.by_type[position].1
    }

    fn all(&self) -> DenseSet<LoanId> {
        let mut all = DenseSet::empty(self.len);

        for (_, loans) in &self.by_type {
            all.union_with(loans);
        }

        all
    }

    /// Returns the loans that the code can write through. A part stays the same when no value lets the code change it.
    fn written(&self, state: &LoanState, loans: &Loans<'_>) -> Box<[WrittenLoan]> {
        let mut written = BTreeMap::new();

        for (ty, given) in &self.by_type {
            for loan in state.writable(loans, given) {
                let kept = ty.and_then(|ty| (loans.rules.kept_parts)(loans.loan(loan).place().ty(), ty));

                written
                    .entry(loan)
                    .and_modify(|others| {
                        if kept.is_none() {
                            *others = None;
                        }
                    })
                    .or_insert(kept);
            }
        }

        written.into_iter().map(|(loan, kept)| WrittenLoan { loan, kept }).collect()
    }
}

impl Reach {
    pub(super) fn new(unit: &MirUnit, facts: &BodyFacts, body: &BodyLoans<'_>) -> Self {
        let BodyLoans { loans, held, .. } = body;
        let analysis = LoanAnalysis::new(unit, facts, loans);
        let idle = idle_cleanups(unit, facts, body);

        let runs_code = |(id, operation): &(MirOperationId, &MirOperation)| {
            let is_pure_default = evaluates_default(operation.kind()) && (loans.rules.default_is_pure)(*id);

            !is_pure_default && !idle.contains(id)
        };

        let ambient = unit
            .operations_with_ids()
            .filter(|(_, operation)| uses_outside(unit, loans, operation.kind()))
            .filter(runs_code)
            .map(|(id, _)| id)
            .collect();

        let others = unit
            .operations_with_ids()
            .filter(runs_code)
            .map(|(id, operation)| (id, other_code(unit, loans, operation.kind())))
            .filter(|(_, writes)| !writes.is_nothing())
            .collect::<HashMap<_, _>>();

        let exposing = others
            .iter()
            .filter(|(id, writes)| writes.reaches_outside() || leads_to_pointers(unit, loans, **id, writes))
            .map(|(id, _)| *id)
            .collect();

        let mut exposed = unit
            .storages_with_ids()
            .filter(|(_, storage)| {
                // A static of the language never changes. Other code can write to a native one.
                matches!(storage.kind(), MirStorageKind::NativeStatic(_))
            })
            .map(|(id, storage)| MirPlace::new(id, [], storage.ty()))
            .collect::<Vec<_>>();

        let mut written = HashMap::new();

        for block in facts.order() {
            held.replay(&analysis, unit, *block, |location, state| {
                let written_loans = match location {
                    BodyLocation::Operation(id) => {
                        let operation = unit.operation(id).expect("a block lists operations of its body").kind();
                        let writes = others.get(&id);

                        let given_to = |writes: &WriteSet| {
                            let mut given = GivenLoans::new(loans);

                            if evaluates_default(operation) && (loans.rules.default_changes_inputs)(id) {
                                let reached = given.with(None);

                                analysis.add_operation_loans(state, operation, reached);

                                for loan in reached.iter().collect::<Vec<_>>() {
                                    state.add_storage_loans(loans, loans.loan(loan).place().storage(), reached);
                                }
                            } else if matches!(operation, MirOperationKind::Async(_)) {
                                analysis.add_operation_loans(state, operation, given.with(None));
                            } else {
                                writes.for_each_operand(operation, |operand| {
                                    analysis.add_operand_loans(state, operand, given.with(unit.operand_type(operand)));
                                });
                            }

                            given
                        };

                        if hands_out_pointer(unit, loans, id) {
                            // Nothing may write through a pointer that comes from a shared borrow.
                            for loan in state.writable(loans, &given_to(&WriteSet::anything()).all()) {
                                let place = pointed_into(unit, loans.loan(loan).place());

                                if !exposed.contains(&place) {
                                    exposed.push(place);
                                }
                            }
                        }

                        let mut given = writes.map_or_else(|| GivenLoans::new(loans), given_to);

                        // The operands say what a call with a declared write set gets.
                        let by_others = writes.is_some_and(|writes| !writes.is_listed());

                        operation.for_each_place_effect(|storage, projections, effect| {
                            add_written(
                                unit,
                                facts,
                                body,
                                state,
                                (storage, projections, effect),
                                by_others,
                                &mut given,
                            );
                        });

                        given
                    }
                    BodyLocation::Terminator(block) => {
                        let terminator = unit.block(block).expect("an ordered block belongs to its body").terminator();
                        let mut given = GivenLoans::new(loans);

                        // Other tasks run meanwhile, and they may hold any borrow that the body made.
                        if stops_the_body(terminator.kind()) {
                            let reached = given.with(None);

                            for index in 0..loans.len() {
                                reached.insert(LoanId::from_index(index));
                            }
                        }

                        let mut add = |storage, projections: &[_], effect| {
                            add_written(unit, facts, body, state, (storage, projections, effect), false, &mut given);
                        };

                        terminator.kind().for_each_place_effect(&mut add);

                        terminator
                            .kind()
                            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut add));

                        given
                    }
                };

                let loans = written_loans.written(state, loans);

                if !loans.is_empty() {
                    written.insert(location, loans);
                }
            });
        }

        Self {
            exposed: exposed.into_iter().collect(),
            written,
            others,
            exposing,
            ambient,
        }
    }

    /// Returns what the other code that an operation runs may change. An operation that runs no other code changes
    /// nothing this way.
    pub(super) fn other_code(&self, operation: MirOperationId) -> &WriteSet {
        static NOTHING: WriteSet = WriteSet::nothing();

        self.others.get(&operation).unwrap_or(&NOTHING)
    }

    /// Whether the other code that an operation runs may change the exposed places.
    pub(super) fn changes_exposed(&self, operation: MirOperationId) -> bool {
        self.exposing.contains(&operation)
    }

    /// Whether an operation runs code that may hand out what lies outside the body.
    pub(super) fn uses_outside(&self, operation: MirOperationId) -> bool {
        self.ambient.contains(&operation)
    }

    /// Returns the loans that a location may write through.
    pub(super) fn written(&self, location: BodyLocation) -> &[WrittenLoan] {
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
    unit: &MirUnit,
    facts: &BodyFacts,
    body: &BodyLoans<'_>,
    state: &LoanState,
    (storage, projections, effect): (MirStorageId, &[MirProjection], MirPlaceEffect),
    by_other_code: bool,
    given: &mut GivenLoans,
) {
    if !changes(effect) {
        return;
    }

    let reference = projections
        .iter()
        .rfind(|projection| *projection.kind() == MirProjectionKind::Dereference)
        .map(MirProjection::source_type);

    let ty = match reference {
        Some(reference) => Some(reference),
        None if by_other_code => unit.storage(storage).map(MirStorage::ty),
        None => return,
    };

    let (storage, _) = facts.move_paths().named(storage, projections);

    state.add_storage_loans(&body.loans, storage, given.with(ty));
}

/// Whether an effect leaves another value in its place, or none.
pub(in crate::body) const fn changes(effect: MirPlaceEffect) -> bool {
    !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(_))
}

/// Returns what the other code that an operation runs may change. A write through a raw pointer counts as other code.
fn other_code(unit: &MirUnit, loans: &Loans<'_>, operation: &MirOperationKind) -> WriteSet {
    let changes_anything = match operation {
        MirOperationKind::Call(call) => match call.target() {
            // A predicate only observes.
            MirCallTarget::Predicate(_) => false,
            // A cleanup shield only delays when the current run learns that it was cancelled.
            MirCallTarget::Runtime(runtime) if runtime.is_cleanup_shield() => false,
            _ if call.phase_behaviors().is_some_and(is_pure) => false,
            _ => {
                let declared = (loans.rules.declared)(call).and_then(|declared| declared.writes.clone());

                return match declared {
                    Some(writes) => writes,
                    // Without a clause, a `const` function may change what its parameters and its receiver reach.
                    None if calls_constant(unit, loans.values(), call) => WriteSet::mutable_inputs(),
                    None => WriteSet::anything(),
                };
            }
        },
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup { phase, .. } => *phase == MirCleanupPhase::LifecycleResolution,
        MirOperationKind::Memory(memory) => {
            !only_observes(memory.kind())
                && !matches!(memory.kind(), CheckedMemoryOperationKind::Address { .. })
                && !memory
                    .contract()
                    .is_some_and(|contract| contract.constant().is_some() || is_pure(contract.behaviors()))
        }
        MirOperationKind::Async(_)
        | MirOperationKind::Host(_)
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. }
        | MirOperationKind::Destroy { .. } => true,
        _ => false,
    };

    if changes_anything {
        WriteSet::anything()
    } else {
        WriteSet::nothing()
    }
}

/// Whether an operation runs code that may use what lies outside the body, such as a static. Code that promises
/// `confined` doesn't, and `const` code promises it.
fn uses_outside(unit: &MirUnit, loans: &Loans<'_>, operation: &MirOperationKind) -> bool {
    match operation {
        MirOperationKind::Call(call) => match call.target() {
            MirCallTarget::Predicate(_) => false,
            MirCallTarget::Runtime(runtime) if runtime.is_cleanup_shield() => false,
            _ => {
                let promises =
                    |behaviors: &CallablePhaseBehaviors| behaviors.body().promises(ExecutionProperty::Confined);

                !call.phase_behaviors().is_some_and(promises) && !calls_constant(unit, loans.values(), call)
            }
        },
        MirOperationKind::Async(_) | MirOperationKind::Host(_) => true,
        _ => false,
    }
}

/// Whether a call with a declared write set may change memory that it reaches through a raw pointer in its inputs.
fn leads_to_pointers(unit: &MirUnit, loans: &Loans<'_>, operation: MirOperationId, writes: &WriteSet) -> bool {
    let mut leads = false;

    if writes.is_listed() {
        let operation = unit.operation(operation).expect("a changing operation belongs to its body");

        writes.for_each_operand(operation.kind(), |operand| {
            leads = leads || unit.operand_type(operand).is_none_or(|ty| (loans.rules.leads_to_pointers)(ty));
        });
    }

    leads
}

/// Whether an operation evaluates a default value. It borrows the inputs before it to look at them, but the default can
/// write through a mutable reference in one, as if it held the input itself.
pub(in crate::body) fn evaluates_default(operation: &MirOperationKind) -> bool {
    matches!(operation, MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::DefaultValue { .. }))
}

/// Whether a call runs a `const` function.
fn calls_constant(unit: &MirUnit, values: &SemanticValueStore, call: &MirCall) -> bool {
    let is_constant = |ty| {
        matches!(values.type_data(ty), TypeData::Callable(callable)
            if callable.constness() == CallableConstness::Constant)
    };

    call.constant().is_some()
        || matches!(call.target(), MirCallTarget::Indirect { callee, .. }
            if unit.operand_type(callee).is_some_and(is_constant))
}

/// Whether a callee promises to change nothing that its caller can reach.
fn is_pure(behaviors: &CallablePhaseBehaviors) -> bool {
    behaviors.body().promises(ExecutionProperty::Pure)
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
            | CheckedMemoryOperationKind::ExposeAddress { .. }
            | CheckedMemoryOperationKind::FromExposedAddress { .. }
            | CheckedMemoryOperationKind::CompareAddress { .. }
            | CheckedMemoryOperationKind::TargetFeatureEnabled { .. }
    )
}

/// Whether other code may run between a terminator and its successors.
pub(in crate::body) const fn stops_the_body(terminator: &MirTerminatorKind) -> bool {
    matches!(
        terminator,
        MirTerminatorKind::Suspend { .. } | MirTerminatorKind::InlineAssembly(_)
    )
}
