use bray_bound_tree::{
    BoundExpressionId, BoundMemberSelector, BoundReferenceTarget, SelectedOperation, SemanticSelection,
    StorageAccessId, StorageBinding, StorageBindingTarget, StorageIdentity, StorageProjection,
};
use bray_symbols::{AnyLocalSymbolId, AnySymbolId, MemberLookupResult, NamedTypeSymbolId, SymbolOrdinal, TypeData};

use super::super::plan::{PlanError, Planner, missing_node};
use crate::CheckerRequestContext;

pub(super) enum MemberStorage {
    Projection(StorageProjection),
    /// The target of a borrow, which the plan names by the path of the borrow itself.
    BorrowTarget,
    Value,
    Recovered,
}

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::storage) fn reference_access(
        &mut self,
        expression: BoundExpressionId,
        target: BoundReferenceTarget,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let binding = match target {
            BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(id)) => {
                self.builder().binding(StorageBindingTarget::Local(id))
            }
            BoundReferenceTarget::Local(AnyLocalSymbolId::AnonymousCallableParameter(id)) => {
                self.builder().binding(StorageBindingTarget::AnonymousParameter(id))
            }
            BoundReferenceTarget::Local(AnyLocalSymbolId::PostconditionResult(id)) => {
                self.builder().binding(StorageBindingTarget::PostconditionResult(id))
            }
            BoundReferenceTarget::Entry(input) => self.builder().binding(StorageBindingTarget::Entry(input)),
            BoundReferenceTarget::Surface(AnySymbolId::CallableParameter(id)) => {
                self.builder().binding(StorageBindingTarget::Parameter(id))
            }
            BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(id)) => {
                self.builder().binding(StorageBindingTarget::Receiver(id))
            }
            BoundReferenceTarget::Surface(AnySymbolId::Static(_)) => {
                return self.temporary_access(expression);
            }
            BoundReferenceTarget::Surface(AnySymbolId::PredicateParameter(id)) => {
                self.builder().binding(StorageBindingTarget::PredicateParameter(id))
            }
            BoundReferenceTarget::Surface(AnySymbolId::StructField(field)) => {
                return self.receiver_field_access(expression, StorageProjection::ProductField(field));
            }
            BoundReferenceTarget::Surface(AnySymbolId::UnionPayloadField(field)) => {
                let Some(field) = self.request.union_payload_field(field)? else {
                    panic!(
                        "Storage-planning inputs or constructed records violate the requested unit contract. in reference_access"
                    );
                };

                return self.receiver_field_access(
                    expression,
                    StorageProjection::ActiveUnionPayloadField { variant: field.variant(), field: field.id() },
                );
            }
            BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(_) | AnyLocalSymbolId::AnonymousCallable(_))
            | BoundReferenceTarget::Surface(_) => None,
        };

        match binding {
            Some(StorageBinding::Identity(storage)) => self.direct_access(expression, storage),
            Some(StorageBinding::Access(access)) => self.copy_access(expression, access),
            None => self.temporary_access(expression),
        }
    }

    pub(super) fn static_access(
        &mut self,
        expression: BoundExpressionId,
        selection: &bray_symbols::StaticReferenceSelection,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let ty = self.expression_type(expression).ty();

        let identity = self
            .builder_mut()
            .push_identity(StorageIdentity::Static(selection.clone().into()))
            .expect("checked static selection belongs to this plan");

        self.builder_mut()
            .set_identity_type(identity, ty)
            .expect("checked static selection retains its storage type");

        self.direct_access(expression, identity)
    }

    fn receiver_field_access(
        &mut self,
        expression: BoundExpressionId,
        projection: StorageProjection,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let Some(receiver) = self.receiver_parameter() else {
            return self.recovery_access(expression);
        };

        let receiver = match self.builder().binding(StorageBindingTarget::Receiver(receiver)) {
            Some(StorageBinding::Identity(storage)) => self.direct_access(expression, storage)?,
            Some(StorageBinding::Access(access)) => self.copy_access(expression, access)?,
            None => return self.recovery_access(expression),
        };

        self.project_access(expression, receiver, projection, self.expression_type(expression))
    }

    pub(super) fn member_projection(
        &self,
        expression: BoundExpressionId,
        selector: Option<&BoundMemberSelector>,
    ) -> Result<MemberStorage, PlanError<C::UpstreamError>> {
        match selector {
            Some(BoundMemberSelector::TupleElement(index)) => Ok(MemberStorage::Projection(
                StorageProjection::TupleElement(SymbolOrdinal::new(*index)),
            )),
            Some(BoundMemberSelector::Target) => Ok(self.target_projection(expression)),
            Some(BoundMemberSelector::Name(_)) | None => self.selected_member_projection(expression),
        }
    }

    /// Returns how `receiver.*` reaches the target of the indirection that the receiver holds. The target of a raw data
    /// pointer is a raw place at the address that it holds.
    fn target_projection(&self, expression: BoundExpressionId) -> MemberStorage {
        let Some(bray_bound_tree::BoundExpression::MemberAccess(member)) = self.request.view().expression(expression)
        else {
            missing_node(expression)
        };

        let receiver = self
            .types
            .expression(member.receiver())
            .unwrap_or_else(|| panic!("a target selection has a checked receiver type, expression: {expression:?}"));

        if receiver.is_recovered() || self.expression_type(expression).is_recovered() {
            return MemberStorage::Recovered;
        }

        match self.request.semantic_values().type_data(receiver.ty()) {
            TypeData::Borrow { .. } => MemberStorage::BorrowTarget,
            TypeData::OwnedIndirection { .. } => MemberStorage::Projection(StorageProjection::OwnedTarget),
            _ if crate::representation::type_representation(self.request, receiver.ty())
                == Some(bray_compiler_known::RepresentationRole::RawPointer) =>
            {
                MemberStorage::Projection(StorageProjection::AddressTarget)
            }
            data => panic!("a checked target selection has an indirection receiver, found {data:?}"),
        }
    }

    pub(super) fn selected_member_projection(
        &self,
        expression: BoundExpressionId,
    ) -> Result<MemberStorage, PlanError<C::UpstreamError>> {
        match self.selections.expression(expression) {
            Some(SemanticSelection::Operation(SelectedOperation::Member(target))) => {
                Ok(target.projection().map_or(MemberStorage::Value, MemberStorage::Projection))
            }
            Some(_) => panic!(
                "Storage-planning inputs or constructed records violate the requested unit contract. in selected_member_projection"
            ),
            None => self.member_from_checked_receiver(expression),
        }
    }

    fn member_from_checked_receiver(
        &self,
        expression: BoundExpressionId,
    ) -> Result<MemberStorage, PlanError<C::UpstreamError>> {
        let bound = self
            .request
            .view()
            .expression(expression)
            .unwrap_or_else(|| missing_node(expression));

        let (receiver, selector) = match bound {
            bray_bound_tree::BoundExpression::MemberAccess(member) => (member.receiver(), member.selector()),
            bray_bound_tree::BoundExpression::TraitQualifiedMember(member) => (member.receiver(), member.selector()),
            _ => panic!(
                "Storage-planning inputs or constructed records violate the requested unit contract. in member_from_checked_receiver"
            ),
        };

        if bound.is_recovered() {
            return Ok(MemberStorage::Recovered);
        }

        let Some(BoundMemberSelector::Name(name)) = selector else {
            return Ok(MemberStorage::Recovered);
        };

        let receiver = self
            .types
            .expression(receiver).unwrap_or_else(|| panic!("member_from_checked_receiver requires checked expression type or node, expression: {expression:?}, receiver: {receiver:?}"));

        if receiver.is_recovered() {
            return Ok(MemberStorage::Recovered);
        }

        let data = self.request.semantic_values().type_data(receiver.ty());

        let TypeData::Named { definition, .. } = data else {
            return Ok(MemberStorage::Value);
        };

        let result = match definition {
            NamedTypeSymbolId::Struct(structure) => {
                self.request.symbols().lookup_member((*structure).into(), name.as_str())
            }
            NamedTypeSymbolId::Union(union) => self.request.symbols().lookup_member((*union).into(), name.as_str()),
        };

        match result {
            MemberLookupResult::Found(AnySymbolId::StructField(field)) => {
                Ok(MemberStorage::Projection(StorageProjection::ProductField(field)))
            }
            MemberLookupResult::Found(AnySymbolId::UnionPayloadField(field)) => {
                let Some(field) = self.request.union_payload_field(field)? else {
                    panic!(
                        "Storage-planning inputs or constructed records violate the requested unit contract. in member_from_checked_receiver"
                    );
                };

                Ok(MemberStorage::Projection(StorageProjection::ActiveUnionPayloadField {
                    variant: field.variant(),
                    field: field.id(),
                }))
            }
            MemberLookupResult::Found(_) => Ok(MemberStorage::Value),
            MemberLookupResult::NotFound
            | MemberLookupResult::UndeclaredDependency
            | MemberLookupResult::WrongKind(_)
            | MemberLookupResult::Ambiguous(_)
            | MemberLookupResult::Inaccessible(_)
            | MemberLookupResult::Malformed(_) => Ok(MemberStorage::Recovered),
        }
    }

    pub(super) fn member_access(
        &mut self,
        expression: BoundExpressionId,
        receiver: StorageAccessId,
        storage: MemberStorage,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        match storage {
            MemberStorage::Projection(StorageProjection::OwnedTarget) => {
                let owner = self
                    .builder()
                    .access(receiver)
                    .unwrap_or_else(|| panic!("a box target has a planned owner, expression: {expression:?}"))
                    .reached_type();

                if !self.plan_owned_borrows(owner)? {
                    return self.conservative_subject_access(expression, receiver);
                }

                let reached = self.expression_type(expression);

                self.project_access(expression, receiver, StorageProjection::OwnedTarget, reached)
            }
            MemberStorage::Projection(projection) => {
                if projection == StorageProjection::AddressTarget {
                    self.plan_raw_places(self.expression_type(expression).ty())?;
                }

                let receiver = self.through_boxes(expression, receiver, None)?;

                self.project_access(expression, receiver, projection, self.expression_type(expression))
            }
            MemberStorage::BorrowTarget => self.borrow_target_access(expression, receiver),
            MemberStorage::Value => self.temporary_access(expression),
            MemberStorage::Recovered => self.conservative_subject_access(expression, receiver),
        }
    }

    /// Follows the boxes that an access reaches, as implicit projection does, until it reaches `subject` or no box.
    /// Borrows need no step of their own, because the plan names the target of a borrow by the borrow's path.
    pub(super) fn through_boxes(
        &mut self,
        expression: BoundExpressionId,
        mut access: StorageAccessId,
        subject: Option<bray_symbols::TypeId>,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let subject = subject.map(|subject| self.request.semantic_values().unborrowed_type(subject));

        loop {
            let reached = self
                .builder()
                .access(access)
                .unwrap_or_else(|| panic!("an implicit projection has a planned subject, expression: {expression:?}"))
                .reached_type();

            let owner = self.request.semantic_values().unborrowed_type(reached);

            if Some(owner) == subject {
                return Ok(access);
            }

            let TypeData::OwnedIndirection { target, .. } = self.request.semantic_values().type_data(owner) else {
                return Ok(access);
            };

            let target = *target;

            if !self.plan_owned_borrows(owner)? {
                return self.conservative_subject_access(expression, access);
            }

            let reached = bray_bound_tree::ExpressionTypeResult::new(target, self.expression_type(expression).status());

            access = self.project_access(expression, access, StorageProjection::OwnedTarget, reached)?;
        }
    }

    fn borrow_target_access(
        &mut self,
        expression: BoundExpressionId,
        borrow: StorageAccessId,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let borrow = self.borrowed_value_access(expression, borrow)?;

        let borrow = self.builder().access(borrow).unwrap_or_else(|| {
            panic!("a target selection requires planned storage access, expression: {expression:?}")
        });

        let root = borrow.root();
        let projections = borrow.projections().to_vec();

        self.push_expression_access(expression, root, projections, self.expression_type(expression))
    }

    pub(super) fn project_access(
        &mut self,
        expression: BoundExpressionId,
        base: StorageAccessId,
        projection: StorageProjection,
        reached_type: bray_bound_tree::ExpressionTypeResult,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let base = self.borrowed_value_access(expression, base)?;

        let base = self.builder().access(base).unwrap_or_else(|| {
            panic!("project_access requires planned storage access, expression: {expression:?}, base: {base:?}")
        });

        let root = base.root();
        let mut projections = base.projections().to_vec();

        projections.push(projection);

        self.push_expression_access(expression, root, projections, reached_type)
    }
}
