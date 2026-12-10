use bray_bound_tree::{
    BoundCallDependencyContracts, BoundCallableTarget, BoundDependencyContract, BoundExpressionId,
    DependencyContractInstantiationError, StoragePlan,
};
use bray_symbols::{
    BorrowKind, CallableDependencyContracts, CallableInstanceData, CallableSignatureQuery,
    DependencyContractTemplateData, DependencyRequirement, DependencyRequirementKind, DependencySubject,
    DependencySubjectRoot, SymbolQueryRequest, TypeData, TypeExpressionTemplate,
};

use super::instantiation::{CallInstantiationContext, expression_access};
use crate::dependency::implementation::implementation_dependency_source;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

pub(super) type ContractInstantiationResult<T, Upstream> =
    Result<T, DependencyContractInstantiationError<CheckerQueryError<Upstream>>>;

pub(crate) fn selected_call_contracts<C>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    expression: BoundExpressionId,
    selection: &bray_bound_tree::SemanticSelection,
    values: &crate::dependency::ValueInputs,
) -> ContractInstantiationResult<(BoundCallDependencyContracts, Vec<DependencySubjectRoot>), C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let bray_bound_tree::SemanticSelection::Call(call) = selection else {
        panic!("call contract construction retains its selected callable");
    };

    let contract_target = call
        .resolution()
        .anonymous_body()
        .map_or(call.target(), |(_, ty)| BoundCallableTarget::Indirect(ty));

    let (contracts, input_count) = callable_dependency_contracts(request, contract_target)
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let contracts = callable_dependencies_for_implementation(request, contracts, call.implementation_hook())
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let mut context = CallInstantiationContext::new(request, storage, expression, call);

    let instantiated = instantiate_callable_contracts(request, contracts, &mut context)?;

    let template = crate::dependency::callee_result_template(request, call, |callable| {
        request.callable_result_dependencies(callable)
    })
    .map_err(DependencyContractInstantiationError::Resolution)?;

    let mut result_context = CallInstantiationContext::new(request, storage, expression, call);

    result_context.set_result_values(values);

    // The frame and completed value share immutable metadata, but retain different inputs.
    let immediate = crate::dependency::invocation_result_template(call, template.clone());

    let concrete = DependencyContractTemplateData::new(concrete_requirements(immediate.requirements()));

    let mut result = BoundDependencyContract::try_instantiate(&concrete, &mut result_context)?;

    if crate::dependency::opaque_result(call)
        && let Some(bray_bound_tree::BoundExpression::Call(bound)) = request.view().expression(expression)
        && let Some(access) = expression_access(storage, bound.callee())
    {
        result = BoundDependencyContract::new(result.requirements().iter().cloned().chain([
            bray_bound_tree::BoundDependencyRequirement::Direct {
                subject: bray_bound_tree::BoundDependencySubject::StorageAccess(access),
                kind: bray_bound_tree::BoundDependencyRequirementKind::ValueDependencies,
            },
        ]));
    }

    let recursive = super::super::witness::recursive_call_result(request, call)
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let reports = instantiate_reports(&template, recursive.as_ref(), &mut result_context)?;

    let instantiated = if matches!(call.resolution().result(), bray_bound_tree::BoundCallResult::LazyFuture(_)) {
        let concrete = DependencyContractTemplateData::new(concrete_requirements(template.requirements()));

        let completed = BoundDependencyContract::try_instantiate(&concrete, &mut result_context)?;

        instantiated.with_deferred_result(completed).with_deferred_reports(reports)
    } else {
        instantiated.with_reports(reports)
    };

    // Escape classification expands dependency roots, not effects or execution.
    let expanded = crate::dependency::defaults::expand_result_defaults(request, selection, &immediate)
        .map_err(DependencyContractInstantiationError::Resolution)?;

    Ok((
        super::references::with_references(
            request,
            expression,
            call,
            instantiated.with_result(result).with_input_count(input_count),
            &template,
        )
        .map_err(DependencyContractInstantiationError::Resolution)?,
        expanded.escaping_evaluation_inputs,
    ))
}

fn callable_dependencies_for_implementation<C>(
    request: CheckerUnitView<'_, C>,
    contracts: CallableDependencyContracts,
    implementation: Option<bray_compiler_known::ImplementationHook>,
) -> Result<CallableDependencyContracts, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(implementation) = implementation else {
        return Ok(contracts);
    };

    let Some((root, authority)) = implementation_dependency_source(implementation) else {
        return Ok(contracts);
    };

    let existing = request
        .semantic_values()
        .dependency_contract_template_data(contracts.invocation());

    let source = || DependencySubject::root(root);

    let mut dependencies = vec![DependencyRequirement::direct(
        source(),
        DependencyRequirementKind::StorageAlive,
    )];

    if let Some(kind) = authority {
        dependencies.push(DependencyRequirement::direct(
            source(),
            DependencyRequirementKind::StorageInitialized,
        ));

        dependencies.push(DependencyRequirement::direct(
            source(),
            DependencyRequirementKind::BorrowCapabilityActive(kind),
        ));

        if kind == BorrowKind::Mutable {
            dependencies.push(DependencyRequirement::direct(
                source(),
                DependencyRequirementKind::ExclusiveMutationAuthority,
            ));
        }
    }

    let invocation = request
        .semantic_values()
        .intern_dependency_contract_template(DependencyContractTemplateData::new(
            existing.requirements().iter().cloned().chain(dependencies),
        )).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in callable_dependencies_for_implementation: {error:?}"));

    Ok(match contracts.deferred_execution() {
        Some(deferred) => CallableDependencyContracts::asynchronous(invocation, deferred),
        None => CallableDependencyContracts::synchronous(invocation),
    })
}

pub(crate) fn selected_implicit_contracts<C>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    selection: &bray_bound_tree::SemanticSelection,
    occurrence: bray_bound_tree::BoundExecutionSite,
    values: &crate::dependency::ValueInputs,
) -> Result<BoundCallDependencyContracts, DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    use bray_bound_tree::{BoundExecutionSite as Site, SemanticSelection};

    let input = storage
        .implicit_input_plan(occurrence)
        .expect("implicit invocation retains its sole input");

    let (callable, root, result, result_type, source_expression, source_site) = match (selection, occurrence) {
        (SemanticSelection::Iteration(iteration), Site::Iterate(_)) => {
            let result = storage.invocation_result(occurrence).expect("iterate owns its cursor result");

            (
                iteration.iterate(),
                DependencySubjectRoot::Receiver,
                Some(result),
                iteration.cursor_type(),
                Some(iteration.source()),
                iteration.source().into(),
            )
        }
        (SemanticSelection::Iteration(iteration), Site::Next(expression)) => {
            let result = storage.invocation_result(occurrence).expect("next owns its nullable result");
            let ty = storage.access(result).expect("next retains its result access").reached_type();

            (
                iteration.next(),
                DependencySubjectRoot::Receiver,
                Some(result),
                ty,
                None,
                Site::Iterate(expression),
            )
        }
        (SemanticSelection::ScopedUse(scoped), Site::ScopedEnter(_)) => (
            scoped.enter().0,
            DependencySubjectRoot::Receiver,
            Some(
                storage
                    .invocation_result(occurrence)
                    .expect("scoped entry retains its raw result"),
            ),
            scoped.enter_result().completion_type(),
            Some(scoped.initializer()),
            scoped.initializer().into(),
        ),
        (SemanticSelection::ScopedUse(scoped), Site::ScopedExit(expression)) => (
            scoped.exit().0,
            DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0)),
            storage.invocation_result(occurrence),
            scoped.exit_result().completion_type(),
            None,
            Site::ScopedEnter(expression),
        ),
        _ => panic!("implicit contract has its selected protocol invocation: {occurrence:?}"),
    };

    let mut instantiated = instantiate_hidden_call(request, storage, callable, (root, input.access()), result)?;

    let template = request
        .callable_result_dependencies(callable.definition().callable_symbol())
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let template = crate::dependency::returned::resolved_result_template(request, Some(callable), template, None)
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let mut context =
        CallInstantiationContext::hidden(request, storage, (root, input.access()), result, source_expression);

    context.set_result_values(values);

    let concrete = DependencyContractTemplateData::new(concrete_requirements(template.requirements()));

    instantiated = instantiated
        .with_result(BoundDependencyContract::try_instantiate(&concrete, &mut context)?)
        .with_reports(instantiate_reports(&template, None, &mut context)?);

    let ty = crate::storage::implicit_input_type(request.semantic_values(), storage, input);

    let retained = super::references::result_retains_inputs(request, occurrence, &template)
        .then(|| std::collections::BTreeSet::from([source_site]));

    super::references::with_hidden_references(request, root, ty, result_type, instantiated, &template, retained)
        .map_err(DependencyContractInstantiationError::Resolution)
}

pub(super) fn instantiate_reports<C: CheckerRequestContext + ?Sized>(
    template: &DependencyContractTemplateData,
    recursive: Option<&DependencyContractTemplateData>,
    context: &mut CallInstantiationContext<'_, C>,
) -> Result<bray_bound_tree::BoundCallReports, DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
{
    // Storage is checked against the current approximation. Exported equations
    // keep recursive calls abstract so iteration does not inline growing types,
    // and a recursive call's report is one part, since it cannot name the paths
    // of its own body.
    let mut instantiate = |report: &[bray_symbols::ReportRequirement],
                           recursive: Option<&std::sync::Arc<[DependencyRequirement]>>| {
        let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();

        for item in report {
            let guard = item.guard.filter(|_| recursive.is_none());

            groups.entry(guard).or_default().push(item.requirement.clone());
        }

        let parts = groups
            .into_iter()
            .map(|(guard, requirements)| {
                let concrete = DependencyContractTemplateData::new(concrete_requirements(&requirements));
                let storage = BoundDependencyContract::try_instantiate(&concrete, context)?;
                let requirements = recursive.map_or_else(|| requirements.into(), std::sync::Arc::clone);

                Ok(bray_bound_tree::BoundCallReportPart { guard, requirements, storage })
            })
            .collect::<Result<Vec<_>, DependencyContractInstantiationError<_>>>()?;

        Ok(bray_bound_tree::BoundCallReport::new(parts))
    };

    let recursive_completion = recursive.and_then(DependencyContractTemplateData::completion_reports);

    let completed = template
        .captured_values()
        .iter()
        .map(|row| {
            row.report
                .as_ref()
                .map(|report| instantiate(report, recursive_completion.as_ref()))
                .transpose()
        })
        .collect::<Result<_, DependencyContractInstantiationError<_>>>()?;

    let mut payloads = std::collections::BTreeMap::new();

    let recursive_value =
        recursive.map(|template| template.output_requirements(bray_symbols::DependencyCallOutput::Value));

    for (index, row) in template.captured_values().iter().enumerate() {
        for payload in &*row.report_payloads {
            // A recursive result equation bounds its explicit payloads without growing
            // their generic requirements at every recursive instantiation.
            let report = instantiate(&payload.requirements, recursive_value.as_ref())?;

            payloads.insert((index, payload.destination.clone()), report);
        }
    }

    let recursive_abnormal = recursive.and_then(DependencyContractTemplateData::abnormal_reports);

    let failures = template
        .failure_outcomes()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let report = row
                        .report
                        .as_ref()
                        .map(|report| instantiate(report, recursive_abnormal.as_ref()))
                        .transpose()?;

                    Ok(bray_symbols::CapturedFailureOutcome {
                        kind: row.kind,
                        guard: row.guard,
                        effects: row.effects.clone(),
                        cell_changes: row.cell_changes.clone(),
                        writes: row.writes.clone(),
                        references: row.references.clone(),
                        stored_values: row.stored_values.clone(),
                        report,
                    })
                })
                .collect::<Result<_, DependencyContractInstantiationError<_>>>()
        })
        .transpose()?;

    Ok(bray_bound_tree::BoundCallReports::new(completed, payloads, failures))
}

pub(super) fn concrete_requirements(requirements: &[DependencyRequirement]) -> Vec<DependencyRequirement> {
    requirements
        .iter()
        .flat_map(|requirement| match requirement {
            DependencyRequirement::CleanupDependencies { requirements, .. } => concrete_requirements(requirements),
            // Contracts own their lists and share immutable subject paths.
            DependencyRequirement::Direct { .. } => vec![requirement.clone()],
            DependencyRequirement::Guarded(guarded) => vec![DependencyRequirement::guarded(
                guarded.guard().clone(),
                concrete_requirements(guarded.requirements()),
            )],
            DependencyRequirement::ResultCall { .. }
            | DependencyRequirement::FixedPoint { .. }
            | DependencyRequirement::SynchronousCleanup(_)
            | DependencyRequirement::SynchronousInputCleanup { .. }
            | DependencyRequirement::FinalizerBodyCleanup(_)
            | DependencyRequirement::DefaultCleanup { .. }
            | DependencyRequirement::Variable { .. } => Vec::new(),
        })
        .collect()
}

pub(crate) fn cleanup_report_contract<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    access: bray_bound_tree::StorageAccessId,
    receiver: Option<&bray_bound_tree::StoragePath>,
    requirements: &[DependencyRequirement],
) -> Result<BoundDependencyContract, CheckerQueryError<C::UpstreamError>> {
    let template = DependencyContractTemplateData::new(concrete_requirements(requirements));

    let projection = receiver.map(|receiver| {
        let access = storage
            .logical_path(access)
            .expect("a selected cleanup part has an owning storage path");

        assert!(
            access.contains(receiver),
            "cleanup part belongs to its owning access: {access:?}, {receiver:?}"
        );

        &receiver.projections[access.projections.len()..]
    });

    let mut context =
        CallInstantiationContext::hidden(request, storage, (DependencySubjectRoot::Receiver, access), None, None)
            .with_hidden_projection(projection);

    BoundDependencyContract::try_instantiate(&template, &mut context).map_err(|error| match error {
        DependencyContractInstantiationError::Resolution(error) => error,
        DependencyContractInstantiationError::ForeignUnit => {
            panic!("cleanup report receiver {access:?} belongs to the checked unit")
        }
        DependencyContractInstantiationError::UnresolvedWitness => {
            panic!("cleanup report receiver {access:?} has a resolved dependency contract")
        }
    })
}

fn instantiate_hidden_call<C>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    callable: CallableInstanceData,
    input: (DependencySubjectRoot, bray_bound_tree::StorageAccessId),
    result: Option<bray_bound_tree::StorageAccessId>,
) -> Result<BoundCallDependencyContracts, DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let (contracts, input_count) = callable_dependency_contracts(request, BoundCallableTarget::Declaration(callable))
        .map_err(DependencyContractInstantiationError::Resolution)?;

    let mut context = CallInstantiationContext::hidden(request, storage, input, result, None);

    Ok(instantiate_callable_contracts(request, contracts, &mut context)?.with_input_count(input_count))
}

fn instantiate_callable_contracts<C>(
    request: CheckerUnitView<'_, C>,
    contracts: CallableDependencyContracts,
    context: &mut CallInstantiationContext<'_, C>,
) -> Result<BoundCallDependencyContracts, DependencyContractInstantiationError<CheckerQueryError<C::UpstreamError>>>
where
    C: CheckerRequestContext + ?Sized,
{
    let invocation = request
        .semantic_values()
        .dependency_contract_template_data(contracts.invocation());

    let invocation = BoundDependencyContract::try_instantiate(invocation, context)?;

    let deferred_template = contracts
        .deferred_execution()
        .map(|deferred| request.semantic_values().shared_dependency_contract_template_data(deferred));

    let deferred = deferred_template
        .as_ref()
        .map(|deferred| {
            context.begin_deferred_execution();

            BoundDependencyContract::try_instantiate(deferred, context)
        })
        .transpose()?;

    Ok(
        BoundCallDependencyContracts::new(invocation, BoundDependencyContract::new([]), deferred)
            .with_deferred_template(deferred_template),
    )
}

fn callable_dependency_contracts<C>(
    request: CheckerUnitView<'_, C>,
    target: BoundCallableTarget,
) -> Result<(CallableDependencyContracts, usize), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    match target {
        BoundCallableTarget::Declaration(instance) | BoundCallableTarget::TraitView { member: instance, .. } => {
            let signature = request.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                instance.definition().callable_symbol(),
            ))?;

            let dependencies = callable_type_dependencies(request, signature.value().callable_type())?;

            let invocation = request
                .semantic_values()
                .substitute_dependency_contract(dependencies.invocation(), instance.substitution()).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in callable_dependency_contracts: {error:?}"));

            let deferred = dependencies
                .deferred_execution()
                .map(|contract| {
                    request
                        .semantic_values()
                        .substitute_dependency_contract(contract, instance.substitution())
                })
                .transpose().unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in callable_dependency_contracts: {error:?}"));

            Ok((
                match deferred {
                    Some(deferred) => CallableDependencyContracts::asynchronous(invocation, deferred),
                    None => CallableDependencyContracts::synchronous(invocation),
                },
                signature.value().parameters().len() + usize::from(signature.value().receiver().is_some()),
            ))
        }
        BoundCallableTarget::Indirect(ty) => {
            let data = request.semantic_values().type_data(ty);

            let TypeData::Callable(callable) = data else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in callable_dependency_contracts"
                );
            };

            Ok((callable.dependency_contracts(), callable.parameters().len()))
        }
        BoundCallableTarget::Anonymous(_) => {
            panic!("anonymous callable dependency contracts require their selected type")
        }
        BoundCallableTarget::Predicate(_) => Ok((
            request
                .semantic_values()
                .empty_dependency_contract_template()
                .map(CallableDependencyContracts::synchronous)
                .unwrap_or_else(|error| {
                    panic!("callable_dependency_contracts must satisfy its checked construction contract: {error:?}")
                }),
            0,
        )),
    }
}

fn callable_type_dependencies<C>(
    request: CheckerUnitView<'_, C>,
    callable: &TypeExpressionTemplate,
) -> Result<CallableDependencyContracts, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    match callable {
        TypeExpressionTemplate::Callable(callable) => Ok(callable.dependencies()),
        TypeExpressionTemplate::Resolved(ty) => {
            let data = request.semantic_values().type_data(*ty);

            let TypeData::Callable(callable) = data else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in callable_type_dependencies"
                );
            };

            Ok(callable.dependency_contracts())
        }
        TypeExpressionTemplate::CallableContract { target, .. } => callable_type_dependencies(request, target),
        TypeExpressionTemplate::Named { .. }
        | TypeExpressionTemplate::TypeValuedMemberProjection { .. }
        | TypeExpressionTemplate::Tuple(_)
        | TypeExpressionTemplate::Array { .. }
        | TypeExpressionTemplate::FlexibleArray(_)
        | TypeExpressionTemplate::Slice(_)
        | TypeExpressionTemplate::Nullable(_)
        | TypeExpressionTemplate::Borrow { .. }
        | TypeExpressionTemplate::TraitView(_)
        | TypeExpressionTemplate::OwnedIndirection { .. } => {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in callable_type_dependencies"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        BorrowCapabilityOrigin, BoundCallResult, BoundCallableTarget, BoundDependencyContract, BoundDependencyGuard,
        BoundDependencyRequirement, BoundDependencyRequirementKind, BoundDependencySubject, BoundErrorExpression,
        BoundExpression, BoundFutureConstruction, BoundResolvedCall, BoundUnitId, PlannedBorrowCapability,
        SelectedArgument, SelectedCall, StorageAccess, StorageAccessId, StorageAccessRoot, StorageIdentity,
        StorageIdentityId, StoragePlanBuilder, StorageProjection,
    };
    use bray_compiler_known::ImplementationHook;
    use bray_symbols::{
        BorrowKind, CallableAbi, CallableConstness, CallableDependencyContracts, CallableTrust, CallableTypeData,
        DependencyContractTemplateData, DependencyGuard, DependencyProjection, DependencyRequirement,
        DependencyRequirementKind, DependencySubject, DependencySubjectRoot, SymbolOrdinal, TypeData, TypeId,
    };

    use super::{
        BoundCallDependencyContracts, callable_dependencies_for_implementation, instantiate_callable_contracts,
        selected_call_contracts,
    };
    use crate::CheckerUnitView;
    use crate::dependency::call::instantiation::CallInstantiationContext;
    use crate::test_support::{
        TestCheckerContext, callable_entry, empty_callable_phase_behaviors, error_type, expression_unit,
        push_expression, semantic_values,
    };

    #[test]
    fn selected_calls_instantiate_direct_and_guarded_dependency_templates() {
        let unit_id = BoundUnitId::new(29);

        let (unit, argument, call_expression) = expression_pair(unit_id);

        let mut storage = StoragePlanBuilder::new(unit_id, unit.key().kind());

        let (_, source_access) =
            push_direct_storage(&mut storage, StorageIdentity::Temporary(argument), unit.key().source());

        let (identity, argument_access) = push_staged_input(
            &mut storage,
            call_expression,
            0,
            argument,
            source_access,
            error_type(),
            unit.key().source(),
            None,
        );

        let nullable_value_access = storage
            .push_access(StorageAccess::new(
                StorageAccessRoot::Storage(identity),
                [StorageProjection::NullableValue],
                error_type(),
                unit.key().source(),
                false,
            ))
            .unwrap_or_else(|error| panic!("test nullable access must build: {error:?}"));

        let storage = storage.finish();

        let parameter = DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)));

        let nullable_value = DependencySubject::new(parameter.subject_root(), [DependencyProjection::NullableValue]);

        let template = semantic_values()
            .intern_dependency_contract_template(DependencyContractTemplateData::new([
                DependencyRequirement::direct(parameter.clone(), DependencyRequirementKind::StorageAlive),
                DependencyRequirement::guarded(
                    DependencyGuard::NullablePresent(parameter),
                    [DependencyRequirement::direct(
                        nullable_value,
                        DependencyRequirementKind::StorageInitialized,
                    )],
                ),
            ]))
            .unwrap_or_else(|error| panic!("test dependency template must intern: {error:?}"));

        let callable_type = indirect_callable_type(CallableDependencyContracts::synchronous(template));

        let call = selected_indirect_call(
            callable_type,
            [argument],
            BoundCallResult::Immediate(error_type()),
            error_type(),
            None,
        );

        let contracts = selected_contracts(&unit, &storage, call_expression, &call);
        let contract = contracts.invocation();

        assert_storage_requirement(contract, argument_access, BoundDependencyRequirementKind::StorageAlive);

        assert!(contract.requirements().iter().any(|requirement| {
            matches!(
                requirement,
                BoundDependencyRequirement::Guarded(guarded)
                    if guarded.guard()
                        == BoundDependencyGuard::NullablePresent(argument_access)
                        && guarded.requirements().iter().any(|nested| {
                            matches!(
                                nested,
                                BoundDependencyRequirement::Direct {
                                    subject: BoundDependencySubject::StorageAccess(access),
                                    kind: BoundDependencyRequirementKind::StorageInitialized,
                                } if *access == nullable_value_access
                            )
                        })
            )
        }));
    }

    #[test]
    fn borrowed_text_results_retain_their_source_dependency() {
        assert_result_source_dependency(ImplementationHook::StringUtf8);
    }

    #[test]
    fn trusted_raw_borrows_retain_owner_and_capability_dependencies() {
        assert_result_source_dependency(ImplementationHook::BorrowFrom);
        assert_result_source_dependency(ImplementationHook::BorrowMutFrom);
    }

    #[test]
    fn callable_address_conversions_retain_their_source_dependency() {
        assert_result_source_dependency(ImplementationHook::CallableFromPointer);
        assert_result_source_dependency(ImplementationHook::PointerFromCallable);
    }

    #[test]
    fn storage_views_and_pointer_transforms_retain_source_dependencies() {
        for hook in [
            ImplementationHook::RawBufferInitializedSlice,
            ImplementationHook::RawBufferInitializedSliceMut,
            ImplementationHook::RawPointerOffset,
            ImplementationHook::RawPointerByteOffset,
            ImplementationHook::RawPointerReinterpret,
        ] {
            assert_result_source_dependency(hook);
        }
    }

    #[test]
    fn native_thread_start_retains_its_explicit_state() {
        let unit_id = BoundUnitId::new(33);

        let (unit, _, _) = expression_pair(unit_id);

        let context = TestCheckerContext::new(false);
        let semantic_context = callable_entry(unit.key());

        let request = CheckerUnitView::new(&unit, &semantic_context, &context);

        let empty = request
            .semantic_values()
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| panic!("empty dependency template must intern: {error:?}"));

        let contracts = callable_dependencies_for_implementation(
            request,
            CallableDependencyContracts::synchronous(empty),
            Some(ImplementationHook::NativeThreadStart),
        )
        .unwrap_or_else(|error| panic!("native thread dependency must build: {error:?}"));

        let contract = request
            .semantic_values()
            .dependency_contract_template_data(contracts.invocation());

        assert_eq!(
            contract.requirements(),
            &[DependencyRequirement::direct(
                DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(1))),
                DependencyRequirementKind::StorageAlive,
            )]
        );
    }

    #[test]
    fn deferred_argument_dependencies_follow_transferred_storage() {
        let unit_id = BoundUnitId::new(32);

        let (unit, argument, call_expression) = expression_pair(unit_id);

        let values = semantic_values();

        let empty = values
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| panic!("empty dependency template must intern: {error:?}"));

        let deferred = values
            .intern_dependency_contract_template(DependencyContractTemplateData::new([DependencyRequirement::direct(
                DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0))),
                DependencyRequirementKind::StorageInitialized,
            )]))
            .unwrap_or_else(|error| panic!("deferred dependency template must intern: {error:?}"));

        let borrowed_type = values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: error_type() })
            .unwrap_or_else(|error| panic!("borrowed test type must intern: {error:?}"));

        for (target_type, reborrow) in [
            (error_type(), None),
            (borrowed_type, Some(BorrowKind::Shared)),
            (borrowed_type, None),
        ] {
            let mut storage = StoragePlanBuilder::new(unit_id, unit.key().kind());

            let (_, argument_access) =
                push_direct_storage(&mut storage, StorageIdentity::Temporary(argument), unit.key().source());

            let (_, future_access) =
                push_direct_storage(&mut storage, StorageIdentity::Temporary(call_expression), unit.key().source());

            let capability = reborrow.map(|kind| {
                let capability = storage
                    .push_borrow_capability(PlannedBorrowCapability::new(
                        BorrowCapabilityOrigin::Operation(argument.into()),
                        kind,
                        argument_access,
                        None,
                        unit.key().source(),
                        false,
                    ))
                    .expect("fixture deferred reborrow retains its actual caller-owned source");

                (capability, kind)
            });

            let (_, staged_access) = push_staged_input(
                &mut storage,
                call_expression,
                0,
                argument,
                argument_access,
                target_type,
                unit.key().source(),
                capability,
            );

            let storage = storage.finish();

            let expected_access = if reborrow.is_some() {
                staged_access
            } else {
                future_access
            };

            let callable_type = indirect_callable_type(CallableDependencyContracts::asynchronous(empty, deferred));

            let call = selected_indirect_call(
                callable_type,
                [argument],
                BoundCallResult::LazyFuture(BoundFutureConstruction::new(error_type(), error_type())),
                target_type,
                reborrow,
            );

            let contracts = selected_contracts(&unit, &storage, call_expression, &call);

            let contract = contracts
                .deferred()
                .unwrap_or_else(|| panic!("asynchronous call must retain a deferred contract"));

            assert_eq!(
                contract.requirements(),
                &[BoundDependencyRequirement::Direct {
                    subject: BoundDependencySubject::StorageAccess(expected_access),
                    kind: BoundDependencyRequirementKind::StorageInitialized,
                }]
            );
        }
    }

    fn assert_result_source_dependency(implementation: ImplementationHook) {
        let unit_id = BoundUnitId::new(31);

        let (unit, expressions) = expression_unit(unit_id, |tree, origin| {
            (0..3)
                .map(|_| push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))))
                .collect()
        });

        let [argument, pointer, call_expression] = expressions.as_slice() else {
            panic!("raw-view fixture has an owner, pointer and call");
        };

        let (argument, pointer, call_expression) = (*argument, *pointer, *call_expression);

        let raw_view = matches!(
            implementation,
            ImplementationHook::BorrowFrom | ImplementationHook::BorrowMutFrom
        );

        let mut storage = StoragePlanBuilder::new(unit_id, unit.key().kind());

        let (argument_identity, argument_access) =
            push_direct_storage(&mut storage, StorageIdentity::Temporary(argument), unit.key().source());

        let capability_kind = match implementation {
            ImplementationHook::BorrowFrom
            | ImplementationHook::AddressOf
            | ImplementationHook::UninitPointer
            | ImplementationHook::RawBufferPointer
            | ImplementationHook::RawBufferInitializedSlice
            | ImplementationHook::RawBufferSparePointer => Some(BorrowKind::Shared),
            ImplementationHook::BorrowMutFrom
            | ImplementationHook::AddressOfMut
            | ImplementationHook::UninitPointerMut
            | ImplementationHook::RawBufferInitializedSliceMut => Some(BorrowKind::Mutable),
            _ => None,
        };

        let capability = capability_kind.map(|kind| {
            let equivalent_access = storage
                .push_access(StorageAccess::new(
                    StorageAccessRoot::Storage(argument_identity),
                    [],
                    error_type(),
                    unit.key().source(),
                    false,
                ))
                .unwrap_or_else(|error| panic!("equivalent owner access must build: {error:?}"));

            let id = storage
                .push_borrow_capability(PlannedBorrowCapability::new(
                    BorrowCapabilityOrigin::Operation((argument).into()),
                    kind,
                    equivalent_access,
                    None,
                    unit.key().source(),
                    false,
                ))
                .unwrap_or_else(|error| panic!("owner borrow capability must build: {error:?}"));

            (id, kind)
        });

        let empty = semantic_values()
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| panic!("empty dependency template must intern: {error:?}"));

        let callable_type = indirect_callable_type(CallableDependencyContracts::synchronous(empty));

        let call = selected_indirect_call(
            callable_type,
            std::iter::once(argument).chain(raw_view.then_some(pointer)),
            BoundCallResult::Immediate(error_type()),
            error_type(),
            None,
        )
        .with_implementation_hook(Some(implementation));

        let (_, staged_access) = push_staged_input(
            &mut storage,
            call_expression,
            0,
            argument,
            argument_access,
            error_type(),
            unit.key().source(),
            capability,
        );

        if raw_view {
            let (_, pointer_access) =
                push_direct_storage(&mut storage, StorageIdentity::Temporary(pointer), unit.key().source());

            push_staged_input(
                &mut storage,
                call_expression,
                1,
                pointer,
                pointer_access,
                error_type(),
                unit.key().source(),
                None,
            );
        }

        let storage = storage.finish();

        let contracts = selected_contracts(&unit, &storage, call_expression, &call);
        let contract = contracts.invocation();

        assert_storage_requirement(contract, staged_access, BoundDependencyRequirementKind::StorageAlive);

        if let Some((capability, expected)) = capability {
            assert!(contract.requirements().iter().any(|requirement| {
                matches!(
                    requirement,
                    BoundDependencyRequirement::Direct {
                        subject: BoundDependencySubject::StorageAccess(access),
                        kind: BoundDependencyRequirementKind::StorageInitialized,
                    } if *access == staged_access
                )
            }));

            assert!(contract.requirements().iter().any(|requirement| {
                matches!(
                    requirement,
                    BoundDependencyRequirement::Direct {
                        subject: BoundDependencySubject::StorageAccess(actual),
                        kind: BoundDependencyRequirementKind::BorrowCapabilityActive(kind),
                    } if *actual == staged_access && *kind == expected
                )
            }));

            assert!(
                storage
                    .occurrence_plans(bray_bound_tree::BoundExecutionSite::CallInput {
                        expression: call_expression,
                        ordinal: SymbolOrdinal::new(0),
                    })
                    .any(|plan| storage
                        .access(plan.access())
                        .and_then(|access| access.root().borrow_capability())
                        == Some(capability)),
                "staging must retain the original source loan, not manufacture private authority"
            );
        }

        if capability_kind == Some(BorrowKind::Mutable) {
            assert!(contract.requirements().iter().any(|requirement| {
                matches!(
                    requirement,
                    BoundDependencyRequirement::Direct {
                        subject: BoundDependencySubject::StorageAccess(access),
                        kind: BoundDependencyRequirementKind::ExclusiveMutationAuthority,
                    } if *access == staged_access
                )
            }));
        }
    }

    #[test]
    fn hidden_iteration_calls_instantiate_receiver_and_result_dependencies() {
        let unit_id = BoundUnitId::new(30);

        let (unit, source, iteration) = expression_pair(unit_id);

        let mut storage = StoragePlanBuilder::new(unit_id, unit.key().kind());

        let (_, source_access) =
            push_direct_storage(&mut storage, StorageIdentity::Temporary(source), unit.key().source());

        let (_, cursor_access) = push_direct_storage(
            &mut storage,
            StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::Iterate(iteration)),
            unit.key().source(),
        );

        let storage = storage.finish();

        let template = semantic_values()
            .intern_dependency_contract_template(DependencyContractTemplateData::new([
                DependencyRequirement::direct(
                    DependencySubject::root(DependencySubjectRoot::Receiver),
                    DependencyRequirementKind::StorageAlive,
                ),
                DependencyRequirement::direct(
                    DependencySubject::root(DependencySubjectRoot::Result),
                    DependencyRequirementKind::StorageInitialized,
                ),
            ]))
            .unwrap_or_else(|error| panic!("test dependency template must intern: {error:?}"));

        let context = TestCheckerContext::new(false);
        let semantic_context = callable_entry(unit.key());

        let request = CheckerUnitView::new(&unit, &semantic_context, &context);

        let mut context = CallInstantiationContext::hidden(
            request,
            &storage,
            (DependencySubjectRoot::Receiver, source_access),
            Some(cursor_access),
            None,
        );

        let contracts =
            instantiate_callable_contracts(request, CallableDependencyContracts::synchronous(template), &mut context)
                .unwrap_or_else(|error| panic!("hidden call contract must instantiate: {error:?}"));

        let contract = contracts.invocation();

        assert_storage_requirement(contract, source_access, BoundDependencyRequirementKind::StorageAlive);

        assert!(contract.requirements().iter().any(|requirement| {
            matches!(
                requirement,
                BoundDependencyRequirement::Direct {
                    subject: BoundDependencySubject::StorageAccess(access),
                    kind: BoundDependencyRequirementKind::StorageInitialized,
                } if *access == cursor_access
            )
        }));
    }

    fn assert_storage_requirement(
        contract: &BoundDependencyContract,
        expected_access: StorageAccessId,
        expected_kind: BoundDependencyRequirementKind,
    ) {
        assert!(contract.requirements().iter().any(|requirement| {
            matches!(
                requirement,
                BoundDependencyRequirement::Direct {
                    subject: BoundDependencySubject::StorageAccess(access),
                    kind,
                } if *access == expected_access && *kind == expected_kind
            ) || matches!(requirement,
                BoundDependencyRequirement::Value { source, path, .. }
                    if *source == expected_access && path.projections().is_empty()
                        && expected_kind == BoundDependencyRequirementKind::ValueDependencies
            )
        }));
    }

    fn expression_pair(
        unit: BoundUnitId,
    ) -> (
        bray_bound_tree::BoundUnit,
        bray_bound_tree::BoundExpressionId,
        bray_bound_tree::BoundExpressionId,
    ) {
        let (unit, expressions) = expression_unit(unit, |tree, origin| {
            (0..2)
                .map(|_| push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))))
                .collect()
        });

        let [first, second] = expressions.as_slice() else {
            panic!("test expression pair must contain two expressions");
        };

        (unit, *first, *second)
    }

    fn indirect_callable_type(contracts: CallableDependencyContracts) -> TypeId {
        semantic_values()
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                error_type(),
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                contracts,
            )))
            .unwrap_or_else(|error| panic!("test callable type must intern: {error:?}"))
    }

    fn selected_indirect_call(
        callable_type: TypeId,
        arguments: impl IntoIterator<Item = bray_bound_tree::BoundExpressionId>,
        result: BoundCallResult,
        target_type: TypeId,
        reborrow: Option<BorrowKind>,
    ) -> SelectedCall {
        SelectedCall::new(
            BoundResolvedCall::new(BoundCallableTarget::Indirect(callable_type), [], result),
            callable_type,
            bray_symbols::CallableConstness::Runtime,
            CallableAbi::Bray,
            empty_callable_phase_behaviors(),
            None,
            arguments
                .into_iter()
                .enumerate()
                .map(|(ordinal, expression)| SelectedArgument::Explicit {
                    expression,
                    parameter: None,
                    ordinal: u32::try_from(ordinal).expect("fixture argument ordinal fits"),
                    reborrow,
                    conversion: bray_bound_tree::SelectedConversion::new(
                        error_type(),
                        target_type,
                        bray_bound_tree::ConversionTarget::Identity,
                    ),
                }),
            [],
        )
    }

    fn selected_contracts(
        unit: &bray_bound_tree::BoundUnit,
        storage: &bray_bound_tree::StoragePlan,
        expression: bray_bound_tree::BoundExpressionId,
        call: &SelectedCall,
    ) -> BoundCallDependencyContracts {
        let context = TestCheckerContext::new(false);
        let semantic_context = callable_entry(unit.key());

        let request = CheckerUnitView::new(unit, &semantic_context, &context);

        selected_call_contracts(
            request,
            storage,
            expression,
            &bray_bound_tree::SemanticSelection::Call(call.clone()),
            &crate::dependency::ValueInputs::default(),
        )
        .unwrap_or_else(|error| panic!("selected call contract must instantiate: {error:?}"))
        .0
    }

    fn push_direct_storage(
        storage: &mut StoragePlanBuilder,
        identity: StorageIdentity,
        source: bray_bound_tree::BoundSourceAnchor,
    ) -> (StorageIdentityId, StorageAccessId) {
        let produced = match identity {
            StorageIdentity::Temporary(expression) => Some(expression),
            _ => None,
        };

        let identity = storage
            .push_identity(identity)
            .unwrap_or_else(|error| panic!("test storage identity must build: {error:?}"));

        storage
            .set_identity_type(identity, error_type())
            .expect("fixture source retains its checked type");

        if let Some(expression) = produced {
            storage
                .set_value_slot(expression, identity)
                .expect("fixture source declares its actual evaluated slot");
        }

        let access = storage
            .push_access(StorageAccess::new(
                StorageAccessRoot::Storage(identity),
                [],
                error_type(),
                source,
                false,
            ))
            .unwrap_or_else(|error| panic!("test storage access must build: {error:?}"));

        (identity, access)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the fixture mirrors each identity, access and loan input of the storage plan it builds, which a struct would only rename at every call site"
    )]
    fn push_staged_input(
        storage: &mut StoragePlanBuilder,
        call: bray_bound_tree::BoundExpressionId,
        ordinal: u32,
        expression: bray_bound_tree::BoundExpressionId,
        source_access: StorageAccessId,
        ty: TypeId,
        source: bray_bound_tree::BoundSourceAnchor,
        capability: Option<(bray_bound_tree::BorrowCapabilityId, BorrowKind)>,
    ) -> (StorageIdentityId, StorageAccessId) {
        let ordinal = SymbolOrdinal::new(ordinal);
        let input = bray_bound_tree::BoundExecutionSite::CallInput { expression: call, ordinal };

        let identity = storage
            .push_identity(StorageIdentity::InvocationInput { expression: call, ordinal })
            .expect("fixture invocation input identity is local");

        storage
            .set_identity_type(identity, ty)
            .expect("fixture input retains its target type");

        storage
            .bind(
                bray_bound_tree::StorageBindingTarget::InvocationInput { expression: call, ordinal },
                bray_bound_tree::StorageBinding::Identity(identity),
            )
            .expect("fixture binds its actual private input");

        let access = storage
            .push_access(StorageAccess::new(StorageAccessRoot::Storage(identity), [], ty, source, false))
            .expect("fixture private input access is local");

        let (purpose, captured) = if let Some((capability, kind)) = capability {
            let reached = storage
                .access(source_access)
                .expect("fixture loan retains its source access")
                .reached_type();

            let loan = storage
                .push_access(StorageAccess::new(
                    StorageAccessRoot::Borrow(capability),
                    [],
                    reached,
                    source,
                    false,
                ))
                .expect("fixture source loan names its actual capability");

            storage
                .plan_occurrence_access(
                    expression.into(),
                    expression,
                    bray_bound_tree::StorageAccessPurpose::Borrow(kind),
                    loan,
                )
                .expect("fixture source establishes its checked loan");

            (bray_bound_tree::StorageAccessPurpose::Read, loan)
        } else {
            (bray_bound_tree::StorageAccessPurpose::ValueTransfer, source_access)
        };

        storage
            .plan_occurrence_access(input, expression, purpose, captured)
            .expect("fixture captures its actual source");

        storage
            .plan_occurrence_access(input, call, bray_bound_tree::StorageAccessPurpose::Initialize, access)
            .expect("fixture input completion initializes its private destination");

        storage
            .plan_occurrence_access(call.into(), call, bray_bound_tree::StorageAccessPurpose::ValueTransfer, access)
            .expect("fixture admission transfers the private input");

        storage
            .consume_value(
                call.into(),
                bray_bound_tree::StorageValueConsumptionPhase::Admission,
                bray_bound_tree::StoragePath::root(identity),
            )
            .expect("fixture admission consumes its produced private handle");

        if capability.is_none()
            && let Some(value) = storage.value_slot(expression)
        {
            storage
                .consume_value(
                    input,
                    bray_bound_tree::StorageValueConsumptionPhase::Completion,
                    bray_bound_tree::StoragePath::root(value),
                )
                .expect("fixture stage consumes its captured evaluated source");
        }

        (identity, access)
    }
}
