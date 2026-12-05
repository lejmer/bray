use std::collections::BTreeSet;
use std::sync::Arc;

use bray_checker::{
    ConstantCalls, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantCallTarget, ExecutionCondition,
    ExecutionConditionKind,
};
use bray_symbols::{ConstantValueData, ConstantValueId, ConstantValueKind};

use crate::compilation::Compilation;
use crate::compilation::constant::CompilationConstantCallResolver;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Repeats a check until it knows the results of all constant calls that it comes across.
    pub(in crate::compilation) fn check_with_constant_calls<T>(
        &self,
        cancellation: &CancellationToken,
        mut check: impl FnMut(&Arc<ConstantCalls>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut known = BTreeSet::new();
        let mut results = Vec::new();

        loop {
            let calls = Arc::new(ConstantCalls::new(results.clone()));
            let checked = check(&calls)?;
            let count = results.len();

            for call in calls.found() {
                if known.insert(call.clone()) && let Some(result) = self.constant_call_result(&call, cancellation)? {
                    results.extend(call.constant_result(values, result));
                }
            }

            if results.len() == count { return Ok(checked); }
        }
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
            let value = match operand.kind() {
                ExecutionConditionKind::Literal(value) => value.kind().clone(),
                ExecutionConditionKind::Boolean(value) => ConstantValueKind::Boolean(*value),
                _ => return Ok(None),
            };

            arguments.push(values.intern_constant_value(ConstantValueData::new(*ty, value))?);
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
}
