//! What a call returns, and how that compares to the result that a declaration speaks of.

use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperation, MirOperationKind};
use bray_symbols::TypeData;

use super::find::BodyPremises;
use super::operations::ContractCall;
use crate::ExecutionCondition;
use crate::execution_guarantees::ExecutionCallResult;
use crate::execution_guarantees::parts::part_of;

impl BodyPremises<'_> {
    /// Returns the result of an operation that calls a `const` function, and the call that a condition means when it names
    /// the same function and the same arguments.
    pub(super) fn named_call(
        &self,
        operation: &MirOperation,
        arguments: Vec<ExecutionCondition>,
    ) -> Option<(ExecutionCondition, ExecutionCondition)> {
        let call = ContractCall::of(operation)?;

        let (constant, result) = (call.constant()?, operation.result()?);

        let returned = self.unit.value(result).expect("a result belongs to its body").ty();

        let ty = match *self.constants.type_data(returned) {
            TypeData::Nullable(present) if presents_result(operation) => present,
            _ => returned,
        };

        let named = ExecutionCondition::call(
            constant.callable(),
            constant.implementation(),
            constant.witnesses().iter().copied(),
            arguments,
            Some(ExecutionCallResult::new(self.constants, ty)),
        );

        (!named.contains_unknown()).then(|| (declared_call_result(operation, self.terms.value(result)), named))
    }

    /// Returns the result that the declaration of the body speaks of, for what the body returns.
    pub(super) fn declared_result(&self, returned: ExecutionCondition) -> ExecutionCondition {
        if self.clauses.presents_result {
            part_of(&returned, StorageProjection::NullableValue)
        } else {
            returned
        }
    }
}

/// Whether an operation is a call that returns the `T?` of a trait member where the declaration that it selected says `T`.
fn presents_result(operation: &MirOperation) -> bool {
    matches!(operation.kind(), MirOperationKind::Call(call) if call.presents_result())
}

/// Returns the result that the declaration behind a call speaks of, for what the call returns.
pub(super) fn declared_call_result(operation: &MirOperation, returned: ExecutionCondition) -> ExecutionCondition {
    if presents_result(operation) {
        part_of(&returned, StorageProjection::NullableValue)
    } else {
        returned
    }
}
