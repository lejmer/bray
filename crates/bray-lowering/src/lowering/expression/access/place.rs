use crate::lowering::LoweringError;
use crate::lowering::block::LoweredExpression;
use crate::lowering::lowerer::Lowerer;
use crate::lowering::projection::static_projection_kind;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, StorageAccessId, StorageAccessPlan,
    StorageAccessPurpose, StorageIdentity, StorageIdentityId, StorageProjection,
};
use bray_ir::{MirBlockId, MirOperand, MirOperationKind, MirPlace, MirProjection, MirStoreKind};
use bray_symbols::{BorrowKind, TypeData, TypeId};
pub(in crate::lowering) enum LoweredPlace {
    Continuing {
        block: MirBlockId,
        place: MirPlace,
    },
    Terminated(LoweredExpression),
}
pub(in crate::lowering::expression) enum RootInitialization {
    Continuing {
        block: MirBlockId,
        place: MirPlace,
    },
    Terminated(LoweredExpression),
}

impl Lowerer<'_> {
    pub(in crate::lowering) fn storage_access_plan(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        accepts: impl Fn(StorageAccessPurpose) -> bool,
    ) -> StorageAccessPlan {
        self.find_storage_plan_matching(occurrence, |plan| accepts(plan.purpose()))
            .unwrap_or_else(|| panic!("lowering contract violation: MissingStorageAccess {occurrence:?}"))
    }

    pub(in crate::lowering) fn find_storage_plan_reaching(
        &self,
        expression: BoundExpressionId,
        reached_type: TypeId,
        accepts: impl Fn(StorageAccessPurpose) -> bool,
    ) -> Option<StorageAccessPlan> {
        self.find_storage_plan_matching(expression.into(), |plan| {
            accepts(plan.purpose())
                && self
                    .input
                    .storage_plan()
                    .access(plan.access())
                    .is_some_and(|access| access.reached_type() == reached_type)
        })
    }

    pub(in crate::lowering) fn find_storage_plan_matching(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        accepts: impl Fn(StorageAccessPlan) -> bool,
    ) -> Option<StorageAccessPlan> {
        self.input
            .storage_plan()
            .occurrence_plans(occurrence)
            .find(|plan| accepts(*plan))
    }

    /// Returns the expression that applies a projection of an access, `outer` projections inside the whole access. An
    /// error about the projection then names exactly what applies it, such as `p.*` in `p.*.f`.
    fn projection_expression(&self, mut expression: BoundExpressionId, outer: usize) -> BoundExpressionId {
        for _ in 0..outer {
            expression = match self.input.unit().view().expression(expression) {
                Some(BoundExpression::MemberAccess(member)) => member.receiver(),
                Some(BoundExpression::Structured(index))
                    if matches!(
                        index.kind(),
                        BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                    ) =>
                {
                    index.operands()[0]
                }
                _ => break,
            };
        }

        expression
    }

    pub(in crate::lowering) fn lower_access_place(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
    ) -> Result<LoweredPlace, LoweringError> {
        let access =
            self.input.storage_plan().access(id).unwrap_or_else(|| {
                panic!("lowering contract violation: MissingStorageAccessRecord {value:?}", value = id)
            });

        if access.is_recovered() {
            panic!("lowering contract violation: RecoveredBoundNode {value:?}", value = expression);
        }

        let reached_type = access.reached_type();

        let identity = self
            .input
            .storage_plan()
            .root_identity(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingStorageIdentity {value:?}", value = id));

        let projections = self
            .input
            .storage_plan()
            .resolved_projections(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingStorageAccessRecord {value:?}", value = id))
            .to_vec();

        let (mut current, root) = match self.initialize_access_root(identity, expression, current)? {
            RootInitialization::Continuing { block, place } => (block, place),
            RootInitialization::Terminated(completion) => {
                return Ok(LoweredPlace::Terminated(completion));
            }
        };

        let mut lowered = Vec::with_capacity(root.projections().len() + projections.len() + 2);

        lowered.extend(root.projections().iter().cloned());

        let mut storage = root.storage();

        let mut source_type =
            self.append_entry_dereference(identity, reached_type, projections.is_empty(), &mut lowered);

        for (index, projection) in projections.iter().copied().enumerate() {
            source_type = self.append_projection_dereferences(source_type, &mut lowered);

            let result_type = self.projection_result_type(identity, &projections[..=index]);

            if projection == StorageProjection::OwnedTarget {
                let plan = self.input.storage_plan();

                let mutable = plan.access_plans().iter().any(|access| {
                    access.access() == id
                        && plan.effective_purpose(*access).projection_borrow_kind() == BorrowKind::Mutable
                });

                let kind = if mutable && self.guard_bindings.is_empty() {
                    BorrowKind::Mutable
                } else {
                    BorrowKind::Shared
                };

                let call = self.owned_target_call(source_type, kind).unwrap_or_else(|| {
                    panic!("lowering contract violation: UnsupportedStorageAccess {value:?}", value = id)
                });

                let owner = MirPlace::new(storage, lowered, source_type);
                let source = self.expression_source(expression);

                let target = self.project_owned_target(current, &source, &owner, call, result_type)?;

                storage = target.storage();
                lowered = target.projections().to_vec();
                source_type = result_type;
                continue;
            }

            if matches!(
                projection,
                StorageProjection::AddressTarget
                    | StorageProjection::AddressElement(_)
                    | StorageProjection::AddressRange { .. }
            ) {
                let pointer = MirPlace::new(storage, lowered, source_type);

                let source =
                    self.expression_source(self.projection_expression(expression, projections.len() - 1 - index));

                let Some((continuation, target)) =
                    self.lower_raw_projection(current, &source, projection, pointer, id, result_type)?
                else {
                    return Ok(LoweredPlace::Terminated(LoweredExpression::terminated(
                        self.expression_source(expression),
                    )));
                };

                current = continuation;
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

            let sequence = MirPlace::new(storage, lowered, source_type);

            current = self.lower_bounds_checks(
                self.projection_expression(expression, projections.len() - 1 - index),
                continuation,
                &sequence,
                &kind,
            )?;

            lowered = sequence.projections().to_vec();
            lowered.push(MirProjection::new(kind, source_type, result_type));
            source_type = result_type;
        }

        source_type = self.append_reached_dereference(source_type, reached_type, &mut lowered);

        Ok(LoweredPlace::Continuing {
            block: current,
            place: MirPlace::new(storage, lowered, source_type).with_access(Some(id)),
        })
    }

    pub(in crate::lowering) fn lower_access_place_with(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
        continuation: impl FnOnce(&mut Self, MirBlockId, MirPlace) -> Result<LoweredExpression, LoweringError>,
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
        continuation: impl FnOnce(&mut Self, MirBlockId, MirPlace) -> Result<LoweredExpression, LoweringError>,
    ) -> Result<LoweredExpression, LoweringError> {
        match self.lower_materialized_access_place(expression, id, current)? {
            LoweredPlace::Continuing { block, place } => continuation(self, block, place),
            LoweredPlace::Terminated(completion) => Ok(completion),
        }
    }

    /// Lowers the place that an expression reaches. When the place starts at the value of the expression itself, such as
    /// behind a borrow that a call returns, this evaluates the expression first.
    pub(in crate::lowering) fn lower_materialized_access_place(
        &mut self,
        expression: BoundExpressionId,
        id: StorageAccessId,
        current: MirBlockId,
    ) -> Result<LoweredPlace, LoweringError> {
        let plan = self.input.storage_plan();

        let starts_at_value = plan
            .root_identity(id)
            .filter(|identity| !self.initialized_temporaries.contains(identity))
            .and_then(|identity| plan.identity(identity))
            .is_some_and(|model| {
                matches!(
                    model,
                    StorageIdentity::Temporary(owner) | StorageIdentity::Evaluated(owner) if owner == expression
                )
            });

        let current = if starts_at_value {
            let lowered = self.lower_expression(expression, current)?;
            let lowered = self.materialize_for_later_evaluation(expression, lowered)?;

            let Some(current) = lowered.block else {
                return Ok(LoweredPlace::Terminated(lowered));
            };

            current
        } else {
            current
        };

        self.lower_access_place(expression, id, current)
    }

    fn initialize_access_root(
        &mut self,
        identity: StorageIdentityId,
        expression: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<RootInitialization, LoweringError> {
        if let Some(place) = self.guard_binding(identity) {
            return Ok(RootInitialization::Continuing { block: current, place: Self::retained_place(place) });
        }

        let model = self.input.storage_plan().identity(identity).unwrap_or_else(|| {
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
            StorageIdentity::Temporary(owner)
            | StorageIdentity::Evaluated(owner)
            | StorageIdentity::Allocation(owner)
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
                panic!("lowering contract violation: MissingOperationResult {value:?}", value = owner);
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
                    .unwrap_or_else(|| bray_bound_tree::BoundNodeOrigin::source(self.input.unit().key().source()))
            },
        );

        let place = self.place_for_identity(identity, root_type, origin)?;

        if let Some((owner, value)) = initial_value {
            if !value.reads_from(&place) {
                self.builder.push_operation(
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

        Ok(RootInitialization::Continuing { block: current, place })
    }

    pub(in crate::lowering) fn place_for_access(
        &mut self,
        id: StorageAccessId,
        project_borrowed_root: bool,
    ) -> Result<MirPlace, LoweringError> {
        let access =
            self.input.storage_plan().access(id).unwrap_or_else(|| {
                panic!("lowering contract violation: MissingStorageAccessRecord {value:?}", value = id)
            });

        if access.is_recovered() {
            panic!("lowering contract violation: UnsupportedStorageAccess {value:?}", value = id);
        }

        let reached_type = access.reached_type();
        let source = access.source();

        let identity = self
            .input
            .storage_plan()
            .root_identity(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingStorageIdentity {value:?}", value = id));

        let projections =
            self.input.storage_plan().resolved_projections(id).unwrap_or_else(|| {
                panic!("lowering contract violation: MissingStorageAccessRecord {value:?}", value = id)
            });

        let root_type = self.storage_identity_type(identity);

        let root = self.place_for_identity(identity, root_type, bray_bound_tree::BoundNodeOrigin::source(source))?;

        let mut lowered =
            Vec::with_capacity(root.projections().len() + projections.len() + usize::from(project_borrowed_root) + 1);

        lowered.extend(root.projections().iter().cloned());

        let mut source_type = if project_borrowed_root {
            self.append_entry_dereference(identity, reached_type, projections.is_empty(), &mut lowered)
        } else {
            root_type
        };

        for (index, projection) in projections.iter().copied().enumerate() {
            source_type = self.append_projection_dereferences(source_type, &mut lowered);

            let Some(kind) = static_projection_kind(projection) else {
                panic!("lowering contract violation: UnsupportedStorageAccess {value:?}", value = id);
            };

            let result_type = self.projection_result_type(identity, &projections[..=index]);

            lowered.push(MirProjection::new(kind, source_type, result_type));
            source_type = result_type;
        }

        if project_borrowed_root {
            source_type = self.append_reached_dereference(source_type, reached_type, &mut lowered);
        }

        Ok(MirPlace::new(root.storage(), lowered, source_type).with_access(Some(id)))
    }

    pub(in crate::lowering) fn storage_identity_type(&self, identity: StorageIdentityId) -> TypeId {
        let plan = self.input.storage_plan();

        let ty = plan.storage_type(identity).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingStorageIdentityRecord {value:?}",
                value = identity
            )
        });

        // A guard reaches the matched part through a borrow of its own.
        if self.guard_binding(identity).is_some()
            || !matches!(plan.identity(identity), Some(StorageIdentity::Alternative { .. }))
        {
            return ty;
        }

        // Only running code knows which alternative matched, so the binding stores a borrow of the matched part.
        let is_changed = plan.access_plans().iter().any(|access| {
            plan.root_identity(access.access()) == Some(identity)
                && plan.effective_purpose(*access).projection_borrow_kind() == BorrowKind::Mutable
        });

        let kind = if is_changed {
            BorrowKind::Mutable
        } else {
            BorrowKind::Shared
        };

        self.input
            .semantic_values()
            .intern_type(TypeData::Borrow { kind, target: ty })
            .unwrap_or_else(|error| panic!("the borrow of a matched part must be a valid type: {error:?}"))
    }
}
