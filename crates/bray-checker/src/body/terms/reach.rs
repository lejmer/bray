use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirCallTarget, MirCleanupPhase, MirOperand, MirOperation, MirOperationId,
    MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorage, MirStorageId,
    MirStorageKind, MirTerminatorKind, MirUnit,
};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableConstness, CallablePhaseBehaviors, ExecutionProperty, SemanticValueStore,
    TypeData, TypeId,
};

use super::exposed::{ExposedPlaces, pointed_into};
use super::solved::BodyTerms;
use crate::ExecutionCondition;
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::initialization::{InitializationAnalysis, InitializationStatus};
use crate::body::liveness::{LivenessAnalysis, LivenessState};
use crate::body::loans::{BodyLoans, EndChanges, Holder, LoanAnalysis, LoanId, LoanState, Loans, SharedChanges};
use crate::body::paths::MovePathId;
use crate::body::writes::WriteSet;
use crate::execution_guarantees::decode_condition;

/// What the locations of a body can change besides the places that they name.
///
/// Code can write to storage of the body only through a mutable borrow that it gets, through a raw pointer, or because
/// the storage is static. What a shared borrow reaches stays as it is while the borrow is in use.
pub(super) struct Reach {
    exposed: ExposedPlaces,
    /// The loans that each location may write through, with the parts of the borrowed place that stay the same.
    written: HashMap<BodyLocation, Box<[WrittenLoan]>>,
    /// What the other code that each operation runs may change, for those that may change something.
    others: HashMap<MirOperationId, WriteSet>,
    /// The operations that may change the exposed places.
    exposing: HashSet<MirOperationId>,
    /// The operations that run code which may hand out what lies outside the body.
    ambient: HashSet<MirOperationId>,
    /// The cleanups of places that hold no value there on any path.
    idle: HashSet<MirOperationId>,
    /// The operations that release memory that a value owns when they end it, and change nothing else.
    releasing: HashSet<MirOperationId>,
}

/// A loan that a location may write through.
pub(in crate::body) struct WrittenLoan {
    pub(in crate::body) loan: LoanId,
    /// The parts of the borrowed place that no write at the location changes.
    pub(super) kept: Option<Arc<[StorageProjection]>>,
    /// Whether the borrowed value itself stays, so that only what its references reach can change.
    pub(in crate::body) is_settled: bool,
    /// Whether the loan is a shared borrow of a reference, so that the write changes what the reference reaches.
    is_reached: bool,
    /// The paths to the parts that the write changes, when the loan is shared and they aren't all of the value. Only
    /// they hold atomic or guarded storage.
    pub(super) changed: Option<SharedChanges>,
}

impl WrittenLoan {
    const fn new(loan: LoanId, kept: Option<Arc<[StorageProjection]>>) -> Self {
        Self {
            loan,
            kept,
            is_settled: false,
            is_reached: false,
            changed: None,
        }
    }

    /// Returns the write through a shared loan, which changes only the atomic and guarded storage that it reaches.
    fn shared(loans: &Loans<'_>, loan: LoanId) -> Self {
        let (is_reached, changed) = loans.shared_changes(loan);

        Self { is_reached, changed, ..Self::new(loan, None) }
    }

    /// Returns the place that the location writes to.
    pub(in crate::body) fn place(&self, loans: &Loans<'_>) -> MirPlace {
        let place = loans.loan(self.loan).place();

        match loans.values().type_data(place.ty()) {
            TypeData::Borrow { target, .. } if self.is_reached => {
                place.project(MirProjectionKind::Dereference, *target)
            }
            _ => place.clone(),
        }
    }
}

/// The loans that the code at a location gets, with the type of the value that brings them, when it is known.
struct GivenLoans {
    len: usize,
    by_type: Vec<(Option<TypeId>, DenseSet<LoanId>)>,
    /// Whether the code can change what a shared borrow leads to, where its storage allows that.
    passes_shared: bool,
    /// Whether the code can reach storage outside the body, and so other borrows of what the inputs reach.
    outside: bool,
}

impl GivenLoans {
    fn new(loans: &Loans<'_>, passes_shared: bool, outside: bool) -> Self {
        Self {
            len: loans.len(),
            by_type: Vec::new(),
            passes_shared,
            outside,
        }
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
        let mut shared = BTreeSet::new();

        for (ty, given) in &self.by_type {
            for loan in state.writable(loans, given, self.passes_shared) {
                if loans.loan(loan).kind() == BorrowKind::Shared {
                    shared.insert(loan);

                    continue;
                }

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

        // Code can change what an input reaches behind a shared borrow, where its storage allows that. Code that reaches
        // outside the body can do it through other borrows of the same storage, so it needn't get the input.
        shared.extend(
            self.by_type
                .iter()
                .flat_map(|(_, given)| given.iter())
                .chain((0..loans.len()).map(LoanId::from_index).filter(|_| self.outside))
                .filter(|loan| self.passes_shared && changes_reached(loans, *loan)),
        );

        written
            .into_iter()
            .map(|(loan, kept)| WrittenLoan::new(loan, kept))
            .chain(shared.into_iter().map(|loan| WrittenLoan::shared(loans, loan)))
            .collect()
    }
}

/// The inputs that are mutable borrows. The caller still sees what such an input reaches when the body has moved it, so
/// what is written by way of the new owner counts as a write to what the input reaches.
struct MutableInputs<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    loans: &'body Loans<'body>,
    inputs: Box<[(MirStorageId, MovePathId)]>,
}

impl<'body> MutableInputs<'body> {
    fn new(unit: &'body MirUnit, facts: &'body BodyFacts, loans: &'body Loans<'body>) -> Self {
        let inputs = unit
            .storages_with_ids()
            .filter(|(_, storage)| {
                matches!(storage.kind(), MirStorageKind::Parameter(_))
                    && matches!(
                        loans.values().type_data(storage.ty()),
                        TypeData::Borrow { kind: BorrowKind::Mutable, .. }
                    )
            })
            .map(|(id, _)| (id, facts.move_paths().root(id)))
            .collect();

        Self { unit, facts, loans, inputs }
    }

    /// Returns the inputs that the body may have moved when the code at each location of a block runs.
    fn moved_in(&self, body: &BodyLoans<'_>, block: MirBlockId) -> HashMap<BodyLocation, Vec<MirStorageId>> {
        let mut moved = HashMap::new();

        if self.inputs.is_empty() {
            return moved;
        }

        let analysis = InitializationAnalysis::new(self.unit, self.facts);

        body.initialized.replay(&analysis, self.unit, block, |location, state| {
            let mut gone = self
                .inputs
                .iter()
                .filter(|(_, path)| state.own_state(*path).1)
                .map(|(storage, _)| *storage)
                .collect::<Vec<_>>();

            if let BodyLocation::Operation(id) = location {
                let operation = self.unit.operation(id).expect("a block lists operations of its body");

                operation.kind().for_each_place_effect(|storage, projections, effect| {
                    if effect == MirPlaceEffect::Move
                        && projections.is_empty()
                        && self.inputs.iter().any(|(input, _)| *input == storage)
                    {
                        gone.push(storage);
                    }
                });
            }

            if !gone.is_empty() {
                moved.insert(location, gone);
            }
        });

        moved
    }

    /// Returns the loans of these inputs that code may write through when it gets what holds the loans in `given`.
    fn written(&self, state: &LoanState, moved: &[MirStorageId], given: &DenseSet<LoanId>) -> Vec<WrittenLoan> {
        let mut reached = state.mutable(self.loans, given);

        reached.union_with(given);

        moved
            .iter()
            .filter_map(|input| {
                reached.iter().find(|loan| {
                    let loan = self.loans.loan(*loan);

                    !loan.is_made_by_body() && loan.place().storage() == *input
                })
            })
            .map(|loan| WrittenLoan::new(loan, None))
            .collect()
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

        let releasing = unit
            .operations_with_ids()
            .filter(|(_, operation)| changes_at_end(loans, operation.kind()) == Some(EndChanges::OwnedMemory))
            .filter(runs_code)
            .map(|(id, _)| id)
            .collect();

        let stops = live_at_stops(unit, facts, loans);
        let inputs = MutableInputs::new(unit, facts, loans);
        let mut pointers = Vec::new();
        let mut written = HashMap::new();

        for block in facts.order() {
            let moved = inputs.moved_in(body, *block);

            held.replay(&analysis, unit, *block, |location, state| {
                let mut settled = None;

                let given = match location {
                    BodyLocation::Operation(id) => {
                        let operation = unit.operation(id).expect("a block lists operations of its body").kind();
                        let writes = others.get(&id);

                        settled = settled_receiver(unit, loans, operation);

                        let given_to = |writes: &WriteSet| {
                            let mut given =
                                GivenLoans::new(loans, writes.passes_shared_borrows(), writes.reaches_outside());

                            if evaluates_default(operation) && (loans.rules.default_changes_inputs)(id) {
                                let reached = given.with(None);

                                analysis.add_operation_loans(state, operation, reached);

                                for loan in reached.iter().collect::<Vec<_>>() {
                                    state.add_storage_loans(loans, loans.loan(loan).place().storage(), reached);
                                }
                            } else if matches!(operation, MirOperationKind::Async(_)) {
                                analysis.add_operation_loans(state, operation, given.with(None));
                            } else {
                                writes.for_each_operand(operation, |operand, position| {
                                    let into = given.with(unit.operand_type(operand));

                                    // A call whose declaration names parts of an input changes only those.
                                    if !position
                                        .is_some_and(|position| analysis.add_written_parts(state, id, position, into))
                                    {
                                        analysis.add_written_loans(
                                            state,
                                            operand,
                                            writes.passes_shared_borrows(),
                                            into,
                                        );
                                    }
                                });
                            }

                            given
                        };

                        if hands_out_pointer(unit, loans, id) {
                            // Nothing may write through a pointer that comes from a shared borrow.
                            for loan in state.writable(loans, &given_to(&WriteSet::anything()).all(), false) {
                                pointers.push((id, pointed_into(unit, loans.loan(loan).place())));
                            }
                        }

                        let mut given = writes.map_or_else(|| GivenLoans::new(loans, false, false), given_to);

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

                        // Other tasks can also change atomic and guarded storage through a shared borrow.
                        let mut given = GivenLoans::new(loans, true, true);

                        // Other tasks run meanwhile, and they may hold any borrow that is still in use.
                        if let Some(live) = stops.get(&block) {
                            let is_live = |holder| match holder {
                                Holder::Storage(storage) => live.is_storage_live(storage),
                                Holder::Value(value) => live.is_value_live(value),
                            };

                            state.add_active_loans(loans, is_live, given.with(None));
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

                let mut loans = given.written(state, loans);

                if let Some(receiver) = loans.iter_mut().find(|written| Some(written.loan) == settled) {
                    receiver.is_settled = true;
                }

                if let Some(moved) = moved.get(&location) {
                    let of_inputs = inputs.written(state, moved, &given.all());

                    loans = loans.into_iter().chain(of_inputs).collect();
                }

                if !loans.is_empty() {
                    written.insert(location, loans);
                }
            });
        }

        Self {
            exposed: ExposedPlaces::find(unit, facts, pointers),
            written,
            others,
            exposing,
            ambient,
            idle,
            releasing,
        }
    }

    /// Returns what the other code that an operation runs may change. An operation that runs no other code changes
    /// nothing this way.
    pub(super) fn other_code(&self, operation: MirOperationId) -> &WriteSet {
        static NOTHING: WriteSet = WriteSet::nothing();

        self.others.get(&operation).unwrap_or(&NOTHING)
    }

    /// Returns the places that any other code may change at a location.
    pub(super) fn exposed(&self, location: BodyLocation) -> impl Iterator<Item = &MirPlace> {
        self.exposed.at(location)
    }

    /// Whether the other code that an operation runs may change the exposed places.
    pub(super) fn changes_exposed(&self, operation: MirOperationId) -> bool {
        self.exposing.contains(&operation)
    }

    /// Whether an operation runs code that may hand out what lies outside the body.
    pub(super) fn uses_outside(&self, operation: MirOperationId) -> bool {
        self.ambient.contains(&operation)
    }

    /// Whether an operation cleans up a place that never holds a value there.
    pub(super) fn is_idle(&self, operation: MirOperationId) -> bool {
        self.idle.contains(&operation)
    }

    /// Whether an operation releases memory that the value which it ends owns.
    pub(super) fn releases_owned(&self, operation: MirOperationId) -> bool {
        self.releasing.contains(&operation)
    }

    /// Returns the loans that a location may write through.
    pub(super) fn written(&self, location: BodyLocation) -> &[WrittenLoan] {
        self.written.get(&location).map_or(&[], |loans| loans)
    }
}

/// Returns what the body may still read at each place where it stops and other code may run.
fn live_at_stops(unit: &MirUnit, facts: &BodyFacts, loans: &Loans<'_>) -> HashMap<MirBlockId, LivenessState> {
    let is_stop = |block: &MirBlockId| {
        unit.block(*block)
            .is_some_and(|block| stops_the_body(block.terminator().kind()))
    };

    let stops = facts.order().iter().copied().filter(is_stop).collect::<Vec<_>>();

    if stops.is_empty() || loans.is_empty() {
        return HashMap::new();
    }

    let analysis = LivenessAnalysis::new(unit, loans, &|_| true);
    let live = solve_backward(unit, facts, &analysis);
    let mut states = HashMap::new();

    for block in stops {
        live.replay(&analysis, unit, facts, block, |location, state| {
            if matches!(location, BodyLocation::Terminator(_)) {
                states.insert(block, state.clone());
            }
        });
    }

    states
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

/// Returns the borrow of its receiver that the call of a destructor gets, when the destructor promises something about
/// the receiver. A postcondition can't mention an owned input that the body changes, so the receiver stays as it is.
fn settled_receiver(unit: &MirUnit, loans: &Loans<'_>, operation: &MirOperationKind) -> Option<LoanId> {
    let MirOperationKind::Call(call) = operation else {
        return None;
    };

    let MirCallTarget::Direct(callee) = call.target() else {
        return None;
    };

    let [receiver] = call.arguments() else {
        return None;
    };

    let MirOperand::Value(borrow) = receiver.value() else {
        return None;
    };

    if !matches!(callee.instance().definition().symbol(), AnySymbolId::Destructor(_)) {
        return None;
    }

    let input = BodyTerms::unused_input(0, unit.value(*borrow)?.ty());

    let is_mentioned = call.phase_behaviors()?.body().predicate_guarantees().iter().any(|promise| {
        promise.condition().is_some_and(|condition| {
            let condition = decode_condition(loans.values(), condition, std::slice::from_ref(&input))
                .expect("a checked contract condition belongs to the body's semantic store");

            mentions(&condition, &input)
        })
    });

    is_mentioned.then(|| loans.created_by(*borrow)).flatten()
}

fn mentions(condition: &ExecutionCondition, input: &ExecutionCondition) -> bool {
    condition == input || condition.children().any(|part| mentions(part, input))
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

/// Whether a loan is a whole input that is a shared borrow of storage that code can change through it. A part of an input
/// that a declaration names lies within the whole one.
fn changes_reached(loans: &Loans<'_>, loan: LoanId) -> bool {
    let loan = loans.loan(loan);

    !loan.is_made_by_body()
        && loan.place().projections().is_empty()
        && matches!(loans.values().type_data(loan.place().ty()), TypeData::Borrow { kind: BorrowKind::Shared, target }
            if (loans.rules.changes_shared)(*target))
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
                let declared = (loans.rules.declared)(operation).and_then(|declared| declared.writes.clone());

                return match declared {
                    Some(writes) => writes,
                    // Without a clause, a `const` function may change what its parameters and its receiver reach.
                    None if calls_constant(unit, loans.values(), call) => WriteSet::mutable_inputs(),
                    None => WriteSet::anything(),
                };
            }
        },
        MirOperationKind::Cleanup { .. } | MirOperationKind::Destroy { .. } => {
            changes_at_end(loans, operation) == Some(EndChanges::Anything)
        }
        MirOperationKind::Memory(memory) => {
            !only_observes(memory.kind())
                && !memory
                    .contract()
                    .is_some_and(|contract| contract.constant().is_some() || is_pure(contract.behaviors()))
        }
        MirOperationKind::Async(operation) => runs_other_code(operation),
        MirOperationKind::Host(_)
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. } => true,
        _ => false,
    };

    if changes_anything {
        WriteSet::anything()
    } else {
        WriteSet::nothing()
    }
}

/// Returns what the end of a value that an operation runs may change.
fn changes_at_end(loans: &Loans<'_>, operation: &MirOperationKind) -> Option<EndChanges> {
    match operation {
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup {
            phase: MirCleanupPhase::LifecycleResolution, place, ..
        }
        | MirOperationKind::Destroy { place, .. } => Some((loans.rules.end_changes)(place.ty())),
        _ => None,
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
        MirOperationKind::Async(operation) => runs_other_code(operation),
        MirOperationKind::Host(_) => true,
        _ => false,
    }
}

/// Whether an async operation runs code besides the body's own: a frame that it enters or composes, a task that it
/// starts or a run that it hands a result to. Making or moving an inactive frame, taking the outcome of an awaited one and
/// observing cancellation run none.
const fn runs_other_code(operation: &MirAsyncOperation) -> bool {
    !matches!(
        operation,
        MirAsyncOperation::CreateFrame { .. }
            | MirAsyncOperation::MoveInactiveFrame { .. }
            | MirAsyncOperation::CommitAwaitedCompletion { .. }
            | MirAsyncOperation::ObserveFrameCancellation
            | MirAsyncOperation::ObserveCurrentRunCancellation { .. }
    )
}

/// Whether a call with a declared write set may change memory that it reaches through a raw pointer in its inputs.
fn leads_to_pointers(unit: &MirUnit, loans: &Loans<'_>, operation: MirOperationId, writes: &WriteSet) -> bool {
    let mut leads = false;

    if writes.is_listed() {
        let operation = unit.operation(operation).expect("a changing operation belongs to its body");

        writes.for_each_operand(operation.kind(), |operand, _| {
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
pub(in crate::body) fn calls_constant(unit: &MirUnit, values: &SemanticValueStore, call: &MirCall) -> bool {
    call.constant().is_some()
        || matches!(call.target(), MirCallTarget::Indirect { callee, .. }
            if unit.operand_type(callee).is_some_and(|ty| is_constant_callable(values, ty)))
}

/// Whether a type is that of `const` functions.
pub(in crate::body) fn is_constant_callable(values: &SemanticValueStore, ty: TypeId) -> bool {
    matches!(values.type_data(ty), TypeData::Callable(callable)
        if callable.constness() == CallableConstness::Constant)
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
            | CheckedMemoryOperationKind::Address { .. }
            | CheckedMemoryOperationKind::Null { .. }
            | CheckedMemoryOperationKind::IsNull { .. }
            | CheckedMemoryOperationKind::Offset { .. }
            | CheckedMemoryOperationKind::ByteAddress { .. }
            | CheckedMemoryOperationKind::Reinterpret { .. }
            | CheckedMemoryOperationKind::CallableFromPointer { .. }
            | CheckedMemoryOperationKind::PointerFromCallable { .. }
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
