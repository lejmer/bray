use bray_bound_tree::{BoundExpressionId, SelectedOperation, StorageAccessPurpose, StorageIdentity};
use bray_ir::{MirBlockId, MirOperand, MirPlace, MirProjection, MirProjectionKind};
use bray_symbols::{AnySymbolId, BorrowKind, TypeData};

use super::super::LoweringError;
use super::super::block::LoweredExpression;
use super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn lower_member_access(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        match self.input.semantic_selections().expression(id) {
            Some(bray_bound_tree::SemanticSelection::Operation(SelectedOperation::Construction(_))) => {
                self.lower_construction(id, current)
            }
            Some(bray_bound_tree::SemanticSelection::Operation(SelectedOperation::Member(target))) => {
                match target.member() {
                    AnySymbolId::UnionVariant(_) => self.lower_construction(id, current),
                    AnySymbolId::StructField(_) | AnySymbolId::UnionPayloadField(_) => {
                        self.lower_storage_operand(id, current)
                    }
                    _ => panic!(
                        "member operand {id:?} must select a storage member in {:?}, source: {:?}, member: {:?}",
                        self.input.unit().key(),
                        self.expression_source(id),
                        target.member(),
                    ),
                }
            }
            None => self.lower_storage_operand(id, current),
            _ => panic!(
                "member operand {id:?} must have a member selection in {:?}, source: {:?}, selection: {:?}",
                self.input.unit().key(),
                self.expression_source(id),
                self.input.semantic_selections().expression(id),
            ),
        }
    }

    pub(super) fn lower_storage_operand(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let expression_type = self.expression_type(expression);

        let plan = self
            .find_storage_plan_reaching(expression, expression_type, |purpose| {
                matches!(
                    purpose,
                    StorageAccessPurpose::Copy | StorageAccessPurpose::Move | StorageAccessPurpose::ValueTransfer
                )
            })
            .or_else(|| {
                self.find_storage_plan_reaching(expression, expression_type, |purpose| {
                    purpose == StorageAccessPurpose::Read
                })
            })
            .or_else(|| {
                self.find_storage_plan_reaching(expression, expression_type, |purpose| {
                    matches!(
                        purpose,
                        StorageAccessPurpose::Member
                            | StorageAccessPurpose::Index
                            | StorageAccessPurpose::Slice
                            | StorageAccessPurpose::Projection
                    )
                })
            })
            .unwrap_or_else(|| panic!("lowering contract violation: MissingStorageAccess {expression:?}"));

        let purpose = self.input.storage_plan().effective_purpose(plan);
        let source = self.expression_source(expression);

        self.lower_access_place_with(expression, plan.access(), current, |lowerer, block, mut place| {
            let entry_borrow = lowerer
                .input
                .storage_plan()
                .root_identity(plan.access())
                .and_then(|identity| lowerer.input.storage_plan().identity(identity))
                .is_some_and(|identity| {
                    matches!(
                        identity,
                        StorageIdentity::Parameter(_)
                            | StorageIdentity::Receiver(_)
                            | StorageIdentity::AnonymousParameter(_)
                            | StorageIdentity::PredicateParameter(_)
                    )
                });

            if entry_borrow && place.projections().is_empty() {
                let expression_type = lowerer.expression_type(expression);

                let place_data = lowerer.input.semantic_values().type_data(place.ty());

                if let TypeData::Borrow { target, .. } = place_data
                    && expression_type == *target
                {
                    place = MirPlace::new(
                        place.storage(),
                        [MirProjection::new(
                            MirProjectionKind::Dereference,
                            place.ty(),
                            *target,
                        )],
                        *target,
                    )
                    .with_access(Some(plan.access()));
                }
            }

            let borrowed = match lowerer.input.semantic_values().type_data(place.ty()) {
                TypeData::Borrow { kind, .. } => Some(*kind),
                _ => None,
            };

            let block = if purpose == StorageAccessPurpose::Move
                && borrowed.is_none()
                && bray_bound_tree::storage_expression_republishes_destructor_receiver(
                    lowerer.input.unit(),
                    lowerer.input.storage_plan(),
                    expression,
                )
                .is_some()
            {
                lowerer.admit_outgoing_owner(block, &source, place.ty())?
            } else {
                block
            };

            let operand = match purpose {
                // Any number of copies of a shared borrow can exist.
                StorageAccessPurpose::Move if borrowed == Some(BorrowKind::Shared) => MirOperand::Copy(place),
                StorageAccessPurpose::Move => MirOperand::Move(place),
                StorageAccessPurpose::Read
                | StorageAccessPurpose::Copy
                | StorageAccessPurpose::ValueTransfer
                | StorageAccessPurpose::Member
                | StorageAccessPurpose::Index
                | StorageAccessPurpose::Slice
                | StorageAccessPurpose::Projection => MirOperand::Copy(place),
                _ => {
                    panic!(
                        "lowering contract violation: UnsupportedStorageAccess {value:?}",
                        value = plan.access()
                    );
                }
            };

            Ok(LoweredExpression::continuing(block, Some(operand), source))
        })
    }
}
