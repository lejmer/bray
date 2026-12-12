use std::collections::BTreeMap;

use bray_bound_tree::LifecycleCallable;
use bray_ir::{
    MirBlockId, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind,
    MirStoreKind, MirTerminatorKind, MirUnitBuilder, MirValueId,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::super::{SyntheticLowerer, SyntheticLoweringContext, SyntheticLoweringError};
use crate::DestructionBody;
use crate::cleanup_outcome::CleanupOutcome;

impl<C: SyntheticLoweringContext + ?Sized> SyntheticLowerer<'_, C> {
    /// Runs a type's destructor and then ends the parts the destructor left in its receiver, however its body ended.
    pub(super) fn push_destruction_body(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: MirPlace,
        callable: &LifecycleCallable,
    ) -> Result<MirBlockId, C::Error> {
        let body = self.context.destruction_body(callable.callable)?;

        let reports = body
            .unit
            .blocks()
            .iter()
            .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Return { report: Some(_), .. }));

        let Some(continuation) = body.unit.cleanup_continuation() else {
            let result = self.push_destructor_call(builder, block, source, &place, callable, None)?;

            return self
                .check_lifecycle_value(builder, block, source, result, callable.result.ty(), reports)
                .map(|(block, _)| block);
        };

        let outcome = match &self.collection {
            Some(collection) => collection.clone(),
            None => {
                let outcome = self.allocate_outcome(builder, source)?;

                outcome
                    .reset(builder, block, source)
                    .map_err(|cause| self.capacity_error(cause))?;

                outcome
            }
        };

        let record = match continuation.record() {
            Some(record) => {
                let record = body.unit.storage(record).expect("checked body has its record parameter");

                Some(self.lend_receiver_record(builder, block, source, body.types[&record.ty()])?)
            }
            None => None,
        };

        let result = self.push_destructor_call(builder, block, source, &place, callable, record.as_ref())?;

        let block = self.collect_destructor_outcome(builder, block, source, &outcome, result, reports)?;

        if self.collection.is_none() {
            outcome
                .enter_shield(builder, block, source)
                .map_err(|cause| self.capacity_error(cause))?;
        }

        let places = [
            Some((continuation.receiver(), place)),
            continuation.record().zip(record),
        ]
        .into_iter()
        .flatten()
        .collect();

        let finish = self.push_receiver_tail(builder, block, source, places, &body, &outcome)?;

        self.finish_cleanup_outcome(builder, finish, source, &outcome, &mut None)
    }

    fn push_destructor_call(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: &MirPlace,
        callable: &LifecycleCallable,
        record: Option<&MirPlace>,
    ) -> Result<MirValueId, C::Error> {
        let pointer = self.mutable_borrow_of(place.ty())?;

        crate::lifecycle_call::lower_lifecycle_call(
            bray_ir::MirCallableReference::new(callable.callable, callable.abi),
            None,
            pointer,
            place.clone(),
            Some(BorrowKind::Mutable),
            callable.result,
            true,
            record.map(|place| MirOperand::Copy(place.clone())),
            callable.phase_behaviors.clone(),
            |operation, ty| builder.push_operation(block, source.clone(), operation, ty),
        )
        .map_err(|cause| self.capacity_error(cause))
    }

    fn mutable_borrow_of(&self, target: TypeId) -> Result<TypeId, C::Error> {
        self.context
            .semantic_values()
            .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target })
            .map_err(|cause| SyntheticLoweringError::SemanticValue(cause).into())
    }

    /// Adds how a destructor's body ended to `outcome` and returns the block that follows each of its exits.
    fn collect_destructor_outcome(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        outcome: &CleanupOutcome,
        result: MirValueId,
        reports: bool,
    ) -> Result<MirBlockId, C::Error> {
        let invalid = |cause| self.capacity_error(cause);

        let completes = matches!(
            builder.last_operation(block).map(bray_ir::MirOperation::kind),
            Some(MirOperationKind::Call(call)) if call.has_non_unwinding_invocation()
        );

        if completes {
            return if reports {
                outcome
                    .check_completed_report(builder, block, source, &mut Some(MirOperand::Value(result)))
                    .map_err(invalid)
            } else {
                Ok(block)
            };
        }

        let (completed, _, failed) = outcome
            .check_completion(builder, block, source, Some(MirOperand::Value(result)), reports)
            .map_err(invalid)?;

        builder.set_terminator(completed, source.clone(), MirTerminatorKind::Goto(MirEdge::new(failed, [])));

        Ok(failed)
    }

    /// Allocates the record that a destructor's body shares with the cleanup of its receiver, and returns the place of
    /// the borrow that the body takes.
    fn lend_receiver_record(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        pointer: TypeId,
    ) -> Result<MirPlace, C::Error> {
        let TypeData::Borrow { target, .. } = *self.context.semantic_values().type_data(pointer) else {
            panic!("a checked destructor record parameter is a mutable borrow");
        };

        let [record, parameter] = [target, pointer].map(|ty| {
            builder
                .push_storage(source.clone(), MirStorageKind::Temporary, ty)
                .map(|storage| MirPlace::new(storage, [], ty))
        });

        let record = record.map_err(|cause| self.capacity_error(cause))?;
        let parameter = parameter.map_err(|cause| self.capacity_error(cause))?;

        let borrowed = builder
            .push_operation(
                block,
                source.clone(),
                MirOperationKind::Borrow { kind: BorrowKind::Mutable, place: record },
                Some(pointer),
            )
            .map_err(|cause| self.capacity_error(cause))?;

        self.push_lifecycle_operation(
            builder,
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: parameter.clone(),
                value: MirOperand::Value(borrowed.result().expect("record borrow produces its pointer")),
            },
        )?;

        Ok(parameter)
    }

    /// Ends the parts of a destructor's receiver and returns the block that follows.
    fn push_receiver_tail(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        places: BTreeMap<bray_ir::MirStorageId, MirPlace>,
        body: &DestructionBody,
        outcome: &CleanupOutcome,
    ) -> Result<MirBlockId, C::Error> {
        let finish = builder
            .push_block(source.clone(), builder.block_kind(block))
            .map_err(|cause| self.capacity_error(cause))?;

        let block = self.begin_receiver_resolution(builder, block, source)?;
        let disposition = self.abandoned.clone().expect("destruction has its selected disposition");
        let disposition_type = builder.operand_type(&disposition);

        // Each disposition owns its copy of the tail. The source machine body is shared.
        let tail = |builder: &mut MirUnitBuilder, abandoned: bool| {
            let abandoned = abandoned.then_some(MirOperand::Immediate {
                value: MirImmediateValue::Boolean(true),
                ty: disposition_type,
            });

            bray_ir::append_cleanup_continuation(
                builder,
                &body.unit,
                &body.types,
                &body.callables,
                places.clone(),
                abandoned.as_ref(),
                &outcome.collection(),
                finish,
                builder.block_kind(block),
            )
            .map(|tail| MirEdge::new(tail, []))
            .map_err(|cause| self.capacity_error(cause))
        };

        let terminator = match disposition {
            MirOperand::Immediate { value: MirImmediateValue::Boolean(abandoned), .. } => {
                MirTerminatorKind::Goto(tail(builder, abandoned)?)
            }
            condition => MirTerminatorKind::Branch {
                condition,
                then_edge: tail(builder, true)?,
                else_edge: tail(builder, false)?,
            },
        };

        builder.set_terminator(block, source.clone(), terminator);

        Ok(finish)
    }

    fn begin_receiver_resolution(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, C::Error> {
        Ok(match builder.block_kind(block) {
            bray_ir::MirBlockKind::LifecycleResolution => block,
            bray_ir::MirBlockKind::Ordinary => {
                let broadcast = builder
                    .push_block(source.clone(), bray_ir::MirBlockKind::CleanupBroadcast)
                    .map_err(|cause| self.capacity_error(cause))?;

                let resolution = builder
                    .push_block(source.clone(), bray_ir::MirBlockKind::LifecycleResolution)
                    .map_err(|cause| self.capacity_error(cause))?;

                builder.set_terminator(
                    block,
                    source.clone(),
                    MirTerminatorKind::BeginCleanup(bray_ir::MirCleanupEdge::new(
                        bray_ir::MirCleanupPhase::TaskCancellation,
                        MirEdge::new(broadcast, []),
                    )),
                );

                builder.set_terminator(
                    broadcast,
                    source.clone(),
                    MirTerminatorKind::ContinueCleanup(bray_ir::MirCleanupEdge::new(
                        bray_ir::MirCleanupPhase::LifecycleResolution,
                        MirEdge::new(resolution, []),
                    )),
                );

                resolution
            }
            bray_ir::MirBlockKind::CleanupBroadcast => {
                unreachable!("receiver destruction belongs to lifecycle resolution")
            }
        })
    }
}
