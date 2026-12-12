//! A small builder of MIR bodies for the body check's tests.

use std::sync::Arc;

use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirOperand, MirOperationKind, MirPlace, MirProjectionKind,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind, MirValueId,
};
use bray_symbols::{BorrowKind, TypeId};

use super::dataflow::{BodyLocation, solve_forward};
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, InitializationState};
use super::obligations::BodyClauses;
use super::paths::{MovePathId, MovePaths};

/// A body whose declaration and callees state no contract.
pub(super) const NO_CLAUSES: BodyClauses<'static> = BodyClauses { body: &[], inputs: 0, callee: &|_| Arc::new([]) };

pub(super) struct Body {
    pub(super) builder: MirUnitBuilder,
    pub(super) source: MirSourceAnchor,
    pub(super) ty: TypeId,
    pub(super) values: bray_symbols::SemanticValueStore,
}

impl Body {
    pub(super) fn new() -> Self {
        let bound = bray_testing::test_bound_unit(7);

        let builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            bray_testing::test_mir_target(),
        );

        let values = bray_symbols::SemanticValueStore::try_new().expect("test semantic value store is available");

        let ty = values
            .intern_type(bray_symbols::TypeData::tuple([]))
            .expect("the unit type interns");

        Self {
            builder,
            source: MirSourceAnchor::from(bound.key().source()),
            ty,
            values,
        }
    }

    pub(super) fn storage(&mut self, kind: MirStorageKind) -> MirPlace {
        let storage = self
            .builder
            .push_storage(self.source.clone(), kind, self.ty)
            .expect("test storage fits");

        MirPlace::new(storage, [], self.ty)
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
        self.cleanup_in(block, bray_ir::MirCleanupPhase::LifecycleResolution, place);
    }

    pub(super) fn cleanup_in(&mut self, block: MirBlockId, phase: bray_ir::MirCleanupPhase, place: &MirPlace) {
        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Cleanup { phase, place: place.clone(), collection: None },
                None,
            )
            .expect("test operation fits");

        self.builder.mark_cleanup_candidate(block);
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

    /// Calls a callee without a body of its own on positional arguments and returns a result of type `result`.
    pub(super) fn call_returning(
        &mut self,
        block: MirBlockId,
        arguments: impl IntoIterator<Item = MirOperand>,
        result: TypeId,
    ) -> MirValueId {
        let call = bray_ir::MirCall::protocol(
            bray_ir::MirCallTarget::Lifecycle {
                role: bray_ir::MirGeneratedLifecycleRole::Quiesce,
                ty: self.ty,
            },
            bray_bound_tree::BoundCallResult::Immediate(result),
            arguments,
            [],
        );

        self.builder
            .push_operation(block, self.source.clone(), MirOperationKind::Call(call), Some(result))
            .expect("test operation fits")
            .result()
            .expect("a call has a result")
    }

    /// Finishes the body and returns the store that owns its constants.
    pub(super) fn finish_with_constants(self, entry: MirBlockId) -> (MirUnit, bray_symbols::SemanticValueStore) {
        (self.builder.finish(entry), self.values)
    }

    pub(super) fn deref(&self, place: &MirPlace) -> MirPlace {
        place.project(MirProjectionKind::Dereference, self.ty)
    }

    pub(super) fn finish(self, entry: MirBlockId) -> MirUnit {
        self.builder.finish(entry)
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

pub(super) const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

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
