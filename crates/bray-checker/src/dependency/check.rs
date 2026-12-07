use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundCallDependencyContracts, BoundDependencyContract, BoundDependencyRequirement, BoundDependencyRequirementKind,
    BoundDependencySubject, BoundExecutionSite, BoundExpressionId, CheckedDependencyContracts,
    CheckedSemanticSelections, DependencyContractInstantiationError, SemanticSelection, StorageAccessId,
    StorageAccessPlan, StoragePlan,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{CallableSignatureQuery, ExactSymbolId};

use super::call::{selected_call_contracts, selected_implicit_contracts};
use super::operation::{operation_access_requirements, operation_requirements};
use crate::unit::assert_unit_inputs;
use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

pub(crate) fn check_dependency_contracts<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &crate::PreparedBodyAnalysis,
    selections: &CheckedSemanticSelections,
    value_inputs: &crate::dependency::ValueInputs,
    storage: &StoragePlan,
) -> CheckerOutcome<CheckedDependencyContracts, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    if request.is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    assert_unit_inputs(
        request,
        [
            ("prepared analysis", (prepared.graph.unit(), prepared.kind())),
            ("semantic selections", (selections.unit(), selections.kind())),
            ("storage plan", (storage.unit(), storage.kind())),
        ],
    );

    let mut collected = CollectedContracts::new(storage.is_recovered());

    for operation in storage.access_plans().iter().copied() {
        if request.is_cancelled() {
            return CheckerOutcome::Cancelled;
        }

        collected.add_access_plan(storage, operation);
    }

    for entry in selections.entries() {
        if let Err(error) =
            collected.add_selection(request, storage, value_inputs, entry.expression(), entry.selection())
        {
            return failed_contract(error, entry.expression());
        }
    }

    let CollectedContracts {
        diagnostics,
        mut expressions,
        mut deferred,
        mut accesses,
        mut calls,
        is_recovered,
    } = collected;

    inherit_child_requirements(request, &mut expressions);
    inherit_child_requirements(request, &mut deferred);

    for (expression, _) in request.unit().tree().expressions() {
        expressions.entry(expression.into()).or_default();
    }

    let expressions = expressions
        .into_iter()
        .map(|(occurrence, requirements)| (occurrence, BoundDependencyContract::new(requirements)));

    let deferred_expressions = deferred
        .into_iter()
        .map(|(occurrence, requirements)| (occurrence, BoundDependencyContract::new(requirements)));

    let borrows = borrow_requirements(storage, &accesses);

    let accesses = storage.access_entries().map(|(access, _)| {
        let requirements = accesses.remove(&access).unwrap_or_default();

        (access, BoundDependencyContract::new(requirements))
    });

    let lifecycle_dependencies = match prepared.cleanup.check_dependencies(request) {
        Ok(references) => references,
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => return CheckerOutcome::UpstreamFailure(error),
    };

    mark_pure_normal_effects(request, selections, &mut calls);

    let contracts = CheckedDependencyContracts::try_new(
        request.unit(),
        storage,
        expressions,
        deferred_expressions,
        accesses,
        borrows,
        is_recovered,
    )
    .and_then(|contracts| contracts.try_with_calls(calls))
    .expect("checked source access plans and selected invocations define valid dependency contracts")
    .with_lifecycle_dependencies(lifecycle_dependencies)
    .with_lifecycle_dependencies_from_storage(storage, crate::storage::value_transfer_destinations(request, storage));

    let prepared = super::conditions::references(request)
        .and_then(|references| prepare_static_carriers(request, contracts.with_condition_references(references)))
        .and_then(|contracts| {
            let callees = frame_callees(request, &contracts)?;

            Ok(contracts.with_frame_callees(callees))
        });

    match prepared {
        Ok(contracts) => CheckerOutcome::Complete(DiagnosticResult::new(contracts, diagnostics)),
        Err(CheckerQueryError::Cancelled) => CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => CheckerOutcome::UpstreamFailure(error),
    }
}

/// Requirements gathered from source access plans and selected invocations before publication.
struct CollectedContracts {
    diagnostics: DiagnosticBag,
    expressions: BTreeMap<BoundExecutionSite, Vec<BoundDependencyRequirement>>,
    deferred: BTreeMap<BoundExecutionSite, Vec<BoundDependencyRequirement>>,
    accesses: BTreeMap<StorageAccessId, Vec<BoundDependencyRequirement>>,
    calls: BTreeMap<BoundExecutionSite, BoundCallDependencyContracts>,
    is_recovered: bool,
}

impl CollectedContracts {
    fn new(is_recovered: bool) -> Self {
        Self {
            diagnostics: DiagnosticBag::new(),
            expressions: BTreeMap::new(),
            deferred: BTreeMap::new(),
            accesses: BTreeMap::new(),
            calls: BTreeMap::new(),
            is_recovered,
        }
    }

    fn add_access_plan(&mut self, storage: &StoragePlan, operation: StorageAccessPlan) {
        if storage
            .access(operation.access())
            .expect("planned operation retains its access")
            .is_recovered()
        {
            return;
        }

        let requirements = operation_requirements(storage, operation);

        let occurrence = match operation.occurrence() {
            scoped @ (BoundExecutionSite::Iterate(_)
            | BoundExecutionSite::Next(_)
            | BoundExecutionSite::CallInput { .. }
            | BoundExecutionSite::ScopedEnter(_)
            | BoundExecutionSite::ScopedExit(_)) => scoped,
            BoundExecutionSite::Node(_) => operation.expression().into(),
            BoundExecutionSite::Cleanup(_) => {
                panic!("cleanup suspension is not a source access operation")
            }
        };

        self.expressions
            .entry(occurrence)
            .or_default()
            .extend(requirements.iter().cloned());

        self.accesses.entry(operation.access()).or_default().extend(requirements);
    }

    fn add_selection<C>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        value_inputs: &crate::dependency::ValueInputs,
        expression: BoundExpressionId,
        selection: &SemanticSelection,
    ) -> Result<(), DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
    where
        C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
    {
        let selected = match selection {
            SemanticSelection::Call(_) => {
                selected_call_contracts(request, storage, expression, selection, value_inputs).map(Some)?
            }
            SemanticSelection::Operation(operation) => {
                super::call::selected_operation_contracts(request, storage, expression, operation, value_inputs)?
            }
            SemanticSelection::Iteration(_) => {
                return self.add_implicit(
                    request,
                    storage,
                    value_inputs,
                    expression,
                    selection,
                    [
                        BoundExecutionSite::Iterate(expression),
                        BoundExecutionSite::Next(expression),
                    ],
                );
            }
            SemanticSelection::ScopedUse(_) => {
                return self.add_implicit(
                    request,
                    storage,
                    value_inputs,
                    expression,
                    selection,
                    [
                        BoundExecutionSite::ScopedEnter(expression),
                        BoundExecutionSite::ScopedExit(expression),
                    ],
                );
            }
            SemanticSelection::Reference(_)
            | SemanticSelection::CallableReference(_)
            | SemanticSelection::StaticReference(_)
            | SemanticSelection::Predicate(_)
            | SemanticSelection::Propagation(_) => return Ok(()),
        };

        let Some((contracts, escaping)) = selected else {
            return Ok(());
        };

        if selection.stages_inputs() {
            let inputs = super::call::selected_input_contracts(request, storage, expression, selection, value_inputs)?;

            for (site, input) in inputs {
                self.expressions
                    .entry(site)
                    .or_default()
                    .extend(input.invocation().requirements().iter().cloned());

                self.calls.insert(site, input);
            }
        }

        if let Some(root) = escaping.first().copied() {
            self.diagnostics.add(super::defaults::escaping_evaluation_diagnostic(
                request,
                expression,
                selection,
                root,
                crate::diagnostic::diagnostic_id(self.diagnostics.len()),
            ));

            self.is_recovered = true;
        }

        let site = BoundExecutionSite::from(expression);

        if let Some(deferred) = contracts.deferred() {
            self.deferred
                .entry(site)
                .or_default()
                .extend(deferred.requirements().iter().cloned());
        }

        self.expressions
            .entry(site)
            .or_default()
            .extend(contracts.invocation().requirements().iter().cloned());

        self.calls.insert(site, contracts);

        Ok(())
    }

    /// Iteration and scoped use invoke their selected contracts at two implicit sites.
    fn add_implicit<C>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        value_inputs: &crate::dependency::ValueInputs,
        expression: BoundExpressionId,
        selection: &SemanticSelection,
        sites: [BoundExecutionSite; 2],
    ) -> Result<(), DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
    where
        C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
    {
        if request.view().node_is_recovered(expression.into()) != Some(false) {
            self.is_recovered = true;

            return Ok(());
        }

        for occurrence in sites {
            let contracts = selected_implicit_contracts(request, storage, selection, occurrence, value_inputs)?;

            self.expressions
                .entry(occurrence)
                .or_default()
                .extend(contracts.invocation().requirements().iter().cloned());

            if let Some(deferred) = contracts.deferred() {
                self.deferred
                    .entry(occurrence)
                    .or_default()
                    .extend(deferred.requirements().iter().cloned());
            }

            self.calls.insert(occurrence, contracts);
        }

        Ok(())
    }
}

fn mark_pure_normal_effects<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    calls: &mut BTreeMap<BoundExecutionSite, BoundCallDependencyContracts>,
) {
    let trusted = request.trusted_contracts();

    for (&site, contracts) in calls {
        let declared = matches!(
            site,
            BoundExecutionSite::Node(bray_bound_tree::AnyBoundNodeId::Expression(expression))
                if matches!(selections.expression(expression),
                    Some(SemanticSelection::Call(call)) if call.phase_behaviors().invocation()
                        .execution_properties().contains(&crate::ExecutionProperty::Pure))
        );

        let requires_only_valid_inputs = trusted
            .and_then(|trusted| trusted.calls.get(&site))
            .is_some_and(|contract| contract.preserves_inputs);

        contracts.set_pure_normal_effect_bound(declared || requires_only_valid_inputs);
    }
}

fn borrow_requirements(
    storage: &StoragePlan,
    access_requirements: &BTreeMap<bray_bound_tree::StorageAccessId, Vec<BoundDependencyRequirement>>,
) -> Vec<(bray_bound_tree::BorrowCapabilityId, BoundDependencyContract)> {
    storage
        .borrow_capability_entries()
        .map(|(borrow, capability)| {
            let mut requirements = access_requirements
                .get(&capability.access())
                .cloned()
                .unwrap_or_else(|| operation_access_requirements(storage, capability.access()));

            requirements.push(BoundDependencyRequirement::direct(
                BoundDependencySubject::BorrowCapability(borrow),
                BoundDependencyRequirementKind::BorrowCapabilityActive(capability.kind()),
            ));

            (borrow, BoundDependencyContract::new(requirements))
        })
        .collect::<Vec<_>>()
}

fn inherit_child_requirements<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression_requirements: &mut BTreeMap<bray_bound_tree::BoundExecutionSite, Vec<BoundDependencyRequirement>>,
) {
    for (expression, node) in request.unit().tree().expressions() {
        let child_requirements = node
            .child_expressions()
            .flat_map(|child| expression_requirements.get(&child.into()).into_iter().flatten().cloned())
            .collect::<Vec<_>>();

        expression_requirements
            .entry(expression.into())
            .or_default()
            .extend(child_requirements);
    }
}

fn failed_contract<E, T>(
    error: DependencyContractInstantiationError<CheckerQueryError<E>>,
    expression: bray_bound_tree::BoundExpressionId,
) -> CheckerOutcome<T, E> {
    match error {
        DependencyContractInstantiationError::Resolution(CheckerQueryError::Cancelled) => CheckerOutcome::Cancelled,
        DependencyContractInstantiationError::Resolution(CheckerQueryError::Upstream(error)) => {
            CheckerOutcome::UpstreamFailure(error)
        }
        DependencyContractInstantiationError::UnresolvedWitness => {
            panic!(
                "A call reached concrete dependency checking without its selected witness. in failed_contract, expression: {:?}",
                expression
            )
        }
        DependencyContractInstantiationError::ForeignUnit => {
            panic!(
                "A selected call or iteration produced a dependency contract for another source body. in failed_contract"
            )
        }
    }
}

fn prepare_static_carriers<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    contracts: CheckedDependencyContracts,
) -> Result<CheckedDependencyContracts, CheckerQueryError<C::UpstreamError>> {
    let mut static_carriers = BTreeMap::new();

    for selection in request.trusted_contracts().into_iter().flat_map(|inputs| &inputs.statics) {
        let template = request.static_result_dependencies(selection.template().declaration())?;

        let values = request.semantic_values();

        let template = values
            .substitute_dependency_contract(template, selection.substitution())
            .expect("selected static substitution belongs to the same semantic store");

        let template = values.dependency_contract_template_data(template);

        static_carriers.insert(selection.clone(), template.common_carriers());
    }

    Ok(contracts.with_static_carriers(static_carriers))
}

/// Resolve only callees named in a produced value. Their own results remain demand-driven.
fn frame_callees<C>(
    request: CheckerUnitView<'_, C>,
    contracts: &CheckedDependencyContracts,
) -> crate::CheckerQueryResult<
    BTreeMap<bray_symbols::CapturedCallable, bray_bound_tree::BoundDeferredCallable>,
    C::UpstreamError,
>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let mut callees = BTreeMap::new();
    let values = request.semantic_values();

    let bindings = contracts
        .calls()
        .values()
        .flat_map(|call| {
            call.captured_values().iter().flat_map(|row| row.bindings.iter()).chain(
                [Some(call.reports()), call.deferred_reports()]
                    .into_iter()
                    .flatten()
                    .flat_map(|reports| reports.failures().into_iter().flatten())
                    .flat_map(|row| row.writes.iter()),
            )
        })
        .chain(contracts.lifecycle_dependencies().values().flat_map(|contract| {
            contract.captured_values().iter().flat_map(|row| row.bindings.iter()).chain(
                contract
                    .failure_outcomes()
                    .into_iter()
                    .flatten()
                    .flat_map(|row| row.writes.iter()),
            )
        }));

    for callee in bindings.flat_map(|(_, value)| value.callees()) {
        if callees.contains_key(callee) {
            continue;
        }

        let instance = values.callable_instance_data(callee.instance);

        let (instance, contextual_self) = match callee.requirement {
            Some(requirement)
                if bray_symbols::TraitCallableMemberSymbolId::try_from_any(instance.definition().symbol())
                    .is_some() =>
            {
                let witnesses = callee.dispatch.iter().chain(&*callee.witnesses).copied().collect::<Vec<_>>();

                let Some((selected, context, _)) =
                    request.context().witness_callable(callee.instance, requirement, &witnesses)?
                else {
                    continue;
                };

                (selected, Some((context, requirement.subject())))
            }
            _ => (*instance, None),
        };

        let summary = request.callable_result_dependencies(instance.definition().callable_symbol())?;

        let summary = super::witness::instantiate_template(
            request,
            summary,
            super::parameters::ResultKey {
                callable: instance,
                contextual_self,
                output: bray_symbols::DependencyCallOutput::Value,
            },
        )?;

        let selected_type = values.type_data(callee.signature);

        let bray_symbols::TypeData::Callable(signature) = selected_type else {
            panic!("a carried selection retains its checked callable signature");
        };

        let execution = signature
            .dependency_contracts()
            .deferred_execution()
            .map(|contract| values.shared_dependency_contract_template_data(contract));

        use bray_symbols::DependencySubjectRoot;

        let captures = callee
            .receiver
            .map(|ty| (DependencySubjectRoot::Receiver, ty))
            .into_iter()
            .chain(signature.parameters().iter().enumerate().map(|(index, parameter)| {
                let ordinal =
                    bray_symbols::SymbolOrdinal::new(u32::try_from(index).expect("checked parameter ordinal fits"));

                (DependencySubjectRoot::Parameter(ordinal), parameter.ty())
            }))
            .collect::<Vec<_>>();

        let (capture_cleanup, result_cleanup) =
            super::cleanup::prepare_future_effects(request, captures.iter().copied(), signature.result())?;

        let execution_subjects = execution.iter().flat_map(|contract| contract.requirement_subjects());

        let cleanup = capture_cleanup.iter().chain(&result_cleanup);

        let storage =
            super::prepare_call_storage(request, &summary, cleanup, execution_subjects, [], None, |subject| {
                let root = subject.subject_root();

                let ty = match root {
                    DependencySubjectRoot::Receiver => callee.receiver,
                    DependencySubjectRoot::Parameter(ordinal) => ordinal
                        .to_index()
                        .and_then(|index| signature.parameters().get(index))
                        .map(|parameter| parameter.ty()),
                    DependencySubjectRoot::Result => Some(signature.result()),
                    root => crate::storage::static_subject_type(request, root)?,
                };

                match ty {
                    Some(ty) => super::reference_subject_path(request, subject, ty),
                    None => Ok(None),
                }
            })?;

        callees.insert(
            callee.clone(),
            bray_bound_tree::BoundDeferredCallable {
                instance,
                storage,
                capture_types: captures.iter().map(|(_, ty)| *ty).collect(),
                capture_cleanup: capture_cleanup.into(),
                result_cleanup: result_cleanup.into(),
                summary,
                execution,
                hook: request
                    .implementation_hook(instance.definition().symbol())?
                    .filter(|resolution| resolution.is_available())
                    .map(|resolution| resolution.hook()),
            },
        );
    }

    Ok(callees)
}
