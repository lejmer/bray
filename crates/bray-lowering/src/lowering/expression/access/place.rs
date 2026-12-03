use crate::lowering::LoweringError;
use crate::lowering::block::LoweredExpression;
use crate::lowering::lowerer::Lowerer;
use crate::lowering::projection::static_projection_kind;
use bray_bound_tree::{
    BoundExpressionId, StorageAccessId, StorageAccessPurpose, StorageIdentity, StorageIdentityId,
    StorageOperationStatus, StorageProjection,
};
use bray_ir::{MirBlockId, MirOperand, MirOperationKind, MirPlace, MirProjection, MirStoreKind};
use bray_symbols::{BorrowKind, TypeId};
pub(in crate::lowering) enum LoweredPlace {
    Continuing { block: MirBlockId, place: MirPlace },
    Terminated(LoweredExpression),
}
pub(in crate::lowering::expression) enum RootInitialization {
    Continuing { block: MirBlockId, place: MirPlace },
    Terminated(LoweredExpression),
}

impl Lowerer<'_> {
    pub(in crate::lowering) fn storage_decision(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        accepts: impl Fn(StorageAccessPurpose) -> bool,
    ) -> bray_bound_tree::StorageOperationDecision {
        self.find_storage_decision_matching(occurrence, |plan| accepts(plan.purpose()))
            .unwrap_or_else(|| {
                panic!("lowering contract violation: MissingStorageAccess {occurrence:?}")
            })
    }

    pub(in crate::lowering) fn find_storage_decision_reaching(
        &self,
        expression: BoundExpressionId,
        reached_type: TypeId,
        accepts: impl Fn(StorageAccessPurpose) -> bool,
    ) -> Option<bray_bound_tree::StorageOperationDecision> {
        self.find_storage_decision_matching(expression.into(), |plan| {
            accepts(plan.purpose())
                && self
                    .input
                    .storage_plan()
                    .access(plan.access())
                    .is_some_and(|access| access.reached_type() == reached_type)
        })
    }

    pub(in crate::lowering) fn find_storage_decision_matching(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        accepts: impl Fn(bray_bound_tree::StorageAccessPlan) -> bool,
    ) -> Option<bray_bound_tree::StorageOperationDecision> {
        let plan = self
            .input
            .storage_plan()
            .occurrence_plans(occurrence)
            .find(|plan| accepts(*plan))?;

        let decision = self.input.storage_flow().operation(plan).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingStorageAccess {value:?}",
                value = occurrence
            )
        });

        // A planned access can follow a non-returning initializer. Its metadata is
        // needed to lower that initializer before deciding whether the access executes.
        if !matches!(
            decision.status(),
            StorageOperationStatus::Valid | StorageOperationStatus::Unreachable
        ) {
            panic!(
                "lowering contract violation: storage decision {decision:?} for {occurrence:?}, node: {:?}",
                occurrence.expression().and_then(|expression| self
                    .input
                    .unit()
                    .view()
                    .expression(expression))
            );
        }

        Some(decision)
    }

    pub(in crate::lowering) fn lower_access_place(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
    ) -> Result<LoweredPlace, LoweringError> {
        let access = self.input.storage_plan().access(id).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingStorageAccessRecord {value:?}",
                value = id
            )
        });

        if access.is_recovered() {
            panic!(
                "lowering contract violation: RecoveredBoundNode {value:?}",
                value = expression
            );
        }

        let reached_type = access.reached_type();

        let identity = self
            .input
            .storage_plan()
            .root_identity(id)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageIdentity {value:?}",
                    value = id
                )
            });

        let projections = self
            .input
            .storage_plan()
            .resolved_projections(id)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageAccessRecord {value:?}",
                    value = id
                )
            })
            .to_vec();

        let (mut current, root) =
            match self.initialize_access_root(identity, expression, current)? {
                RootInitialization::Continuing { block, place } => (block, place),
                RootInitialization::Terminated(completion) => {
                    return Ok(LoweredPlace::Terminated(completion));
                }
            };

        let mut lowered = Vec::with_capacity(root.projections().len() + projections.len() + 2);

        lowered.extend(root.projections().iter().cloned());

        let mut storage = root.storage();

        let mut source_type = self.append_entry_dereference(
            identity,
            reached_type,
            projections.is_empty(),
            &mut lowered,
        );

        for (index, projection) in projections.iter().copied().enumerate() {
            source_type = self.append_projection_dereferences(source_type, &mut lowered);

            let result_type = self.projection_result_type(identity, &projections[..=index]);

            if projection == StorageProjection::OwnedTarget {
                let mutable = self
                    .input
                    .storage_flow()
                    .operations()
                    .iter()
                    .any(|operation| {
                        operation.access() == id
                            && operation.purpose().projection_borrow_kind() == BorrowKind::Mutable
                    });

                let kind = if mutable && self.guard_bindings.is_empty() {
                    BorrowKind::Mutable
                } else {
                    BorrowKind::Shared
                };

                let call = self
                    .owned_target_call(source_type, kind)
                    .unwrap_or_else(|| {
                        panic!(
                            "lowering contract violation: UnsupportedStorageAccess {value:?}",
                            value = id
                        )
                    });

                let owner = MirPlace::new(storage, lowered, source_type);
                let source = self.expression_source(expression);

                let target =
                    self.project_owned_target(current, &source, &owner, call, result_type)?;

                storage = target.storage();
                lowered = target.projections().to_vec();
                source_type = result_type;
                continue;
            }

            let Some((continuation, kind)) = self.lower_projection(projection, current)? else {
                return Ok(LoweredPlace::Terminated(LoweredExpression::terminated(
                    self.expression_source(expression),
                )));
            };

            current = continuation;
            lowered.push(MirProjection::new(kind, source_type, result_type));
            source_type = result_type;
        }

        source_type = self.append_reached_dereference(source_type, reached_type, &mut lowered);

        Ok(LoweredPlace::Continuing {
            block: current,
            place: MirPlace::new(storage, lowered, source_type),
        })
    }

    pub(in crate::lowering) fn lower_access_place_with(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
        continuation: impl FnOnce(
            &mut Self,
            MirBlockId,
            MirPlace,
        ) -> Result<LoweredExpression, LoweringError>,
    ) -> Result<LoweredExpression, LoweringError> {
        match self.lower_access_place(expression, id, current)? {
            LoweredPlace::Continuing { block, place } => continuation(self, block, place),
            LoweredPlace::Terminated(completion) => Ok(completion),
        }
    }

    pub(in crate::lowering) fn lower_materialized_access_place_with(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
        continuation: impl FnOnce(
            &mut Self,
            MirBlockId,
            MirPlace,
        ) -> Result<LoweredExpression, LoweringError>,
    ) -> Result<LoweredExpression, LoweringError> {
        let temporary = self
            .input
            .storage_plan()
            .root_identity(id)
            .filter(|identity| !self.initialized_temporaries.contains(identity))
            .and_then(|identity| {
                self.input
                    .storage_plan()
                    .identity(identity)
                    .and_then(|model| match model {
                        StorageIdentity::Temporary(owner) | StorageIdentity::Evaluated(owner)
                            if owner == expression => Some(owner),
                        _ => None,
                    })
            });

        let current = if let Some(temporary) = temporary {
            let lowered = self.lower_expression(temporary, current)?;
            let lowered = self.materialize_for_later_evaluation(temporary, lowered)?;

            let Some(current) = lowered.block else {
                return Ok(lowered);
            };

            current
        } else {
            current
        };

        self.lower_access_place_with(expression, id, current, continuation)
    }

    fn initialize_access_root(
        &mut self,
        identity: StorageIdentityId,
        expression: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<RootInitialization, LoweringError> {
        if let Some(place) = self.guard_binding(identity) {
            return Ok(RootInitialization::Continuing {
                block: current,
                place: Self::retained_place(place),
            });
        }

        let model = self
            .input
            .storage_plan()
            .identity(identity)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageIdentityRecord {value:?}",
                    value = identity
                )
            });

        let existing = self.storages.get(&identity).copied().filter(|_| {
            !matches!(model, StorageIdentity::Temporary(_) | StorageIdentity::Evaluated(_))
                || self.initialized_temporaries.contains(&identity)
        });

        if let Some(storage) = existing {
            return Ok(RootInitialization::Continuing {
                block: current,
                place: MirPlace::new(storage, [], self.storage_identity_type(identity)),
            });
        }

        let (owner, custom_index) = match model {
            StorageIdentity::CustomIndexBorrow(owner) => (Some(owner), true),
            StorageIdentity::Temporary(owner) | StorageIdentity::Evaluated(owner) | StorageIdentity::Allocation(owner)
                if owner != expression =>
            {
                (Some(owner), false)
            }
            _ => (None, false),
        };

        let mut current = current;
        let mut initial_value = None;

        if let Some(owner) = owner {
            let lowered = if custom_index {
                self.lower_custom_index_borrow(owner, current)?
            } else {
                self.lower_expression(owner, current)?
            };

            let Some(continuation) = lowered.block else {
                return Ok(RootInitialization::Terminated(lowered));
            };

            let Some(value) = lowered.value else {
                panic!(
                    "lowering contract violation: MissingOperationResult {value:?}",
                    value = owner
                );
            };

            current = continuation;
            initial_value = Some((owner, value));
        }

        self.initialize_access_storage(identity, current, initial_value)
    }

    fn initialize_access_storage(
        &mut self,
        identity: StorageIdentityId,
        current: MirBlockId,
        initial_value: Option<(BoundExpressionId, MirOperand)>,
    ) -> Result<RootInitialization, LoweringError> {
        let root_type = self.storage_identity_type(identity);

        let origin = initial_value.as_ref().map_or_else(
            || bray_bound_tree::BoundNodeOrigin::source(self.input.unit().key().source()),
            |(owner, _)| {
                self.input
                    .unit()
                    .view()
                    .expression(*owner)
                    .map(|expression| expression.origin())
                    .unwrap_or_else(|| {
                        bray_bound_tree::BoundNodeOrigin::source(self.input.unit().key().source())
                    })
            },
        );

        let place = self.place_for_identity(identity, root_type, origin)?;

        if let Some((owner, value)) = initial_value {
            if !value.reads_from(&place) {
                self.push_operation(
                    current,
                    self.expression_source(owner),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: place.clone(),
                        value,
                    },
                    None,
                )?;
            }

            self.initialized_temporaries.insert(identity);
        }

        Ok(RootInitialization::Continuing {
            block: current,
            place,
        })
    }

    pub(in crate::lowering) fn place_for_access(
        &mut self,
        id: StorageAccessId,
        project_borrowed_root: bool,
    ) -> Result<MirPlace, LoweringError> {
        let access = self.input.storage_plan().access(id).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingStorageAccessRecord {value:?}",
                value = id
            )
        });

        if access.is_recovered() {
            panic!(
                "lowering contract violation: UnsupportedStorageAccess {value:?}",
                value = id
            );
        }

        let reached_type = access.reached_type();
        let source = access.source();

        let identity = self
            .input
            .storage_plan()
            .root_identity(id)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageIdentity {value:?}",
                    value = id
                )
            });

        let projections = self
            .input
            .storage_plan()
            .resolved_projections(id)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageAccessRecord {value:?}",
                    value = id
                )
            });

        let root_type = self.storage_identity_type(identity);

        let root = self.place_for_identity(
            identity,
            root_type,
            bray_bound_tree::BoundNodeOrigin::source(source),
        )?;

        let mut lowered = Vec::with_capacity(
            root.projections().len() + projections.len() + usize::from(project_borrowed_root) + 1,
        );

        lowered.extend(root.projections().iter().cloned());

        let mut source_type = if project_borrowed_root {
            self.append_entry_dereference(
                identity,
                reached_type,
                projections.is_empty(),
                &mut lowered,
            )
        } else {
            root_type
        };

        for (index, projection) in projections.iter().copied().enumerate() {
            source_type = self.append_projection_dereferences(source_type, &mut lowered);

            let Some(kind) = static_projection_kind(projection) else {
                panic!(
                    "lowering contract violation: UnsupportedStorageAccess {value:?}",
                    value = id
                );
            };

            let result_type = self.projection_result_type(identity, &projections[..=index]);

            lowered.push(MirProjection::new(kind, source_type, result_type));
            source_type = result_type;
        }

        if project_borrowed_root {
            source_type = self.append_reached_dereference(source_type, reached_type, &mut lowered);
        }

        Ok(MirPlace::new(root.storage(), lowered, source_type))
    }

    pub(in crate::lowering) fn storage_identity_type(&self, identity: StorageIdentityId) -> TypeId {
        self.input
            .storage_plan()
            .storage_type(identity)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingStorageIdentityRecord {value:?}",
                    value = identity
                )
            })
    }
}
