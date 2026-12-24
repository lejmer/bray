//! What calls of trait members promise because of the trait refinements that the surrounding code states.
//!
//! A call selects one member. Every refinement that a constraint or a static guard states for the same type can restate
//! that member, and the call follows all of them. Its behaviors therefore get what each restated member promises.

use std::sync::Arc;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirCall, MirCallTarget, MirOperationId, MirUnit};
use bray_symbols::{
    CallableExecutionPromise, CallableInstanceData, CallablePhaseBehavior, CallablePhaseBehaviors,
    CallableSignatureQuery, CallableSymbolId, CheckedConstraintKind, ConstantBinaryOperation, ConstantTermData,
    ConstantValueData, ConstantValueKind, ImplementationRequirementKey, PredicateDomain, PredicateSemanticSummary,
    SelfTypeContext, SymbolOrdinal, SymbolQueryRequest, TraitCallableMemberSymbolId, TypeData,
};

use super::super::Compilation;
use super::callees::called;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::{
    callable_instance, instantiate_implementation_member, presents_optional_trait_result,
};
use crate::compilation::operation::substitute_callable_self;
use crate::compilation::trait_refinement::{applied_refined_trait_application, restated_trait_member};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns a body whose calls follow the trait refinements that types meet where some conditions are
    /// known.
    pub(super) fn with_refined_calls(
        &self,
        mir: MirUnit,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        if refinable_calls(&mir).next().is_none() {
            return Ok(mir);
        }

        // The body checks what the refinements assert that its declarations state, but not what those of a guard do.
        let checks_assertions = known.guards().is_empty();

        let context = self.binding_context(cancellation)?;
        let mut refinements = Vec::new();

        for constraint in known.constraints(self, cancellation)? {
            let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
                continue;
            };

            if let Some(refined) =
                applied_refined_trait_application(&context, application).map_err(binding_query_error)?
            {
                refinements.push((ImplementationRequirementKey::new(subject, application), refined));
            }
        }

        if refinements.is_empty() {
            return Ok(mir);
        }

        let mut refined_calls = Vec::new();

        for (id, call, callee) in refinable_calls(&mir) {
            let dispatch = call.trait_dispatch().expect("a refinable call selects a member for a type");

            let application = applied_refined_trait_application(&context, dispatch.trait_application())
                .map_err(binding_query_error)?
                .unwrap_or(dispatch.trait_application());

            let mut behaviors = None;

            for (condition, refined) in &refinements {
                // The call has the promises of the member that it selects already.
                if condition.subject() != dispatch.subject()
                    || *refined != application
                    || condition.trait_application() == dispatch.trait_application()
                {
                    continue;
                }

                let Some(restated) = self.restated_behaviors(&context, *condition, callee, known, cancellation)? else {
                    continue;
                };

                let followed = match behaviors.take() {
                    Some(behaviors) => behaviors,
                    None => self.selected_behaviors(&context, call, callee)?,
                };

                behaviors = Some(following(followed, restated.body(), checks_assertions));
            }

            refined_calls.extend(behaviors.map(|behaviors| (id, Arc::new(behaviors))));
        }

        Ok(bray_lowering::record_call_behaviors(mir, refined_calls))
    }

    /// Returns what a call promises because of the member that it selects, with the clauses of that member.
    fn selected_behaviors(
        &self,
        context: &CompilationBindingContext<'_>,
        call: &MirCall,
        callee: CallableInstanceData,
    ) -> Result<CallablePhaseBehaviors, FactQueryError> {
        let behaviors = call.phase_behaviors().expect("a call of a declaration has its behaviors");

        if !behaviors.body().clauses().is_empty() {
            return Ok(behaviors.clone());
        }

        let declared = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                callee.definition().callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        Ok(behaviors.clone().with_clauses(declared.value().clauses().clone()))
    }

    /// Returns what the trait refinement of a condition promises for a call of `callee`.
    /// There is nothing when it doesn't restate the member, or when the member has errors, which its own check reports.
    fn restated_behaviors(
        &self,
        context: &CompilationBindingContext<'_>,
        condition: ImplementationRequirementKey,
        callee: CallableInstanceData,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<Option<CallablePhaseBehaviors>, FactQueryError> {
        let CallableSymbolId::TraitMember(member) = callee.definition().callable_symbol() else {
            panic!("a call for a constrained type selects a member of a trait, not {callee:?}");
        };

        let values = context.semantic_values();
        let refinement = values.trait_application_data(condition.trait_application());

        let Some(restated) = restated_trait_member(context, refinement.definition(), member)? else {
            return Ok(None);
        };

        let instance = instantiate_implementation_member(
            context,
            callable_instance(values, restated.into(), [refinement.substitution()])?,
            callee,
        )?;

        let mut diagnostics = DiagnosticBag::new();

        let Some(signature) =
            self.resolve_callable_instance_signature(context, instance, &KnownConditions::default(), &mut diagnostics)?
        else {
            return Ok(None);
        };

        let mut promises =
            self.callable_declared_execution_promises(restated.into(), &mut diagnostics, cancellation)?;

        promises.extend(self.conditional_execution_promises(restated.into(), cancellation)?);

        let declared = |member: TraitCallableMemberSymbolId| {
            context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(member.into()))
                .map_err(binding_query_error)
        };

        let declared_restated = declared(restated)?;

        // Which instance of a generic static a call reaches depends on the arguments of the refinement.
        let clauses = values.substitute_value(declared_restated.value().clauses(), instance.substitution())?;

        let signature = signature
            .with_execution_promises(values, &promises, instance.substitution())?
            .with_clauses(values, &clauses)?;

        let signature = substitute_callable_self(
            context,
            signature,
            SelfTypeContext::Trait(refinement.definition()),
            condition.subject(),
        )?;

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a checked callable signature has a callable type");
        };

        let behaviors = callable.phase_behaviors();

        let behaviors = behaviors
            .clone()
            .with_clauses(self.normalized_clauses(behaviors.body().clauses(), cancellation)?);

        let behaviors = self.settled_behaviors(&behaviors, known, cancellation)?;

        let presents = |callable: CallableInstanceData| {
            presents_optional_trait_result(context, callable.definition().callable_symbol())
        };

        // Only a restated result `T` where the member returns `T?` says more than the restated contract.
        if !presents(instance)? || presents(callee)? {
            return Ok(Some(behaviors));
        }

        // The result follows the receiver and the parameters.
        let inputs = usize::from(signature.receiver().is_some()) + callable.parameters().len();
        let result = SymbolOrdinal::new(u32::try_from(inputs).expect("the inputs of a callable fit in u32"));
        let seen = values.intern_type(TypeData::Nullable(callable.result()))?;
        let absent = values.intern_constant_value(ConstantValueData::new(seen, ConstantValueKind::NullableAbsent))?;

        let present = values.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::NotEqual,
            left: values.intern_constant_term(ConstantTermData::CallableArgument(result))?,
            right: values.intern_constant_term(ConstantTermData::Value(absent))?,
        })?;

        let guarantee = PredicateSemanticSummary::new().with_condition(Some(present), PredicateDomain::Value);
        let requirements = behaviors.body().predicate_requirements().to_vec();

        let guarantees = behaviors
            .body()
            .predicate_guarantees()
            .iter()
            .copied()
            .chain([guarantee])
            .collect::<Vec<_>>();

        Ok(Some(behaviors.with_predicates(requirements, guarantees)))
    }
}

/// Returns the calls of a body that select a member of a trait for a type that a constraint is about.
fn refinable_calls(mir: &MirUnit) -> impl Iterator<Item = (MirOperationId, &MirCall, CallableInstanceData)> {
    mir.operations_with_ids().filter_map(|(id, operation)| {
        let call = called(operation.kind())?;

        call.trait_dispatch()?;

        let MirCallTarget::Direct(reference) = call.target() else {
            return None;
        };

        let is_member = matches!(
            reference.instance().definition().callable_symbol(),
            CallableSymbolId::TraitMember(_)
        );

        is_member.then_some((id, call, reference.instance()))
    })
}

/// Returns the behaviors of a call that also follows a `restated` member. The call only has to meet the requirements of
/// the member that it selects, and the assertions of both when it `checks_assertions`. Where the restated member requires
/// more, its execution promises and its clauses hold for the calls that meet that too, and its postconditions are left
/// out.
fn following(
    behaviors: CallablePhaseBehaviors,
    restated: &CallablePhaseBehavior,
    checks_assertions: bool,
) -> CallablePhaseBehaviors {
    let selected = behaviors.body();
    let clauses = restated.clauses();

    if clauses
        .required()
        .iter()
        .any(|isolation| !selected.clauses().required().contains(isolation))
    {
        return behaviors;
    }

    let (asserted, more) = restated
        .predicate_requirements()
        .iter()
        .filter(|requirement| {
            selected
                .predicate_requirements()
                .iter()
                .all(|met| met.condition() != requirement.condition())
        })
        .copied()
        .partition::<Vec<_>, _>(|requirement| checks_assertions && requirement.requires_runtime_check());

    let requirements = [selected.predicate_requirements(), &asserted].concat();

    let conditional = restated.settled_promises().map(|promise| {
        CallableExecutionPromise::new(
            promise.entry().iter().chain(&more).copied(),
            promise.properties().iter().copied(),
        )
        .with_clauses(promise.clauses().clone())
    });

    let mut promises = selected
        .execution_promises()
        .iter()
        .cloned()
        .chain(conditional)
        .collect::<Vec<_>>();

    if !more.is_empty() {
        promises.push(
            CallableExecutionPromise::new(more, restated.execution_properties().iter().copied())
                .with_clauses(clauses.clone()),
        );

        let guarantees = selected.predicate_guarantees().to_vec();

        return behaviors
            .with_predicates(requirements, guarantees)
            .with_execution_promises(promises);
    }

    let properties = [selected, restated]
        .into_iter()
        .flat_map(|body| body.execution_properties().iter().copied())
        .collect::<Vec<_>>();

    let guarantees = [selected, restated]
        .into_iter()
        .flat_map(|body| body.predicate_guarantees().iter().copied())
        .collect::<Vec<_>>();

    let clauses = selected.clauses().joined_with(clauses);

    behaviors
        .with_predicates(requirements, guarantees)
        .with_execution_properties(properties)
        .with_execution_promises(promises)
        .with_clauses(clauses)
}
