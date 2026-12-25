//! A small builder of MIR bodies for the flow checker's tests.

use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirCleanupCollection, MirCleanupEdge, MirCleanupPhase, MirEdge,
    MirFrameDescriptor, MirFrameRetention, MirFrameState, MirFrameStateId, MirOperand, MirOperationId,
    MirOperationKind, MirPlace, MirPredicateReference, MirProjectionKind, MirRuntimeReference, MirScopeEnd,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirSuspensionKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
    MirUnitKind, MirValueId,
};
use bray_runtime_interface::{ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::{BorrowKind, CallFacts, ConstantTermData, SymbolOrdinal, TypeId};

use super::callees::KnownCallees;
use super::dataflow::{BodyLocation, solve_forward};
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, InitializationState};
use super::loans::{BorrowRules, EndChanges, OutsideResult};
use super::obligations::BodyClauses;
use super::paths::{MovePathId, MovePaths};
use super::terms::PredicateCondition;
use super::values::TypeRequirements;

/// A body whose declaration states no contract.
pub(super) const NO_CLAUSES: BodyClauses<'static> = BodyClauses {
    constraints: &[],
    inputs: &[],
    types: &TypeRequirements::new(),
    requires: &[],
    ensures: &[],
    presents_result: false,
    vouched: &[],
    completion: None,
    promises: &[],
    compile_time: false,
};

/// No `const` function is called.
pub(super) static NO_CALLEES: std::sync::LazyLock<KnownCallees> = std::sync::LazyLock::new(KnownCallees::default);

/// A body whose predicate calls say nothing to a proof.
pub(super) const NO_CONDITIONS: &dyn Fn(&bray_ir::MirCallTarget) -> Option<PredicateCondition> = &|_| None;

pub(super) struct Body {
    pub(super) builder: MirUnitBuilder,
    pub(super) source: MirSourceAnchor,
    pub(super) ty: TypeId,
    pub(super) values: bray_symbols::SemanticValueStore,
    /// The states in which a suspended frame waits, for the body of an async callable.
    suspensions: Option<Vec<MirFrameState>>,
}

const FRAME: ProtectedAsyncFrameId = ProtectedAsyncFrameId::new([7; 32]);

const ABI: RuntimeAbiVersion = RuntimeAbiVersion::new(1, 0);

impl Body {
    pub(super) fn new() -> Self {
        Self::of_kind(MirUnitKind::Synchronous)
    }

    /// Starts the body of an async callable.
    pub(super) fn frame() -> Self {
        Self {
            suspensions: Some(Vec::new()),
            ..Self::of_kind(MirUnitKind::ProtectedAsyncFrame(FRAME))
        }
    }

    fn of_kind(kind: MirUnitKind) -> Self {
        let bound = bray_testing::test_bound_unit(7);

        let builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            kind,
            bray_testing::test_mir_target(),
        );

        let values = values();

        let ty = values
            .intern_type(bray_symbols::TypeData::tuple([]))
            .expect("the unit type interns");

        Self {
            builder,
            source: MirSourceAnchor::from(bound.key().source()),
            ty,
            values,
            suspensions: None,
        }
    }

    pub(super) fn storage(&mut self, kind: MirStorageKind) -> MirPlace {
        self.storage_of(kind, self.ty)
    }

    fn storage_of(&mut self, kind: MirStorageKind, ty: TypeId) -> MirPlace {
        let storage = self
            .builder
            .push_storage(self.source.clone(), kind, ty)
            .expect("test storage fits");

        MirPlace::new(storage, [], ty)
    }

    /// Adds a pointer storage that addresses the target of the owned indirection in `owner`.
    pub(super) fn owned_target_pointer(&mut self, owner: &MirPlace) -> MirPlace {
        let target = owner.project(MirProjectionKind::OwnedTarget, self.ty);

        let storage = self
            .builder
            .push_address_storage(self.source.clone(), self.ty, target)
            .expect("test storage fits");

        MirPlace::new(storage, [], self.ty)
    }

    pub(super) fn block(&mut self) -> MirBlockId {
        self.builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .expect("test block fits")
    }

    pub(super) fn store(&mut self, block: MirBlockId, destination: &MirPlace, value: MirOperand) {
        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: destination.clone(),
                    value,
                },
                None,
            )
            .expect("test operation fits");
    }

    pub(super) fn borrow(&mut self, block: MirBlockId, kind: BorrowKind, place: &MirPlace) -> MirValueId {
        let ty = self
            .values
            .intern_type(bray_symbols::TypeData::Borrow { kind, target: self.ty })
            .expect("the borrow type interns");

        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Borrow { kind, place: place.clone() },
                Some(ty),
            )
            .expect("test operation fits")
            .result()
            .expect("a borrow has a result")
    }

    /// Places a cleanup candidate: the lifecycle resolution of an owner at a scope exit.
    pub(super) fn cleanup(&mut self, block: MirBlockId, place: &MirPlace) {
        self.cleanup_in(block, MirCleanupPhase::LifecycleResolution, place);
    }

    pub(super) fn cleanup_in(&mut self, block: MirBlockId, phase: MirCleanupPhase, place: &MirPlace) {
        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Cleanup { phase, place: place.clone(), collection: None },
                None,
            )
            .expect("test operation fits");

        self.builder.mark_cleanup_candidate(block, bray_ir::MirCleanupExit::Successful);
    }

    /// Places a cleanup candidate that may suspend the frame. `broadcast` cancels the frame's tasks meanwhile.
    pub(super) fn suspending_cleanup(&mut self, block: MirBlockId, place: &MirPlace, broadcast: MirBlockId) {
        let [state, report] = [
            self.storage(MirStorageKind::Temporary),
            self.storage(MirStorageKind::Temporary),
        ];

        let retention = Arc::new(MirFrameRetention::new(broadcast, []));
        let collection = MirCleanupCollection::new(state, report).with_retention(Some(retention));

        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Cleanup {
                    phase: MirCleanupPhase::LifecycleResolution,
                    place: place.clone(),
                    collection: Some(Box::new(collection)),
                },
                None,
            )
            .expect("test operation fits");

        self.builder.mark_cleanup_candidate(block, bray_ir::MirCleanupExit::Successful);
    }

    /// Ends `block` by suspending the frame until it resumes in `resume`. `broadcast` cancels the frame's tasks meanwhile.
    pub(super) fn suspend(&mut self, block: MirBlockId, broadcast: MirBlockId, resume: MirBlockId) {
        let cancelled = self.block();

        self.end(cancelled, RETURN);

        let suspensions = self.suspensions.as_mut().expect("only a frame suspends");
        let state = MirFrameStateId::new(u32::try_from(suspensions.len() + 1).expect("test state fits"));

        suspensions.push(MirFrameState::new(state, resume, MirFrameRetention::new(broadcast, [])));

        self.end(
            block,
            MirTerminatorKind::Suspend {
                kind: MirSuspensionKind::Yield,
                payload: None,
                resume_state: state,
                resume: MirEdge::new(resume, []),
                cancellation: MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(cancelled, [])),
                registration: MirRuntimeReference::new(RuntimeAbiRole::SuspensionRegistration, ABI),
                wake: MirRuntimeReference::new(RuntimeAbiRole::Wake, ABI),
            },
        );
    }

    /// Marks the only point where control leaves the scope of these storages.
    pub(super) fn end_scope(&mut self, block: MirBlockId, places: &[&MirPlace]) {
        let position = self.builder.operation_count(block);
        let storages = places.iter().map(|place| place.storage()).collect();

        self.builder.set_scope_ends(vec![MirScopeEnd::new(block, position, storages)]);
    }

    pub(super) fn destroy(&mut self, block: MirBlockId, place: &MirPlace) {
        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Destroy {
                    place: place.clone(),
                    collection: None,
                    abandoned: None,
                },
                None,
            )
            .expect("test operation fits");
    }

    pub(super) fn parameter(&mut self, block: MirBlockId) -> MirValueId {
        self.builder
            .push_block_parameter(block, self.source.clone(), self.ty)
            .expect("test block parameter fits")
    }

    pub(super) fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
        self.builder.set_terminator(block, self.source.clone(), terminator);
    }

    pub(super) fn part(&self, place: &MirPlace, ordinal: u32) -> MirPlace {
        place.project(MirProjectionKind::TupleField(ordinal), self.ty)
    }

    /// Returns the element of an array at a fixed position from the start.
    pub(super) fn element(&self, place: &MirPlace, position: u32) -> MirPlace {
        place.project(MirProjectionKind::ElementFromStart(position), self.ty)
    }

    /// Returns the element of an array at the index that `index` holds.
    pub(super) fn index(&self, place: &MirPlace, index: &MirPlace) -> MirPlace {
        place.project(MirProjectionKind::Index(MirOperand::Copy(index.clone())), self.ty)
    }

    pub(super) fn constant(&self, value: i64) -> MirOperand {
        let data = bray_symbols::ConstantValueData::new(
            self.ty,
            bray_symbols::ConstantValueKind::Integer(crate::constant::from_big_integer(value.into())),
        );

        MirOperand::Constant {
            value: self.values.intern_constant_value(data).expect("test constant interns"),
            ty: self.ty,
        }
    }

    pub(super) fn binary(
        &mut self,
        block: MirBlockId,
        operator: MirBinaryOperator,
        left: MirOperand,
        right: MirOperand,
    ) -> MirValueId {
        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Binary { operator, left, right },
                Some(self.ty),
            )
            .expect("test operation fits")
            .result()
            .expect("a binary operation has a result")
    }

    /// Calls a callee without a body of its own on positional arguments and returns the result.
    pub(super) fn call(&mut self, block: MirBlockId, arguments: impl IntoIterator<Item = MirOperand>) -> MirValueId {
        self.call_returning(block, arguments, self.ty)
    }

    /// Calls a callee that states a contract on positional arguments and returns the result.
    pub(super) fn call_with_contract(
        &mut self,
        block: MirBlockId,
        arguments: impl IntoIterator<Item = MirOperand>,
        contract: Arc<bray_symbols::CallablePhaseBehaviors>,
    ) -> MirValueId {
        let call = self.lifecycle_call(arguments, self.ty).with_phase_behaviors(contract);

        self.push_call(block, call, self.ty)
    }

    /// Evaluates a predicate over borrowed arguments.
    pub(super) fn predicate(
        &mut self,
        block: MirBlockId,
        arguments: impl IntoIterator<Item = MirOperand>,
    ) -> MirValueId {
        let condition = self
            .values
            .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
            .expect("test term interns");

        let arguments = arguments.into_iter().collect::<Vec<_>>();
        let reference = MirPredicateReference::condition(condition, arguments.iter().map(|_| self.ty));

        let call = bray_ir::MirCall::protocol(
            bray_ir::MirCallTarget::Predicate(reference),
            bray_bound_tree::BoundCallResult::Immediate(self.ty),
            arguments,
            [],
        );

        self.push_call(block, call, self.ty)
    }

    /// Calls a callee without a body of its own on positional arguments and returns a result of type `result`.
    pub(super) fn call_returning(
        &mut self,
        block: MirBlockId,
        arguments: impl IntoIterator<Item = MirOperand>,
        result: TypeId,
    ) -> MirValueId {
        let call = self.lifecycle_call(arguments, result);

        self.push_call(block, call, result)
    }

    fn lifecycle_call(&self, arguments: impl IntoIterator<Item = MirOperand>, result: TypeId) -> bray_ir::MirCall {
        bray_ir::MirCall::protocol(
            bray_ir::MirCallTarget::Lifecycle {
                role: bray_ir::MirGeneratedLifecycleRole::Quiesce,
                ty: self.ty,
            },
            bray_bound_tree::BoundCallResult::Immediate(result),
            arguments,
            [],
        )
    }

    fn push_call(&mut self, block: MirBlockId, call: bray_ir::MirCall, result: TypeId) -> MirValueId {
        self.builder
            .push_operation(block, self.source.clone(), MirOperationKind::Call(Box::new(call)), Some(result))
            .expect("test operation fits")
            .result()
            .expect("a call has a result")
    }

    /// Finishes the body and returns the store that owns its constants.
    pub(super) fn finish_with_constants(mut self, entry: MirBlockId) -> (MirUnit, bray_symbols::SemanticValueStore) {
        self.describe_frame(entry);

        (self.builder.finish(entry), self.values)
    }

    /// Adds storage that holds a reference to a value of the body's type.
    pub(super) fn reference(&mut self, storage: MirStorageKind, kind: BorrowKind) -> MirPlace {
        let ty = self
            .values
            .intern_type(bray_symbols::TypeData::Borrow { kind, target: self.ty })
            .expect("a reference type interns");

        self.storage_of(storage, ty)
    }

    pub(super) fn deref(&self, place: &MirPlace) -> MirPlace {
        place.project(MirProjectionKind::Dereference, self.ty)
    }

    pub(super) fn finish(self, entry: MirBlockId) -> MirUnit {
        self.finish_with_constants(entry).0
    }

    /// Describes the frame of an async body: the state it starts in, followed by the states it waits in.
    fn describe_frame(&mut self, entry: MirBlockId) {
        let Some(suspensions) = self.suspensions.take() else {
            return;
        };

        let broadcast = self.block();

        self.end(broadcast, RETURN);

        let start = MirFrameState::new(MirFrameStateId::new(0), entry, MirFrameRetention::new(broadcast, []));
        let states = std::iter::once(start).chain(suspensions);

        let descriptor =
            MirFrameDescriptor::new(FRAME, ABI, ProtectedFrameAbiVersions::uniform(ABI), self.ty, None, states)
                .expect("test frame states fit");

        self.builder.set_frame_descriptor(descriptor);
    }
}

/// Returns a store without the types of any body, for checks of bodies that borrow nothing behind a reference.
pub(super) fn values() -> bray_symbols::SemanticValueStore {
    bray_symbols::SemanticValueStore::try_new().expect("test semantic value store is available")
}

static NO_DEFAULTS: BTreeMap<MirOperationId, CallFacts> = BTreeMap::new();
static NO_PARTS: BTreeMap<TypeId, Vec<StorageProjection>> = BTreeMap::new();
static NO_OUTSIDE: BTreeMap<MirOperationId, OutsideResult> = BTreeMap::new();

/// Returns the rules for a body whose callees have no known declaration.
pub(super) fn rules(carries_borrows: &dyn Fn(TypeId) -> bool) -> BorrowRules<'_> {
    BorrowRules {
        carries_borrows,
        carries_references: carries_borrows,
        names_borrows: carries_borrows,
        leads_to_borrows: carries_borrows,
        stores_behind_target: &|_| true,
        stores_named: carries_borrows,
        stores_known: carries_borrows,
        holds_several: carries_borrows,
        stores_deeper: carries_borrows,
        hidden_inputs: &[],
        guards_borrows: &|_| false,
        changes_shared: &|_| false,
        shares_open_storage: &|_| true,
        leads_to_changes: &|_| false,
        changes_borrowed: &|_| false,
        raw_pointer_target: &|_| None,
        leads_to_pointers: &|_| true,
        leads_to_raw_borrows: &|_| true,
        can_have_requirements: &|_| false,
        borrowing_parts: &NO_PARTS,
        declared: &|_| None,
        viewed_receiver: &|_| None,
        kept_parts: &|_, _| None,
        shared_changes: &|_| None,
        defaults: &NO_DEFAULTS,
        default_borrows: &[],
        end_changes: &|_| EndChanges::Anything,
        stays_on_thread: &|_| false,
        contents_stay_on_thread: &|_| false,
        body: None,
        call_parts: &[],
        body_parts: &[],
        call_statics: &[],
        outside: &NO_OUTSIDE,
    }
}

pub(super) fn goto(target: MirBlockId) -> MirTerminatorKind {
    MirTerminatorKind::Goto(MirEdge::new(target, []))
}

pub(super) fn branch(condition: &MirPlace, then: MirEdge, otherwise: MirEdge) -> MirTerminatorKind {
    MirTerminatorKind::Branch {
        condition: MirOperand::Copy(condition.clone()),
        then_edge: then,
        else_edge: otherwise,
    }
}

pub(super) const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None };

pub(super) fn exact_path(paths: &MovePaths, place: &MirPlace) -> MovePathId {
    paths
        .exact(place.storage(), place.projections())
        .expect("test places are exact move paths")
}

/// Solves the initialization analysis and reads its state before the terminator of `block`.
pub(super) fn initialization_before_terminator<T>(
    unit: &MirUnit,
    block: MirBlockId,
    read: impl FnOnce(&MovePaths, &InitializationState) -> T,
) -> T {
    let facts = BodyFacts::new(unit);
    let analysis = InitializationAnalysis::new(unit, &facts);
    let results = solve_forward(unit, &facts, &analysis);
    let mut read = Some(read);
    let mut value = None;

    results.replay(&analysis, unit, block, |location, state| {
        if location == BodyLocation::Terminator(block) {
            value = read.take().map(|read| read(facts.move_paths(), state));
        }
    });

    value.expect("the block's terminator is replayed")
}

/// Goes to one of two blocks, as a condition says.
pub(super) fn branch_on(condition: bray_ir::MirValueId, then: MirBlockId, otherwise: MirBlockId) -> MirTerminatorKind {
    MirTerminatorKind::Branch {
        condition: MirOperand::Value(condition),
        then_edge: MirEdge::new(then, []),
        else_edge: MirEdge::new(otherwise, []),
    }
}
