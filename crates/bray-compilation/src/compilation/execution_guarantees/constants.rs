use std::collections::BTreeSet;

use bray_checker::{
    ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantCallTarget, ExecutionCondition,
    ExecutionConditionKind,
};
use bray_symbols::{ConstantValueData, ConstantValueId, ConstantValueKind, TypeId};

use crate::compilation::Compilation;
use crate::compilation::constant::CompilationConstantCallResolver;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the results of the calls whose arguments are constants, such as `size_of<u8>() == 1`.
    pub(in crate::compilation) fn constant_call_results(
        &self,
        calls: BTreeSet<ExecutionCondition>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ExecutionCondition>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut results = Vec::new();

        for call in calls {
            if let Some(result) = self.constant_call_result(&call, cancellation)? {
                results.extend(call.constant_result(values, result));
            }
        }

        Ok(results)
    }

    fn constant_call_result(
        &self,
        call: &ExecutionCondition,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantValueId>, FactQueryError> {
        let ExecutionConditionKind::Call(callable, implementation, witnesses, operands, _) = call.kind() else {
            return Ok(None);
        };

        let values = self.semantic_value_store()?;

        if !values.substitution_is_concrete(callable.substitution()) || !self.is_constant_callable(*callable, cancellation)? {
            return Ok(None);
        }

        let implementation = implementation.map(|witness| values.intern_implementation_instance(witness)).transpose()?;

        let witnesses = witnesses.iter()
            .map(|witness| values.intern_implementation_instance(*witness))
            .collect::<Result<Vec<_>, _>>()?;

        let target = ConstantCallTarget::Declaration(*callable);
        let contract = self.constant_call_contract(&target, implementation, &witnesses, cancellation)?;

        let Some(contract) = contract.value() else { return Ok(None); };

        let mut arguments = Vec::new();

        for (operand, ty) in operands.iter().zip(contract.inputs()) {
            let Some(argument) = self.constant_argument(operand, *ty, cancellation)? else { return Ok(None); };

            arguments.push(argument);
        }

        let request = ConstantCallRequest::new(
            target, implementation, arguments, contract.result(), bray_checker::ConstantEvaluationLimits::default(),
        ).with_implementation_witnesses(witnesses);

        // The call itself reports why it has no result.
        Ok(match CompilationConstantCallResolver::new(self, cancellation).resolve(&request)? {
            ConstantCallResolution::Evaluated(result) if !result.diagnostics().has_errors() => Some(result.value().value()),
            _ => None,
        })
    }

    fn constant_argument(
        &self,
        argument: &ExecutionCondition,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantValueId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match argument.kind() {
            ExecutionConditionKind::Literal(value) => Some(values.intern_constant_value(value.as_ref().clone())?),
            ExecutionConditionKind::Boolean(value) =>
                Some(values.intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(*value)))?),
            _ => self.constant_call_result(argument, cancellation)?,
        })
    }
}
