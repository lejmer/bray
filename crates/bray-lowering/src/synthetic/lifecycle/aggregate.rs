use bray_ir::{MirOperand, MirPlace, MirProjectionKind};

use super::super::{SyntheticLowerer, SyntheticLoweringContext, SyntheticLoweringError};

/// How a loop over the elements of a sequence knows which of them are left.
pub(super) enum StoredElements {
    /// Every index below the length has an element, and nothing records which of them ended.
    All,
    /// The raw buffer behind the borrow counts its elements, and the count shrinks as they end.
    Counted(MirOperand),
    /// The occupancy of a slot buffer knows the slots with an element. It gives up each one as its element ends, when
    /// the loop ends the elements.
    Marked {
        /// The place of the occupancy.
        occupancy: MirPlace,
        /// The operation that finds the next slot.
        next: bray_bound_tree::LifecycleCallable,
        /// The operation that gives up a slot.
        vacate: Option<bray_bound_tree::LifecycleCallable>,
    },
}

impl<C: SyntheticLoweringContext + ?Sized> SyntheticLowerer<'_, C> {
    #[expect(
        clippy::too_many_arguments,
        reason = "array lifecycle emission joins element and length identities with the MIR lifecycle context"
    )]
    pub(super) fn push_array_lifecycle(
        &mut self,
        builder: &mut bray_ir::MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        place: MirPlace,
        element: bray_symbols::TypeId,
        length: bray_symbols::ConstantTermId,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let length = self.context.array_length(length)?;

        if !builder.target().machine().fits_usize(u128::from(length)) {
            return Err(SyntheticLoweringError::LayoutOverflow(place.ty()).into());
        }

        if length == 0 {
            return Ok(block);
        }

        let integer = self
            .context
            .representation_type(bray_compiler_known::RepresentationRole::ScalarUsize)?;

        let length = crate::operand::integer_constant(self.context.semantic_values(), integer, length)
            .map_err(SyntheticLoweringError::SemanticValue)?;

        self.push_sequence_lifecycle(builder, block, source, role, place, element, length, StoredElements::All)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "sequence lifecycle emission needs element, runtime length, and remaining elements with the MIR context"
    )]
    pub(super) fn push_sequence_lifecycle(
        &mut self,
        builder: &mut bray_ir::MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        place: MirPlace,
        element: bray_symbols::TypeId,
        length: MirOperand,
        elements: StoredElements,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let integer = builder.operand_type(&length);

        let boolean = self
            .context
            .representation_type(bray_compiler_known::RepresentationRole::ScalarBool)?;

        let constant = |value| {
            crate::operand::integer_constant(self.context.semantic_values(), integer, value)
                .map_err(SyntheticLoweringError::SemanticValue)
        };

        let phase = match role {
            bray_ir::MirGeneratedLifecycleRole::Destroy(
                bray_ir::MirDestructionDisposition::Ordinary | bray_ir::MirDestructionDisposition::Dynamic,
            )
            | bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => bray_bound_tree::LifecyclePhase::Resolve,
            role => role.phase(),
        };

        if matches!(
            self.context.lifecycle_action(element, phase)?,
            bray_bound_tree::LifecycleAction::None
        ) {
            if let StoredElements::Counted(buffer) = elements {
                let retirement = super::storage::buffer_cleanup_progress(builder, buffer, constant(0)?);

                self.push_lifecycle_operation(builder, block, source, retirement)?;
            }

            return Ok(block);
        }

        let outcome = self.cleanup_outcome(builder, block, source)?;

        // The occupancy names each slot in a block of its own, where the loop starts again after an element.
        let search = match &elements {
            StoredElements::Marked { occupancy, next, .. } => {
                Some(self.push_slot_search(builder, block, source, occupancy, next, length.clone())?)
            }
            StoredElements::All | StoredElements::Counted(_) => None,
        };

        let (start, length) = match &search {
            Some(search) => (search.block, search.next.clone()),
            None => (block, length),
        };

        let cleanup =
            bray_ir::MirReverseLoop::new(builder, start, source, length, boolean, [constant(0)?, constant(1)?], None)
                .map_err(|cause| self.capacity_error(cause))?;

        let retained = if matches!(elements, StoredElements::All)
            && self.frame.is_some()
            && matches!(role, bray_ir::MirGeneratedLifecycleRole::Destroy(_))
            && !matches!(
                self.context
                    .lifecycle_action(element, bray_bound_tree::LifecyclePhase::Cancel)?,
                bray_bound_tree::LifecycleAction::None
            ) {
            let broadcast = builder
                .push_block(source.clone(), bray_ir::MirBlockKind::CleanupBroadcast)
                .map_err(|cause| self.capacity_error(cause))?;

            let end = self.push_sequence_lifecycle(
                builder,
                broadcast,
                source,
                bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::TaskCancellation),
                place.clone(),
                element,
                MirOperand::Copy(cleanup.counter.clone()),
                StoredElements::All,
            )?;

            let collection = outcome.collection();

            let retention = collection.retention().expect("array cleanup retains its source contract");

            builder.set_terminator(
                end,
                source.clone(),
                bray_ir::MirTerminatorKind::Goto(bray_ir::MirEdge::new(retention.broadcast(), [])),
            );

            outcome
                .clone()
                .with_retention(Some(std::sync::Arc::new(retention.as_ref().clone().with_broadcast(broadcast))))
        } else {
            outcome.clone()
        };

        // The loop owns the counter while its indexed child retains the same storage identity.
        let child = place.project(MirProjectionKind::Index(MirOperand::Copy(cleanup.counter.clone())), element);

        let index = MirOperand::Copy(cleanup.counter.clone());

        let retirement = match &elements {
            StoredElements::All | StoredElements::Marked { vacate: None, .. } => None,
            StoredElements::Counted(buffer) => {
                Some(super::storage::buffer_cleanup_progress(builder, buffer.clone(), index))
            }
            StoredElements::Marked { occupancy, vacate: Some(vacate), .. } => {
                Some(self.slot_vacancy(builder, cleanup.body, source, occupancy, vacate, index)?)
            }
        };

        let completed =
            self.push_child_lifecycle_operation(builder, cleanup.body, source, role, child, &retained, retirement)?;

        if let Some(search) = &search {
            self.continue_slot_search(builder, completed, source, search, MirOperand::Copy(cleanup.counter.clone()))?;
        } else {
            cleanup.close(builder, completed, source, None);
        }

        self.finish_cleanup_outcome(builder, cleanup.continuation, source, &outcome, &mut None)
    }
}
