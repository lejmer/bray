//! What the calls of a body promise because of what the body knows about its generic parameters.

use std::sync::Arc;

use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirCall, MirUnit};
use bray_symbols::{CallableExecutionPromise, CallablePhaseBehaviors, CallableSymbolId, ProofOutcome, TypeData};

use super::super::Compilation;
use super::borrows::{called, declared_callee};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns a body whose calls follow the trait refinements that types meet where some conditions are known, and
    /// promise what their declarations do in each `when(...)` group whose static guards hold there. The type arguments of a call alone already gave it the groups that they meet.
    pub(super) fn with_known_promises(
        &self,
        mir: MirUnit,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let mut behaviors = Vec::new();

        for (id, operation) in mir.operations_with_ids() {
            let Some(call) = called(operation.kind()) else {
                continue;
            };

            let Some(stated) = call.phase_behaviors() else {
                continue;
            };

            let settled = self.settled_behaviors(stated, known, cancellation)?;

            let settled = match declared_callee(call) {
                Some(callable) => {
                    self.with_declared_known_promises(&mir, call, callable, settled, known, cancellation)?
                }
                None => settled,
            };

            if settled != *stated {
                behaviors.push((id, Arc::new(settled)));
            }
        }

        self.with_refined_calls(bray_lowering::record_call_behaviors(mir, behaviors), known, cancellation)
    }

    /// Returns what a call of a function value promises where some conditions are known.
    pub(super) fn settled_behaviors(
        &self,
        stated: &CallablePhaseBehaviors,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<CallablePhaseBehaviors, FactQueryError> {
        stated.clone().with_held_conditions(|condition| {
            Ok(self.static_condition_outcome(condition, known, cancellation)? == ProofOutcome::Proven)
        })
    }

    /// Adds to what a call promises what the declaration that it calls does in the groups whose static guards hold only
    /// because of what is known.
    fn with_declared_known_promises(
        &self,
        mir: &MirUnit,
        call: &MirCall,
        callable: CallableSymbolId,
        stated: CallablePhaseBehaviors,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<CallablePhaseBehaviors, FactQueryError> {
        if self.reliable_contracts(callable, cancellation)?.is_empty() {
            return Ok(stated);
        }

        let Some(callee) = self.called_declaration(mir, call, cancellation)? else {
            return Ok(stated);
        };

        let held = self.holding_contracts(callee.instance, known, cancellation)?;
        let met = self.holding_contracts(callee.instance, &KnownConditions::default(), cancellation)?;

        if held.len() == met.len() {
            return Ok(stated);
        }

        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;

        // The check of the call reported what is wrong with its signature.
        let signature =
            self.resolve_callable_instance_signature(&context, callee.instance, known, &mut DiagnosticBag::new())?;

        let Some(signature) = signature else {
            return Ok(stated);
        };

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a checked callable signature has a callable type");
        };

        let promised = callable.phase_behaviors().body();

        let guarantees = promised
            .predicate_guarantees()
            .iter()
            .map(|guarantee| {
                let condition = guarantee
                    .condition()
                    .map(|condition| callee.condition_for_its_receiver(values, condition))
                    .transpose()?;

                Ok(guarantee.with_condition(condition, guarantee.domain()))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(FactQueryError::SemanticValueStore)?;

        let promise = CallableExecutionPromise::new([], promised.execution_properties().iter().copied())
            .with_guarantees(guarantees);

        Ok(stated.with_promise(promise))
    }
}
