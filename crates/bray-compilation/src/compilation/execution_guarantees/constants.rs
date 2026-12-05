use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_checker::{
    ConstantCalls, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantCallTarget, ExecutionCondition,
    ExecutionCallProof, ExecutionConditionKind,
};
use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{ConstantValueData, ConstantValueId, ConstantValueKind};

use crate::compilation::Compilation;
use crate::compilation::constant::CompilationConstantCallResolver;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Repeats a check until it knows the results of all constant calls that its proofs need.
    pub(in crate::compilation) fn check_with_constant_calls<T>(
        &self,
        calls: BTreeSet<ExecutionCondition>,
        cancellation: &CancellationToken,
        mut check: impl FnMut(&Arc<ConstantCalls>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut results = ConstantCalls::default();

        let add = |calls: BTreeSet<_>, results: &mut ConstantCalls| calls.into_iter().try_fold(false, |is_known, call| {
            let result = self.constant_call_result(&call, cancellation)?;

            Ok::<_, FactQueryError>(results.insert(values, call, result) || is_known)
        });

        add(calls, &mut results)?;

        loop {
            let shared = Arc::new(results);
            let checked = check(&shared)?;

            results = Arc::into_inner(shared).expect("a finished check keeps no results of constant calls");

            let missing = results.take_missing();

            if !add(missing, &mut results)? { return Ok(checked); }
        }
    }

    /// Whether a condition follows from others after matching the inputs of two functions.
    pub(super) fn implies(
        &self,
        assumptions: &[ExecutionCondition],
        condition: &ExecutionCondition,
        inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        self.check_with_constant_calls(BTreeSet::new(), cancellation, |calls| {
            Ok(bray_checker::execution_condition_is_implied(condition, assumptions, inputs, calls))
        })
    }

    /// Whether the facts of a call satisfy conditions of the called function.
    pub(super) fn proves_call(
        &self,
        proof: &ExecutionCallProof,
        conditions: &[ExecutionCondition],
        inputs: &[BoundReferenceTarget],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        self.check_with_constant_calls(BTreeSet::new(), cancellation, |calls| {
            Ok(proof.prove_trusted_with_inputs(conditions, inputs, calls).is_ok())
        })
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
