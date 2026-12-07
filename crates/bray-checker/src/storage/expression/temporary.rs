use bray_bound_tree::{
    BorrowCapabilityOrigin, BoundExpressionId, PlannedBorrowCapability, StorageAccess, StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageBindingTarget, StorageIdentity, StorageProjection,
};
use bray_symbols::{
    TypeData, TypeId,
};

use super::super::plan::{PlanError, Planner, missing_node};
use crate::CheckerRequestContext;

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn temporary_access(
        &mut self,
        expression: BoundExpressionId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        if let Some(storage) = self.builder().value_slot(expression) {
            return self.direct_access(expression, storage);
        }

        let ty = self.expression_type(expression).ty();

        let storage = self
            .builder_mut()
            .push_identity(StorageIdentity::Temporary(expression))
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in temporary_access: {error:?}")
            });

        self.builder_mut().set_identity_type(storage, ty).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in temporary_access: {error:?}")
        });

        self.direct_access(expression, storage)
    }

    pub(super) fn custom_index_access(
        &mut self,
        expression: BoundExpressionId,
        receiver_access: StorageAccessId,
        kind: bray_symbols::BorrowKind,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let result = self.expression_type(expression);

        let receiver = self
            .builder()
            .access(receiver_access).unwrap_or_else(|| panic!("custom_index_access requires planned storage access, expression: {expression:?}, receiver_access: {receiver_access:?}"));

        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let capability = PlannedBorrowCapability::new(
            BorrowCapabilityOrigin::Operation((expression).into()),
            kind,
            receiver_access,
            receiver.root().borrow_capability(),
            node.origin().source_anchor(),
            receiver.is_recovered() || node.is_recovered(),
        );

        let capability = self.builder_mut().push_borrow_capability(capability).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in custom_index_access: {error:?}")
        });

        let borrow_type = self
            .request
            .semantic_values()
            .intern_type(bray_symbols::TypeData::Borrow {
                kind,
                target: result.ty(),
            }).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in custom_index_access: {error:?}"));

        self.retain_borrow_value(
            expression,
            capability,
            StorageIdentity::CustomIndexBorrow(expression),
            borrow_type,
            result,
        )
    }

    pub(super) fn retain_borrow_value(
        &mut self,
        expression: BoundExpressionId,
        capability: bray_bound_tree::BorrowCapabilityId,
        identity: StorageIdentity,
        stored_type: TypeId,
        reached_type: bray_bound_tree::ExpressionTypeResult,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let is_index = matches!(identity, StorageIdentity::CustomIndexBorrow(_));

        let storage = self.builder_mut().push_identity(identity).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in retain_borrow_value: {error:?}")
        });

        self.builder_mut()
            .set_identity_type(storage, stored_type)
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in retain_borrow_value: {error:?}")
            });

        if is_index {
            self.builder_mut()
                .bind(
                    StorageBindingTarget::InvocationResult(expression.into()),
                    bray_bound_tree::StorageBinding::Identity(storage),
                )
                .expect("custom indexing retains its returned borrow separately from reached data");

            let node = self
                .request
                .view()
                .expression(expression)
                .expect("returned index borrow belongs to its expression");

            let access = StorageAccess::new(
                StorageAccessRoot::Storage(storage),
                [],
                stored_type,
                node.origin().source_anchor(),
                node.is_recovered(),
            );

            self.builder_mut()
                .push_access(access)
                .expect("returned index borrow has a complete result-slot access");
        }

        self.push_expression_access(
            expression,
            StorageAccessRoot::BorrowedStorage { capability, storage },
            [],
            reached_type,
        )
    }

    pub(super) fn protocol_access(
        &mut self,
        expression: BoundExpressionId,
        identity: StorageIdentity,
        ty: bray_symbols::TypeId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let source = node.origin().source_anchor();
        let is_recovered = node.is_recovered();

        let occurrence = match identity {
            StorageIdentity::InvocationResult(occurrence) => Some(occurrence),
            StorageIdentity::ScopedCapability { expression, fallible_entry: false, .. } => {
                Some(bray_bound_tree::BoundExecutionSite::ScopedEnter(expression))
            }
            StorageIdentity::ScopedCapability { fallible_entry: true, .. } => None,
            _ => unreachable!("protocol storage belongs to an implicit invocation"),
        };

        let storage = if let Some(occurrence) = occurrence {
            self.bind_identity(StorageBindingTarget::InvocationResult(occurrence), identity, Some(ty))?
                .expect("selected invocation result is planned once")
        } else {
            let storage = self
                .builder_mut()
                .push_identity(identity)
                .expect("scoped capability retains its own storage identity");

            self.builder_mut()
                .set_identity_type(storage, ty)
                .expect("scoped capability stores its selected output type");

            storage
        };

        let access = StorageAccess::new(StorageAccessRoot::Storage(storage), [], ty, source, is_recovered);

        Ok(self.builder_mut().push_access(access).unwrap_or_else(|error| {
            panic!("protocol_access must satisfy its checked construction contract: {error:?}")
        }))
    }

    pub(super) fn recovery_access(
        &mut self,
        expression: BoundExpressionId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let source = node.origin().source_anchor();
        let result = self.expression_type(expression);

        let storage = self
            .builder_mut()
            .push_identity(StorageIdentity::Error(source))
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in recovery_access: {error:?}")
            });

        Ok(self
            .builder_mut()
            .push_access(StorageAccess::new(
                StorageAccessRoot::Recovery(storage),
                [],
                result.ty(),
                source,
                true,
            ))
            .unwrap_or_else(|error| {
                panic!("recovery_access must satisfy its checked construction contract: {error:?}")
            }))
    }

    pub(super) fn result_access(
        &mut self,
        expression: BoundExpressionId,
        value: Option<BoundExpressionId>,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let source = match value {
            Some(value) => self.expression_type(value),
            None => self.expression_type(expression),
        };

        let result = bray_bound_tree::ExpressionTypeResult::new(
            self.types.callable_result_type().unwrap_or_else(|| source.ty()),
            source.status(),
        );

        self.push_expression_access(expression, StorageAccessRoot::Storage(self.result_storage), [], result)
    }

    pub(super) fn push_expression_access(
        &mut self,
        expression: BoundExpressionId,
        root: StorageAccessRoot,
        projections: impl IntoIterator<Item = StorageProjection>,
        result: bray_bound_tree::ExpressionTypeResult,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let builder = self.builder();

        let recovered_borrow = root
            .borrow_capability()
            .and_then(|capability| builder.borrow_capability(capability))
            .is_some_and(|capability| capability.is_recovered());

        let access = StorageAccess::new(
            root,
            projections,
            result.ty(),
            node.origin().source_anchor(),
            node.is_recovered() || result.is_recovered() || recovered_borrow,
        );

        Ok(self.builder_mut().push_access(access).unwrap_or_else(|error| {
            panic!("push_expression_access must satisfy its checked construction contract: {error:?}")
        }))
    }
}


impl<C: CheckerRequestContext + ?Sized> Planner<'_, C> {
    pub(in crate::storage) fn record_purpose(
        &mut self,
        expression: BoundExpressionId,
        purpose: Option<StorageAccessPurpose>,
        access: StorageAccessId,
    ) -> Result<(), PlanError<C::UpstreamError>> {
        let Some(purpose) = purpose else {
            return Ok(());
        };

        let purpose = self.materialization_purpose(expression, purpose, access)?;

        self.builder_mut()
            .plan_access(expression.into(), expression, purpose, access)
            .unwrap_or_else(|error| panic!("record_purpose must satisfy its checked construction contract: {error:?}"));

        self.plan_value_slot(expression, access, Some(purpose))?;

        Ok(())
    }

    pub(super) fn has_fresh_borrow(&self, expression: BoundExpressionId, access: StorageAccessId) -> bool {
        self.builder()
            .access(access)
            .expect("planned borrow has an access")
            .root()
            .borrow_capability()
            .and_then(|id| self.builder().borrow_capability(id))
            .is_some_and(|borrow| borrow.occurrence() == Some(expression.into()))
    }

    pub(in crate::storage) fn materialization_purpose(
        &self,
        expression: BoundExpressionId,
        purpose: StorageAccessPurpose,
        access: StorageAccessId,
    ) -> Result<StorageAccessPurpose, PlanError<C::UpstreamError>> {
        if purpose != StorageAccessPurpose::ValueTransfer {
            return Ok(purpose);
        }

        let builder = self.builder();

        let record = builder
            .access(access).unwrap_or_else(|| panic!("materialization_purpose requires planned storage access, expression: {expression:?}, access: {access:?}"));

        let fresh = self.has_fresh_borrow(expression, access)
            || matches!(
                self.request.view().expression(expression),
                Some(bray_bound_tree::BoundExpression::Call(_))
            );

        if !fresh {
            return Ok(purpose);
        }

        let ty = self.request.semantic_values().type_data(record.reached_type());

        Ok(if matches!(ty, TypeData::Borrow { .. }) {
            StorageAccessPurpose::Read
        } else {
            purpose
        })
    }
}
