use bray_bound_tree::{
    BorrowCapabilityOrigin, BoundExpressionId, PlannedBorrowCapability, StorageAccess, StorageAccessId,
    StorageAccessPurpose, StorageAccessRoot, StorageIdentity,
};
use bray_symbols::TypeId;

use super::super::plan::{PlanError, Planner, missing_node};
use crate::CheckerRequestContext;

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn borrowed_value_access(
        &mut self,
        expression: BoundExpressionId,
        access: StorageAccessId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let record = self.builder().access(access).unwrap_or_else(|| {
            panic!(
                "borrowed_value_access requires planned storage access, expression: {expression:?}, access: {access:?}"
            )
        });

        let StorageAccessRoot::Storage(identity) = record.root() else {
            return Ok(access);
        };

        let reached_type = record.reached_type();

        let Some(source) = self.borrowed_values.get(&identity).copied() else {
            return Ok(access);
        };

        let source = self.borrowed_value_access(expression, source)?;

        let source = self
            .builder()
            .access(source).unwrap_or_else(|| panic!("borrowed_value_access requires planned storage access, expression: {expression:?}, access: {access:?}, source: {source:?}"));

        let Some(capability) = source.root().borrow_capability() else {
            return Ok(access);
        };

        // The binding stores the converted borrow value independently of its initializer's representation.
        self.push_expression_access(
            expression,
            StorageAccessRoot::BorrowedStorage { capability, storage: identity },
            [],
            bray_bound_tree::ExpressionTypeResult::new(reached_type, self.expression_type(expression).status()),
        )
    }

    pub(super) fn direct_access(
        &mut self,
        expression: BoundExpressionId,
        storage: bray_bound_tree::StorageIdentityId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let root = match self.builder().identity(storage) {
            Some(StorageIdentity::Error(_)) => StorageAccessRoot::Recovery(storage),
            Some(_) => StorageAccessRoot::Storage(storage),
            None => panic!(
                "Storage-planning inputs or constructed records violate the requested unit contract. in direct_access"
            ),
        };

        self.push_expression_access(expression, root, [], self.expression_type(expression))
    }

    pub(super) fn copy_access(
        &mut self,
        expression: BoundExpressionId,
        access: StorageAccessId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let access = self.builder().access(access).unwrap_or_else(|| {
            panic!("copy_access requires planned storage access, expression: {expression:?}, access: {access:?}")
        });

        let root = access.root();
        let projections = access.projections().to_vec();

        self.push_expression_access(expression, root, projections, self.expression_type(expression))
    }

    pub(super) fn access_with_reached_type(
        &mut self,
        expression: BoundExpressionId,
        access: StorageAccessId,
        reached_type: TypeId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let access = self
            .builder()
            .access(access).unwrap_or_else(|| panic!("access_with_reached_type requires planned storage access, expression: {expression:?}, access: {access:?}, reached_type: {reached_type:?}"));

        let root = access.root();
        let projections = access.projections().to_vec();
        let expression_type = self.expression_type(expression);

        self.push_expression_access(
            expression,
            root,
            projections,
            bray_bound_tree::ExpressionTypeResult::new(reached_type, expression_type.status()),
        )
    }

    pub(in crate::storage) fn borrow_access(
        &mut self,
        occurrence: impl Into<bray_bound_tree::BoundExecutionSite>,
        access: StorageAccessId,
        kind: bray_symbols::BorrowKind,
        result: TypeId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let occurrence = occurrence.into();

        let expression = occurrence.expression().expect("borrow creation has its source owner");

        let capability = self.plan_borrow(occurrence, access, kind)?;

        self.push_expression_access(
            expression,
            StorageAccessRoot::Borrow(capability),
            [],
            bray_bound_tree::ExpressionTypeResult::new(result, self.expression_type(expression).status()),
        )
    }

    /// Returns the access that a borrow of an expression takes. A borrow that the expression has just made is only a
    /// value, so it needs a slot before something can borrow it.
    pub(super) fn borrowable_access(
        &mut self,
        expression: BoundExpressionId,
        access: StorageAccessId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        // An access that goes on through the borrow reaches a place, which has storage already.
        let is_value = self.builder().access(access).is_some_and(|access| {
            matches!(access.root(), StorageAccessRoot::Borrow(_)) && access.projections().is_empty()
        });

        if !is_value || !self.has_fresh_borrow(expression, access) {
            return Ok(access);
        }

        self.plan_value_slot(expression, access, Some(StorageAccessPurpose::ValueTransfer))?;

        self.builder()
            .value_slot(expression)
            .map_or(Ok(access), |slot| self.direct_access(expression, slot))
    }

    pub(super) fn plan_borrow(
        &mut self,
        occurrence: impl Into<bray_bound_tree::BoundExecutionSite>,
        access: StorageAccessId,
        kind: bray_symbols::BorrowKind,
    ) -> Result<bray_bound_tree::BorrowCapabilityId, PlanError<C::UpstreamError>> {
        let occurrence = occurrence.into();

        let expression = occurrence.expression().expect("borrow creation has its source owner");

        let borrowed = self.builder().access(access).unwrap_or_else(|| {
            panic!("borrow_access requires planned storage access, expression: {expression:?}, access: {access:?}")
        });

        let parent = borrowed.root().borrow_capability();

        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let capability = PlannedBorrowCapability::new(
            BorrowCapabilityOrigin::Operation(occurrence),
            kind,
            access,
            parent,
            node.origin().source_anchor(),
            borrowed.is_recovered() || node.is_recovered(),
        );

        let capability = self.builder_mut().push_borrow_capability(capability).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in borrow_access: {error:?}")
        });

        Ok(capability)
    }

    pub(super) fn conservative_subject_access(
        &mut self,
        expression: BoundExpressionId,
        subject: StorageAccessId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let subject = self
            .builder()
            .access(subject).unwrap_or_else(|| panic!("conservative_subject_access requires planned storage access, expression: {expression:?}, subject: {subject:?}"));

        let root = subject.root();
        let projections = subject.projections().to_vec();

        let node = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let result = self.expression_type(expression);

        let access = StorageAccess::new(root, projections, result.ty(), node.origin().source_anchor(), true);

        Ok(self.builder_mut().push_access(access).unwrap_or_else(|error| {
            panic!("conservative_subject_access must satisfy its checked construction contract: {error:?}")
        }))
    }

    /// Plan the produced value separately from a name or member's source access.
    pub(super) fn plan_value_slot(
        &mut self,
        expression: BoundExpressionId,
        source: StorageAccessId,
        purpose: Option<StorageAccessPurpose>,
    ) -> Result<(), PlanError<C::UpstreamError>> {
        if self.builder().value_slot(expression).is_some()
            || self.request.view().is_compile_time_qualifier(expression, Some(self.selections))
        {
            return Ok(());
        }

        let bound = self
            .request
            .view()
            .expression(expression)
            .expect("planned value expression belongs to its unit");

        let result = self.expression_type(expression);

        if bound.is_recovered()
            || result.is_recovered()
            || matches!(bound, bray_bound_tree::BoundExpression::ControlTransfer(_))
            || crate::representation::type_representation(self.request, result.ty())
                == Some(bray_compiler_known::RepresentationRole::Never)
        {
            return Ok(());
        }

        let access = self
            .builder()
            .access(source)
            .expect("planned source access belongs to its unit");

        let existing = match access.root() {
            StorageAccessRoot::Storage(identity)
                if access.projections().is_empty()
                    && matches!(self.builder().identity(identity),
                    Some(StorageIdentity::Temporary(owner)
                        | StorageIdentity::Result(bray_bound_tree::AnyBoundNodeId::Expression(owner)))
                        if *owner == expression) =>
            {
                Some(identity)
            }
            _ => None,
        };

        let identity = if let Some(identity) = existing {
            identity
        } else {
            if !matches!(
                purpose,
                Some(StorageAccessPurpose::Copy | StorageAccessPurpose::Move | StorageAccessPurpose::ValueTransfer)
            ) {
                return Ok(());
            }

            let identity = self
                .builder_mut()
                .push_identity(StorageIdentity::Evaluated(expression))
                .expect("materialized value identity belongs to its expression unit");

            self.builder_mut()
                .set_identity_type(identity, result.ty())
                .expect("materialized value retains its checked type");

            self.direct_access(expression, identity)?;

            identity
        };

        self.builder_mut()
            .set_value_slot(expression, identity)
            .expect("one checked expression has one materialized value slot");

        Ok(())
    }
}
