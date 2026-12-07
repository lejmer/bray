use bray_bound_tree::{BoundExpressionId, SelectedOperation, SemanticSelection, StorageIdentity, StorageIdentityId};
use bray_ir::{
    MirBlockId, MirCall, MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind,
};
use bray_symbols::TypeId;

use super::super::super::LoweringError;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering::expression) fn selected_operation(
        &self,
        expression: BoundExpressionId,
    ) -> &SelectedOperation {
        let operation = self
            .input
            .semantic_selections()
            .expression(expression)
            .and_then(|selection| match selection {
                SemanticSelection::Operation(operation) => Some(operation),
                _ => None,
            });

        operation.unwrap_or_else(|| {
            panic!(
                "expression {expression:?} must have a selected operation in {:?}, source: {:?}, selection: {:?}, node: {:?}",
                self.input.unit().key(),
                self.expression_source(expression),
                self.input.semantic_selections().expression(expression),
                self.input.unit().view().expression(expression),
            )
        })
    }

    pub(in crate::lowering) fn push_value_operation(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        operation: MirOperationKind,
    ) -> Result<MirOperand, LoweringError> {
        let result_type = self.expression_type(expression);

        self.push_typed_value_operation(expression, current, source, operation, result_type)
    }

    pub(in crate::lowering) fn push_typed_value_operation(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        operation: MirOperationKind,
        result_type: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let commit = self.push_operation(current, source, operation, Some(result_type))?;

        Ok(commit.result().map(MirOperand::Value).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = expression
            )
        }))
    }

    pub(in crate::lowering) fn push_checked_call(
        &mut self,
        occurrence: impl Into<bray_bound_tree::BoundExecutionSite>,
        current: MirBlockId,
        source: MirSourceAnchor,
        call: MirCall,
        result_type: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let occurrence = occurrence.into();

        let (current, call) = self.lower_protocol_requirements(occurrence, current, &source, call)?;

        self.push_checked_value_operation(occurrence, current, source, MirOperationKind::Call(call), result_type)
    }

    pub(in crate::lowering) fn push_checked_value_operation(
        &mut self,
        occurrence: impl Into<bray_bound_tree::BoundExecutionSite>,
        current: MirBlockId,
        source: MirSourceAnchor,
        operation: MirOperationKind,
        result_type: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let occurrence = occurrence.into();

        let expression = occurrence.expression().expect("checked value operation has its source owner");

        let preserved = operation.input_preserved_on_rejection().and_then(|operand| match operand {
            MirOperand::Move(place) => Some(Self::retained_place(place)),
            _ => None,
        });

        let admission = operation.input_preserved_on_rejection().is_some();

        let may_propagate_panic = admission
            || matches!(
                &operation,
                MirOperationKind::Call(call) if call.may_propagate_panic()
            );

        let value = self.push_typed_value_operation(
            expression,
            current,
            Self::retained_source(&source),
            operation,
            result_type,
        )?;

        let (completed, value) = if may_propagate_panic {
            self.finish_typed_call_panic_check(
                occurrence,
                current,
                &source,
                &value,
                result_type,
                None,
                if admission {
                    crate::lowering::expression::CallOutcome::Runtime
                } else {
                    crate::lowering::expression::CallOutcome::Selected
                },
            )?
        } else {
            let mut value = Some(value);

            let completed = self.take_completion_report(occurrence, current, &source, &mut value)?;

            (completed, value.expect("normal call retains its result"))
        };

        if let Some(place) = preserved {
            self.set_storage_initialized(completed, &source, &place, false)?;
        }

        Ok((completed, value))
    }

    pub(in crate::lowering) fn expression_type(&self, expression: BoundExpressionId) -> TypeId {
        self.input
            .expression_types()
            .expression(expression)
            .map(|result| result.ty())
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingExpressionType {value:?}",
                    value = expression
                )
            })
    }

    pub(in crate::lowering) fn expression_source(&self, expression: BoundExpressionId) -> MirSourceAnchor {
        self.input
            .unit()
            .view()
            .expression(expression)
            .map(|expression| self.source(expression.origin()))
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = expression))
    }

    pub(in crate::lowering) const fn unit_operand(&self, ty: TypeId) -> MirOperand {
        Self::immediate_operand(ty, MirImmediateValue::Unit)
    }

    pub(in crate::lowering::expression) const fn immediate_operand(ty: TypeId, value: MirImmediateValue) -> MirOperand {
        MirOperand::Immediate { value, ty }
    }

    pub(in crate::lowering) fn place_for_identity(
        &mut self,
        id: StorageIdentityId,
        ty: TypeId,
        origin: bray_bound_tree::BoundNodeOrigin,
    ) -> Result<MirPlace, LoweringError> {
        if let Some(place) = self.guard_binding(id) {
            return Ok(Self::retained_place(place));
        }

        let storage = match self.storages.get(&id).copied() {
            Some(storage) => storage,
            None => {
                let identity = self.input.storage_plan().identity(id).unwrap_or_else(|| {
                    panic!(
                        "lowering contract violation: MissingStorageIdentityRecord {value:?}",
                        value = id
                    )
                });

                let mut kind = storage_kind(&self.input, &identity, self.parameter_positions.get(&id).copied());

                if (identity.borrows_input_storage(self.input.unit().key().kind())
                    || self.receiver_cleanup.as_ref().is_some_and(|receiver| receiver.identity == id))
                    && let MirStorageKind::Parameter(position) = kind
                {
                    kind = MirStorageKind::BorrowedParameter(position);
                }

                let storage = self.builder.push_storage(self.source(origin), kind, ty)?;

                self.storages.insert(id, storage);

                storage
            }
        };

        Ok(MirPlace::new(storage, [], ty))
    }
}

fn storage_kind(
    input: &crate::LoweringInput<'_>,
    identity: &StorageIdentity,
    parameter_position: Option<u32>,
) -> MirStorageKind {
    match identity {
        StorageIdentity::Parameter(_)
        | StorageIdentity::Receiver(_)
        | StorageIdentity::AnonymousParameter(_)
        | StorageIdentity::PredicateParameter(_)
        | StorageIdentity::ContractParameter(_) => MirStorageKind::Parameter(parameter_position.unwrap_or(u32::MAX)),
        StorageIdentity::Static(reference) => {
            let reference = reference.as_ref().clone();

            if input.is_native_static(reference.template()) {
                MirStorageKind::NativeStatic(reference)
            } else {
                MirStorageKind::Static(reference)
            }
        }
        StorageIdentity::LocalOwned(_) | StorageIdentity::Alternative { .. } => MirStorageKind::Local,
        StorageIdentity::Result(_) => MirStorageKind::Return,
        StorageIdentity::Temporary(_)
        | StorageIdentity::Evaluated(_)
        | StorageIdentity::InvocationInput { .. }
        | StorageIdentity::CustomIndexBorrow(_)
        | StorageIdentity::PostconditionResult(_)
        | StorageIdentity::InvocationResult(_)
        | StorageIdentity::ScopedCapability { .. }
        | StorageIdentity::ScopedResultReplacement(_)
        | StorageIdentity::Allocation(_)
        | StorageIdentity::CompilerCreated(_)
        | StorageIdentity::Error(_) => MirStorageKind::Temporary,
    }
}
