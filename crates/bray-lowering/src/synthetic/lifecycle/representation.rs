use bray_ir::{
    MirBlockKind, MirEdge, MirHelperReference, MirOperand, MirOperationKind, MirPlace, MirProjectionKind,
    MirRuntimeReference, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::TypeId;

use super::super::{SyntheticLowerer, SyntheticLoweringContext, SyntheticLoweringError};

impl<C: SyntheticLoweringContext + ?Sized> SyntheticLowerer<'_, C> {
    pub(super) fn push_generated_lifecycle_operations(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        reference: &MirHelperReference,
        place: MirPlace,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let role = bray_ir::MirGeneratedLifecycleRole::from_reference(reference).unwrap_or_else(|| {
            panic!(
                "synthetic lowering contract violation: MissingHelper {value:?}",
                value = reference.clone()
            )
        });

        let action = self.context.lifecycle_action(place.ty(), role.phase())?;

        self.expand_lifecycle_action(builder, block, source, role, place, action, None)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "lifecycle expansion joins the checked action and retirement with the MIR emission position and helper role"
    )]
    pub(super) fn expand_lifecycle_action(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        place: MirPlace,
        action: bray_bound_tree::LifecycleAction,
        retirement: Option<MirOperationKind>,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let runtime_abi = builder.target().runtime_abi();

        use bray_bound_tree::LifecycleAction;

        match action {
            LifecycleAction::None => {
                if let Some(retirement) = retirement {
                    self.push_lifecycle_operation(builder, block, source, retirement)?;
                }

                Ok(block)
            }
            LifecycleAction::Call(callable)
                if callable.callable.definition().callable_symbol().kind() == bray_symbols::SymbolKind::Destructor =>
            {
                self.push_destruction_body(builder, block, source, place, &callable)
            }
            LifecycleAction::Call(callable) => self
                .push_checked_lifecycle_call(builder, block, source, place, callable)
                .map(|(block, _)| block),
            LifecycleAction::Resolve
                if self.frame.is_none() && super::frame::synchronous_resolution_waits(self.context, place.ty())? =>
            {
                // The frame reports its outcome instead of unwinding, so nothing else can end this owner again.
                if let Some(retirement) = retirement {
                    self.push_lifecycle_operation(builder, block, source, retirement)?;
                }

                self.push_lifecycle_frame(
                    builder,
                    block,
                    source,
                    bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution),
                    place,
                )
            }
            LifecycleAction::Resolve => self.push_owner_resolution(builder, block, source, place, retirement),
            LifecycleAction::Future => {
                let outcome = self.cleanup_outcome(builder, block, source)?;

                let operation = match role {
                    bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution) => {
                        if let Some(retirement) = retirement {
                            self.push_lifecycle_operation(builder, block, source, retirement)?;
                        }

                        if self.frame.is_some() {
                            return self.compose_cleanup_frame(
                                builder,
                                block,
                                source,
                                MirOperand::Move(place),
                                bray_ir::MirFrameComposition::Abandon,
                                &outcome,
                            );
                        }

                        // Synchronous represented-part helpers inherit the caller's
                        // checked admission of synchronous inactive captures.
                        bray_ir::MirAsyncOperation::ResolveInactiveFrame {
                            frame: MirOperand::Move(place),
                            runtime: MirRuntimeReference::new(RuntimeAbiRole::InactiveFrameResolution, runtime_abi),
                        }
                    }
                    bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::TaskCancellation) => {
                        bray_ir::MirAsyncOperation::BroadcastInactiveFrame {
                            frame: MirOperand::Copy(place),
                            runtime: MirRuntimeReference::new(RuntimeAbiRole::InactiveFrameBroadcast, runtime_abi),
                        }
                    }
                    bray_ir::MirGeneratedLifecycleRole::Destroy => {
                        unreachable!("an inactive computation ends in its lifecycle resolution")
                    }
                    bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => {
                        unreachable!("buffer release selects its raw-buffer representation")
                    }
                    bray_ir::MirGeneratedLifecycleRole::ReleaseOwnedStorage => {
                        unreachable!("owned storage release selects its owned indirection representation")
                    }
                    bray_ir::MirGeneratedLifecycleRole::StaticFinalize => {
                        unreachable!("inactive computations have no whole-value finalizer")
                    }
                };

                self.push_lifecycle_operation(builder, block, source, MirOperationKind::Async(operation))?;

                outcome
                    .check(builder, block, source)
                    .map_err(|cause| self.capacity_error(cause))
            }
            LifecycleAction::Members(members) => {
                let children = members.iter().copied().enumerate().map(|(index, ty)| {
                    let index = u32::try_from(index).map_err(|_| SyntheticLoweringError::LayoutOverflow(place.ty()))?;

                    Ok(place.project(MirProjectionKind::TupleField(index), ty))
                });

                self.push_child_lifecycle_operations(builder, block, source, role, children)
            }
            LifecycleAction::Alternatives(variants) => {
                self.push_union_lifecycle_operations(builder, block, source, role, place, &variants)
            }
            LifecycleAction::Nullable(target) => {
                self.push_nullable_lifecycle_operations(builder, block, source, role, place, target)
            }
            LifecycleAction::Array { element, length } => {
                self.push_array_lifecycle(builder, block, source, role, place, element, length)
            }
            LifecycleAction::SlotBuffer(slots) => {
                self.push_slot_buffer_lifecycle(builder, block, source, role, &place, &slots)
            }
            LifecycleAction::Owned { storage, target, borrow, release } => self
                .push_owned_indirection_lifecycle_operations(
                    builder, block, source, role, place, storage, target, borrow, release,
                ),
            LifecycleAction::Hidden => self.push_hidden_end(builder, block, source, |collection| {
                MirOperationKind::Destroy { place, collection }
            }),
            action @ (LifecycleAction::Generator(_)
            | LifecycleAction::RawBuffer(_)
            | LifecycleAction::ReleaseString
            | LifecycleAction::DestroyReport
            | LifecycleAction::Task(_)) => {
                self.push_selected_runtime_lifecycle(builder, block, source, role, &place, action, retirement)
            }
        }
    }

    pub(super) fn push_nullable_lifecycle_operations(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        place: MirPlace,
        target: TypeId,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let kind = builder.block_kind(block);

        let present = builder
            .push_block(source.clone(), kind)
            .map_err(|cause| self.capacity_error(cause))?;

        let absent = builder
            .push_block(source.clone(), kind)
            .map_err(|cause| self.capacity_error(cause))?;

        let merge = builder
            .push_block(source.clone(), kind)
            .map_err(|cause| self.capacity_error(cause))?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(place.clone()),
                predicate: bray_ir::MirPatternPredicate::NullablePresent,
                matched: MirEdge::new(present, []),
                unmatched: MirEdge::new(absent, []),
            },
        );

        let child = place.project(MirProjectionKind::NullableValue, target);

        let present = self.push_child_lifecycle_operations(builder, present, source, role, [Ok(child)])?;

        for branch in [present, absent] {
            builder.set_terminator(branch, source.clone(), MirTerminatorKind::Goto(MirEdge::new(merge, [])));
        }

        Ok(merge)
    }

    pub(super) fn push_union_lifecycle_operations(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        place: MirPlace,
        variants: &[(bray_symbols::UnionVariantSymbolId, std::sync::Arc<[TypeId]>)],
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let kind = builder.block_kind(block);

        let merge = builder
            .push_block(source.clone(), kind)
            .map_err(|cause| self.capacity_error(cause))?;

        let mut current = block;

        for (variant, members) in variants {
            let matched = builder
                .push_block(source.clone(), kind)
                .map_err(|cause| self.capacity_error(cause))?;

            let unmatched = builder
                .push_block(source.clone(), kind)
                .map_err(|cause| self.capacity_error(cause))?;

            builder.set_terminator(
                current,
                source.clone(),
                MirTerminatorKind::PatternBranch {
                    subject: MirOperand::Copy(place.clone()),
                    predicate: bray_ir::MirPatternPredicate::ActiveUnionVariant(*variant),
                    matched: MirEdge::new(matched, []),
                    unmatched: MirEdge::new(unmatched, []),
                },
            );

            let children = members.iter().enumerate().map(|(index, member)| {
                let ty = *member;

                let projection = MirProjectionKind::ActiveUnionPayloadElement {
                    variant: *variant,
                    ordinal: bray_symbols::SymbolOrdinal::new(
                        u32::try_from(index).map_err(|_| SyntheticLoweringError::LayoutOverflow(place.ty()))?,
                    ),
                };

                Ok(place.project(projection, ty))
            });

            let matched = self.push_child_lifecycle_operations(builder, matched, source, role, children)?;

            builder.set_terminator(matched, source.clone(), MirTerminatorKind::Goto(MirEdge::new(merge, [])));

            current = unmatched;
        }

        let unmatched = if kind == MirBlockKind::CleanupBroadcast {
            MirTerminatorKind::Goto(MirEdge::new(merge, []))
        } else {
            MirTerminatorKind::Unreachable
        };

        builder.set_terminator(current, source.clone(), unmatched);

        Ok(merge)
    }

    pub(super) fn push_child_lifecycle_operations(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        children: impl IntoIterator<Item = Result<MirPlace, C::Error>>,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let children = children.into_iter().collect::<Result<Vec<_>, _>>()?;

        if children.is_empty() {
            return Ok(block);
        }

        let outcome = self.cleanup_outcome(builder, block, source)?;
        let mut remaining = outcome.clone();
        let mut retained = Vec::with_capacity(children.len());

        for (index, child) in children.iter().enumerate() {
            retained.push(remaining.clone());

            if index + 1 < children.len() && matches!(role, bray_ir::MirGeneratedLifecycleRole::Destroy) {
                // Each callback adds one still-owned sibling to a shared prefix.
                remaining = self.retain_cleanup_owner(builder, source, child, &remaining)?;
            }
        }

        let mut block = block;

        for (child, retained) in children.into_iter().zip(retained).rev() {
            block = self.push_child_lifecycle_operation(builder, block, source, role, child, &retained, None)?;
        }

        self.finish_cleanup_outcome(builder, block, source, &outcome, &mut None)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "child lifecycle emission retains selected outcome and retirement with the MIR context"
    )]
    pub(super) fn push_child_lifecycle_operation(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        role: bray_ir::MirGeneratedLifecycleRole,
        child: MirPlace,
        outcome: &crate::cleanup_outcome::CleanupOutcome,
        retirement: Option<MirOperationKind>,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let ends_parts = matches!(
            role,
            bray_ir::MirGeneratedLifecycleRole::Destroy | bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer
        );

        if retirement.is_some() && ends_parts {
            return self.push_child_resolution(builder, block, source, child, outcome, retirement);
        }

        let operation = match role {
            bray_ir::MirGeneratedLifecycleRole::Destroy | bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => {
                MirOperationKind::Cleanup {
                    collection: None,
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    place: child,
                }
            }
            bray_ir::MirGeneratedLifecycleRole::Cleanup(phase) => {
                MirOperationKind::Cleanup { collection: None, phase, place: child }
            }
            bray_ir::MirGeneratedLifecycleRole::StaticFinalize
            | bray_ir::MirGeneratedLifecycleRole::ReleaseOwnedStorage => {
                panic!("lifecycle cleanup sequence does not support role {role:?}")
            }
        };

        if let Some(retirement) = retirement {
            self.push_lifecycle_operation(builder, block, source, retirement)?;
        }

        self.push_lifecycle_operation(builder, block, source, operation)?;

        outcome
            .check(builder, block, source)
            .map_err(|cause| self.capacity_error(cause))
    }

    fn push_child_resolution(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        child: MirPlace,
        outcome: &crate::cleanup_outcome::CleanupOutcome,
        retirement: Option<MirOperationKind>,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let action = self
            .context
            .lifecycle_action(child.ty(), bray_bound_tree::LifecyclePhase::Resolve)?;

        let collection = self.collection.replace(outcome.clone());

        let result = self.expand_lifecycle_action(
            builder,
            block,
            source,
            bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution),
            child,
            action,
            retirement,
        );

        self.collection = collection;

        result
    }
}
