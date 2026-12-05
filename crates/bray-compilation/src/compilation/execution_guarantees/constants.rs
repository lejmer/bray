use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bray_checker::{
    ConstantCalls, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantCallTarget, ExecutionCondition,
    ExecutionCallProof, ExecutionConditionKind,
};
use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{ConstantValueData, ConstantValueKind};

use crate::compilation::Compilation;
use crate::compilation::constant::CompilationConstantCallResolver;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Runs a check whose proofs evaluate the constant calls that they need.
    pub(in crate::compilation) fn check_with_constant_calls<T>(
        &self,
        cancellation: &CancellationToken,
        check: impl FnOnce(&Arc<ConstantCalls>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let failure = Arc::new(Mutex::new(None));
        let (compilation, cancellation, failed) = (self.clone(), cancellation.clone(), Arc::clone(&failure));

        let calls = Arc::new(ConstantCalls::new(move |call| {
            compilation.constant_call_result(call, &cancellation).unwrap_or_else(|error| {
                failed.lock().expect(POISONED).get_or_insert(error);

                None
            })
        }));

        let checked = check(&calls)?;

        // A proof without the result of a call is incomplete when its evaluation failed.
        match failure.lock().expect(POISONED).take() {
            Some(error) => Err(error),
            None => Ok(checked),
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
        self.check_with_constant_calls(cancellation, |calls| {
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
        self.check_with_constant_calls(cancellation, |calls| {
            Ok(proof.prove_trusted_with_inputs(conditions, inputs, calls).is_ok())
        })
    }

    fn constant_call_result(
        &self,
        call: &ExecutionCondition,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<ConstantValueData>>, FactQueryError> {
        if let Some(skip) = std::env::var("SKIP").ok() && skip.split(',').any(|s| format!("{call:?}").contains(&format!("SymbolId({s}))"))) { return Ok(None); }
        if let Some(skip) = std::env::var("SKIPD").ok() && skip.split(',').any(|s| format!("{call:?}").contains(&format!("substitution: GenericSubstitutionId(SemanticValueId {{ digest: {s},"))) { return Ok(None); }
        if let Some(path) = std::env::var_os("CALLS") { use std::io::Write; let _ = std::fs::OpenOptions::new().append(true).create(true).open(path).and_then(|mut f| f.write_all((format!("{call:?}").chars().take(300).collect::<String>() + "
").as_bytes())); }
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
        let out = match CompilationConstantCallResolver::new(self, cancellation).resolve(&request)? {
            ConstantCallResolution::Evaluated(result) if !result.diagnostics().has_errors() =>
                Some(values.shared_constant_value_data(result.value().value())),
            _ => None,
        };
        if let Ok(d) = std::env::var("PRINTD") && format!("{call:?}").contains(&d) {
            let sub = values.generic_substitution_data(callable.substitution());
            let tys = sub.bindings().iter().map(|b| match b.argument() { bray_symbols::GenericArgument::Type(t) => format!("{:?}", values.type_data(t)), a => format!("{a:?}") }).collect::<Vec<_>>();
            eprintln!("PRINTD {:?} {:?} -> {:?}", callable.definition(), tys, out);
        }
        Ok(out)
    }
}

const POISONED: &str = "no thread panics while it evaluates a call";
