use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};
use bray_bound_tree::{BoundCallableTarget, SelectedArgument, SelectedCall};
use bray_symbols::{
    CallableSymbolId, DependencyContractTemplateData, DependencyContractTemplateId,
    DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot,
    SymbolOrdinal,
};

pub(crate) fn parameter_root<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    reference: bray_bound_tree::BoundReferenceTarget,
) -> Option<DependencySubjectRoot> {
    use bray_bound_tree::BoundReferenceTarget;
    use bray_symbols::{AnyLocalSymbolId, AnySymbolId};

    match reference {
        BoundReferenceTarget::Surface(AnySymbolId::CallableParameter(parameter)) => {
            Some(DependencySubjectRoot::Parameter(SymbolOrdinal::new(
                request
                    .symbols()
                    .callable_parameter(parameter)
                    .expect("bound parameter retains its declaration")
                    .ordinal(),
            )))
        }
        BoundReferenceTarget::Local(AnyLocalSymbolId::AnonymousCallableParameter(parameter)) => {
            Some(DependencySubjectRoot::Parameter(
                request
                    .unit()
                    .local_symbols()
                    .anonymous_parameter(parameter)
                    .expect("anonymous parameter retains its local symbol")
                    .ordinal(),
            ))
        }
        BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(parameter))
            if request.unit().key().callable_type_header().is_some() =>
        {
            request
                .unit()
                .local_symbols()
                .binding(parameter)
                .and_then(|binding| binding.key().ordinal())
                .map(DependencySubjectRoot::Parameter)
        }
        BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(_)) => {
            Some(DependencySubjectRoot::Receiver)
        }
        _ => None,
    }
}

pub(crate) fn opaque_result(call: &SelectedCall) -> bool {
    call.implementation_hook()
        .and_then(super::implementation_dependency_source)
        .is_none()
        && call.resolution().declaration_source().is_none()
        && !matches!(call.target(), BoundCallableTarget::Anonymous(_))
}

/// Resolves the selected callee independently of caller-owned input evaluation.
pub(crate) fn callee_result_template<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    call: &SelectedCall,
    declaration: impl FnOnce(
        CallableSymbolId,
    ) -> Result<
        DependencyContractTemplateId,
        CheckerQueryError<C::UpstreamError>,
    >,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    let store = request.semantic_values();

    let requirement = call
        .resolution()
        .trait_dispatch()
        .map(|dispatch| request.context().dispatch_requirement(dispatch))
        .transpose()?;

    let relation = call.implementation_hook().and_then(super::implementation::implementation_borrow);

    let template = if let Some((source, authority)) = call
        .implementation_hook()
        .and_then(super::implementation_dependency_source)
    {
        let data = if matches!(call.implementation_hook(), Some(
            bray_compiler_known::ImplementationHook::BorrowFrom | bray_compiler_known::ImplementationHook::BorrowMutFrom
        )) {
            relation.as_ref().and_then(bray_symbols::DependencyBorrowRelation::entry)
                .expect("raw views retain the data dependencies of their physical pointer input").subject_root()
        } else {
            source
        };

        store
            .intern_dependency_contract_template(DependencyContractTemplateData::new(
                std::iter::once(value_requirement(data))
                    .chain(authority.map(|kind| DependencyRequirement::direct(
                        DependencySubject::root(source),
                        DependencyRequirementKind::BorrowCapabilityActive(kind),
                    )))
            )).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in call_result_template: {error:?}"))
    } else if matches!(call.target(), BoundCallableTarget::Predicate(_)) {
        // Predicate evaluation is checked in an effect-free context. It cannot retain
        // an owned cleanup incident or return a value with input dependencies.
        store
            .empty_dependency_contract_template()
            .expect("predicate outputs have no retained ownership")
    } else if let Some(requirement) = requirement {
        match super::witness::selected_callable(request, call, requirement)? {
            // A statically selected member, including a trait default, supplies its checked
            // summary. Only an abstract selection keeps the opaque dispatched contract.
            Some((selected, context)) => {
                let template = declaration(selected.definition().callable_symbol())?;

                let template = store
                    .substitute_dependency_contract(template, selected.substitution())
                    .expect("a selected member summary accepts its own substitution");

                store
                    .substitute_contextual_self_in_dependency_contract(template, context, requirement.subject())
                    .expect("a selected member summary accepts its dispatched Self type")
            }
            None => {
                let template = super::witness::deferred_result(request, call, Some(requirement))?;

                store
                    .intern_dependency_contract_template(template).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in call_result_template: {error:?}"))
            }
        }
    } else if let BoundCallableTarget::Anonymous(_) = call.target() {
        request.anonymous_result_dependencies(
            call.resolution()
                .anonymous_body()
                .expect("selected anonymous callable retains its body key")
                .0,
        )?
    } else if let Some(instance) = call.resolution().declaration_source() {
        declaration(instance.definition().callable_symbol())?
    } else {
        // An opaque target can retain any input value contract, including its receiver.
        let requirements = input_requirements(call).collect::<Vec<_>>();

        let body = call
            .phase_behaviors()
            .deferred_execution()
            .unwrap_or(call.phase_behaviors().invocation());

        // Callable values have no hidden environment. Only explicit inputs and
        // externally reachable storage can participate in their body effects.
        let mut template = DependencyContractTemplateData::new(requirements.iter().cloned())
            .with_possible_effects(bray_symbols::DependencyStorageEffect::capture_free_call());

        // A synchronous callable value may end any future it takes, including one nested in a
        // struct, tuple or nullable input, or a type parameter that a caller instantiates with a
        // future. Its type cannot name the futures that need asynchronous cleanup, so each call
        // checks the parts it passes that can be futures.
        if call.phase_behaviors().deferred_execution().is_none()
            && let bray_symbols::TypeData::Callable(callable) = store.type_data(call.callable_type())
        {
            let mut cleanup = Vec::new();

            for (ordinal, parameter) in callable.parameters().iter().enumerate() {
                let root = DependencySubjectRoot::Parameter(SymbolOrdinal::new(
                    u32::try_from(ordinal).expect("callable parameter ordinals fit in u32"),
                ));

                checked_parts(request, parameter.ty(), &mut Vec::new(), &mut |projections, ty| {
                    cleanup.push(DependencyRequirement::SynchronousInputCleanup {
                        subject: DependencySubject::new(root, projections.iter().copied()),
                        ty,
                    });
                })?;
            }

            template = template.with_synchronous_cleanup(cleanup);
        }

        if call.invocation() == bray_symbols::CallableInvocation::Bray {
            template = template.with_abnormal_reports(requirements.iter().cloned());

            if !body
                .execution_properties()
                .contains(&bray_symbols::ExecutionProperty::Pure)
            {
                template = template.with_completion_reports(requirements);
            }
        }

        store
            .intern_dependency_contract_template(template).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in call_result_template: {error:?}"))
    };

    let instance = call.resolution().declaration_source();

    let mut template = resolved_result_template(request, instance, template, requirement)?;

    if call.invocation() == bray_symbols::CallableInvocation::Native {
        // The native entry consumes body incidents and contains abnormal completion.
        // Input providers execute separately in the caller.
        template = template.without_reports();
    }

    if let Some(relation) = relation {
        let references: std::sync::Arc<[_]> = [relation].into();
        let mut outcomes = template.captured_values().to_vec();

        if outcomes.is_empty() {
            outcomes.push(bray_symbols::CapturedValueOutcome::new(None, []));
        }

        for outcome in &mut outcomes {
            outcome.references = std::sync::Arc::clone(&references);
        }

        template = template.with_captured_values(outcomes);
    }

    if matches!(
        call.implementation_hook(),
        Some(
            bray_compiler_known::ImplementationHook::TaskJoin
                | bray_compiler_known::ImplementationHook::TaskCancel
        )
    ) {
        // An opaque Task can return dependencies from any capture. Known body
        // producers are narrowed independently by completion-source discovery.
        let requirements = template
            .requirements()
            .iter()
            .cloned()
            .chain([value_requirement(DependencySubjectRoot::Receiver)])
            .collect::<Vec<_>>();

        template = template.with_requirements(requirements);
    }

    Ok(template)
}

/// Visits each part of an input that a call can check against its actual value: the input
/// itself when it can be a future, or such a part nested inline in struct fields, tuple
/// elements and nullable payloads.
fn checked_parts<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: bray_symbols::TypeId,
    path: &mut Vec<(bray_symbols::DependencyProjection, bray_symbols::TypeId)>,
    visit: &mut impl FnMut(&[bray_symbols::DependencyProjection], bray_symbols::TypeId),
) -> Result<(), CheckerQueryError<C::UpstreamError>> {
    if super::call_checks_input(request, ty) {
        visit(&path.iter().map(|(projection, _)| *projection).collect::<Vec<_>>(), ty);

        return Ok(());
    }

    for (projection, part) in inline_parts(request, ty)? {
        // A part that repeats an enclosing type is not stored inline.
        if part == ty || path.iter().any(|(_, enclosing)| *enclosing == part) {
            continue;
        }

        path.push((projection, part));
        checked_parts(request, part, path, visit)?;
        path.pop();
    }

    Ok(())
}

/// Whether a call through a callable value checks this part of an input of the given type.
pub(crate) fn call_checks_part<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    mut ty: bray_symbols::TypeId,
    projections: &[bray_symbols::DependencyProjection],
) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
    let mut enclosing = vec![ty];

    for projection in projections {
        if super::call_checks_input(request, ty) {
            return Ok(false);
        }

        let Some((_, part)) = inline_parts(request, ty)?.into_iter().find(|(candidate, _)| candidate == projection) else {
            return Ok(false);
        };

        if enclosing.contains(&part) {
            return Ok(false);
        }

        enclosing.push(part);
        ty = part;
    }

    Ok(super::call_checks_input(request, ty))
}

/// The parts stored inline in a value of an ordinary struct, tuple or nullable type. A
/// compiler-known type keeps its own storage and exposes no parts here.
fn inline_parts<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: bray_symbols::TypeId,
) -> Result<Vec<(bray_symbols::DependencyProjection, bray_symbols::TypeId)>, CheckerQueryError<C::UpstreamError>> {
    use bray_symbols::{DependencyProjection, TypeData};

    if crate::representation::type_representation(request, ty).is_some() {
        return Ok(Vec::new());
    }

    Ok(match request.semantic_values().type_data(ty) {
        TypeData::Nullable(target) => vec![(DependencyProjection::NullableValue, *target)],
        TypeData::Tuple(elements) => elements.iter().enumerate().map(|(index, element)| (
            DependencyProjection::TupleElement(SymbolOrdinal::new(
                u32::try_from(index).expect("tuple element ordinals fit in u32"),
            )),
            *element,
        )).collect(),
        TypeData::Named { definition: bray_symbols::NamedTypeSymbolId::Struct(structure), .. } => {
            let Some(structure) = request.structure(*structure)? else {
                return Ok(Vec::new());
            };

            let mut parts = Vec::new();

            for field in structure.fields() {
                let projection = DependencyProjection::ProductField(*field);

                if let Some(field) = crate::storage::projected_value_type(request, ty, projection)?.into_parts().0 {
                    parts.push((projection, field));
                }
            }

            parts
        }
        _ => Vec::new(),
    })
}

/// Projects normal body dependencies onto the immediate value produced by invocation.
/// An inactive future retains all inputs until execution or disposal, independently of its result.
pub(crate) fn invocation_result_template(
    call: &SelectedCall,
    template: DependencyContractTemplateData,
) -> DependencyContractTemplateData {
    if matches!(
        call.resolution().result(),
        bray_bound_tree::BoundCallResult::LazyFuture(_)
    ) {
        template.with_requirements(input_requirements(call))
    } else {
        template
    }
}

/// Applies the selected implementation, generic substitution and parameter defaults once.
pub(crate) fn call_result_template<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selection: &bray_bound_tree::SemanticSelection,
    declaration: impl FnOnce(
        CallableSymbolId,
    ) -> Result<
        DependencyContractTemplateId,
        CheckerQueryError<C::UpstreamError>,
    >,
) -> Result<super::defaults::CallResultDependencies, CheckerQueryError<C::UpstreamError>> {
    let bray_bound_tree::SemanticSelection::Call(call) = selection else {
        panic!("call static expansion retains its selected callable");
    };

    let template =
        invocation_result_template(call, callee_result_template(request, call, declaration)?);

    super::defaults::expand_result_defaults(request, selection, &template)
}

pub(crate) fn resolved_result_template<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    instance: Option<bray_symbols::CallableInstanceData>,
    template: DependencyContractTemplateId,
    requirement: Option<bray_symbols::ImplementationRequirementKey>,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    let store = request.semantic_values();

    let data = store.dependency_contract_template_data(template);

    // A callee whose only cleanup is its inputs needs no deferred edge, since the call
    // resolves each input against its actual value.
    let inputs_only = requirement.is_none()
        && data.synchronous_cleanup().iter().all(|item| matches!(item, DependencyRequirement::SynchronousInputCleanup { .. }));

    let cleanup_call = instance.filter(|_| !inputs_only);

    // Defer callee cleanup before substitution so recursive type arguments cannot grow this summary.
    let template = if cleanup_call.is_some() {
        store
            .intern_dependency_contract_template(data.clone().with_synchronous_cleanup([]))
            .expect("deferred cleanup preserves the remaining checked contract")
    } else {
        template
    };

    let template = match instance {
        Some(instance) => store
            .substitute_dependency_contract(template, instance.substitution()).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in resolved_result_template: {error:?}")),
        None => template,
    };

    let template = store.dependency_contract_template_data(template);

    let result = super::witness::resolve(request, &template)?;
    let recursive = instance.is_some_and(|instance| request.is_recursive_result(instance.definition().callable_symbol()));
    let mut result = super::invocation::resolve(request, result, recursive)?;

    if result
        .effects()
        .iter()
        .any(|effect| matches!(effect, bray_symbols::DependencyStorageEffect::Direct { kind, .. }
            | bray_symbols::DependencyStorageEffect::Indirect { kind, .. }
            | bray_symbols::DependencyStorageEffect::UnboundedMutation { kind, .. } if kind.cleanup_type().is_some()))
    {
        result = super::cleanup::resolve_contract_effects(request, result)?;
    }

    if instance.is_some() && inputs_only && !data.synchronous_cleanup().is_empty() {
        // An input that cannot be a future after substitution keeps only its type.
        let cleanup = result.synchronous_cleanup().iter().map(|item| match item {
            DependencyRequirement::SynchronousInputCleanup { ty, .. } if !super::call_checks_input(request, *ty) => {
                item.clone().without_input()
            }
            item => item.clone(),
        }).collect::<Vec<_>>();

        result = result.with_synchronous_cleanup(cleanup);
    }

    if let Some(instance) = cleanup_call {
        let callable = store
            .intern_callable_instance(instance)
            .expect("selected cleanup call retains its checked semantic identity");

        // The call checks the callee's inputs against its actual values. The deferred edge
        // covers the rest of the callee's cleanup.
        let inputs = if requirement.is_none() {
            input_cleanup(request, &data, instance)
        } else {
            Vec::new()
        };

        result = result.with_synchronous_cleanup(inputs.into_iter().chain([DependencyRequirement::result_call(
            callable,
            requirement,
            [],
            bray_symbols::DependencyCallOutput::SynchronousCleanup,
        )]));
    }

    Ok(result)
}

fn input_cleanup<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    data: &DependencyContractTemplateData,
    instance: bray_symbols::CallableInstanceData,
) -> Vec<DependencyRequirement> {
    let inputs = data
        .synchronous_cleanup()
        .iter()
        .filter(|item| matches!(item, DependencyRequirement::SynchronousInputCleanup { .. }))
        .cloned()
        .collect::<Vec<_>>();

    if inputs.is_empty() {
        return inputs;
    }

    let store = request.semantic_values();

    let template = store
        .intern_dependency_contract_template(DependencyContractTemplateData::new([]).with_synchronous_cleanup(inputs))
        .expect("callee input cleanup retains checked semantic values");

    let template = store
        .substitute_dependency_contract(template, instance.substitution())
        .expect("callee input cleanup retains its selected substitution");

    store.dependency_contract_template_data(template).synchronous_cleanup().to_vec()
}

pub(super) fn input_requirements(
    call: &SelectedCall,
) -> impl Iterator<Item = DependencyRequirement> + '_ {
    call.arguments()
        .iter()
        .map(|argument| match argument {
            SelectedArgument::Explicit { ordinal, .. }
            | SelectedArgument::Default { ordinal, .. } => value_requirement(
                DependencySubjectRoot::Parameter(SymbolOrdinal::new(*ordinal)),
            ),
        })
        .chain(
            call.receiver()
                .map(|_| value_requirement(DependencySubjectRoot::Receiver)),
        )
}

fn value_requirement(root: DependencySubjectRoot) -> DependencyRequirement {
    DependencyRequirement::direct(
        DependencySubject::root(root),
        DependencyRequirementKind::ValueDependencies,
    )
}

/// Resolves a portable input root to its complete checked input adaptation.
pub(crate) fn result_input(
    call: &SelectedCall,
    root: DependencySubjectRoot,
) -> Option<bray_bound_tree::SelectedInput<'_>> {
    match root {
        DependencySubjectRoot::Parameter(parameter) => call.arguments().iter().find_map(|argument| {
            let ordinal = match argument {
                SelectedArgument::Explicit { ordinal, .. } | SelectedArgument::Default { ordinal, .. } => *ordinal,
            };

            (ordinal == parameter.raw()).then_some(bray_bound_tree::SelectedInput::Argument(argument))
        }),
        DependencySubjectRoot::Receiver => call.receiver().map(bray_bound_tree::SelectedInput::Receiver),
        _ => None,
    }
}

/// Retains the inputs that bound result authority through lifetime or reference relations.
pub(crate) fn result_inputs(
    expression: bray_bound_tree::BoundExpressionId,
    call: &SelectedCall,
    template: &bray_symbols::DependencyContractTemplateData,
) -> std::collections::BTreeSet<bray_bound_tree::BoundExecutionSite> {
    // An address does not keep an ordinary borrow active. Its access guarantees
    // still expire with the physical owner named by the checked reference relation.
    let mut inputs = template
        .borrows()
        .iter()
        .filter(|relation| relation.exit().subject_root() == DependencySubjectRoot::Result)
        .filter(|relation| {
            relation.provenance() != bray_symbols::DependencyReferenceProvenance::InputRegions
        })
        .filter_map(|relation| relation.entry())
        .filter_map(|entry| call.input_site(expression, entry.subject_root()))
        .collect::<std::collections::BTreeSet<_>>();

    let mut pending = template.requirements().iter().collect::<Vec<_>>();

    while let Some(requirement) = pending.pop() {
        match requirement {
            DependencyRequirement::Direct { subject, .. } => {
                inputs.extend(call.input_site(expression, subject.subject_root()));
            }
            DependencyRequirement::CleanupDependencies { requirements, .. } => {
                pending.extend(requirements.iter())
            }
            DependencyRequirement::Guarded(guarded) => {
                let subject = match guarded.guard() {
                    bray_symbols::DependencyGuard::NullablePresent(subject)
                    | bray_symbols::DependencyGuard::ActiveUnionVariant { subject, .. } => subject,
                };

                inputs.extend(call.input_site(expression, subject.subject_root()));

                pending.extend(guarded.requirements());
            }
            DependencyRequirement::ResultCall { inputs, .. } => {
                for input in inputs.iter() {
                    pending.extend(input.values());
                    pending.extend(input.storage());
                }
            }
            DependencyRequirement::FixedPoint {
                definitions,
                result,
            } => {
                pending.extend(result.iter());
                pending.extend(definitions.iter().flat_map(|definition| definition.iter()));
            }
            DependencyRequirement::Variable { .. }
            | DependencyRequirement::SynchronousCleanup(_)
            | DependencyRequirement::SynchronousInputCleanup { .. }
            | DependencyRequirement::FinalizerBodyCleanup(_)
            | DependencyRequirement::DefaultCleanup { .. } => {}
        }
    }

    inputs
}

impl super::ValueInputs {
    pub(super) fn collect_returned_borrows<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        types: &bray_bound_tree::CheckedExpressionTypes,
        selections: &bray_bound_tree::CheckedSemanticSelections,
        mut declaration: impl FnMut(
            CallableSymbolId,
        ) -> Result<
            DependencyContractTemplateId,
            CheckerQueryError<C::UpstreamError>,
        >,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        for (expression, node) in request.unit().tree().expressions() {
            if request.is_cancelled() {
                return Err(CheckerQueryError::Cancelled);
            }

            let Some(ty) = types.expression(expression) else {
                continue;
            };

            let data = request.semantic_values().type_data(ty.ty());

            let borrowed_result = matches!(data, bray_symbols::TypeData::Borrow { .. });

            let representation = request
                .available_compiler_known_symbols()
                .type_representation(request.semantic_values(), ty.ty());

            if representation.is_some_and(|role| {
                role.numeric_kind().is_some()
                    || matches!(
                        role,
                        bray_compiler_known::RepresentationRole::ScalarBool
                            | bray_compiler_known::RepresentationRole::Unit
                            | bray_compiler_known::RepresentationRole::Never
                    )
            }) {
                continue;
            }

            let Some(bray_bound_tree::SemanticSelection::Call(call)) =
                selections.expression(expression)
            else {
                if borrowed_result
                    && matches!(
                        node,
                        bray_bound_tree::BoundExpression::Block(_)
                            | bray_bound_tree::BoundExpression::Match(_)
                            | bray_bound_tree::BoundExpression::Structured(_)
                    )
                {
                    let sources = self
                        .operands(expression)
                        .map(|source| (source, Vec::new()))
                        .collect::<Vec<_>>();

                    if !sources.is_empty() {
                        self.borrowed.insert(expression, sources);
                    }
                }

                continue;
            };

            if matches!(call.resolution().result(), bray_bound_tree::BoundCallResult::LazyFuture(_)) {
                continue;
            }

            let template = call_result_template(
                request,
                selections
                    .expression(expression)
                    .expect("selected call has its owning selection"),
                &mut declaration,
            )?;

            let mut sources = std::collections::BTreeSet::new();

            for relation in template.template.borrows().iter() {
                let Some(entry) = relation.entry() else {
                    continue;
                };

                if !relation.is_exact()
                    || relation.kind() != bray_symbols::DependencyReferenceKind::Borrow
                    || relation.dereferences() != 0
                    || relation.exit().subject_root() != DependencySubjectRoot::Result
                {
                    continue;
                }

                let Some(input) = result_input(call, entry.subject_root()) else { continue; };

                let Some(argument) = input.expression() else { continue; };

                let Some(projections) = crate::storage::unadapted_projections(
                    request.semantic_values(), input.conversion(), entry.projections(),
                ) else { continue; };

                let mut entry_ty = types
                    .expression(argument)
                    .expect("returned borrow origin retains its checked argument")
                    .ty();

                for projection in projections {
                    entry_ty =
                        crate::storage::projected_value_type(request, entry_ty, *projection)?
                            .value()
                            .expect("returned borrow origin retains its checked projection");
                }

                // A lifetime anchor need not contain the referent. Only exact
                // language-borrow origins identify aggregate storage here.
                if crate::representation::reference_kind(request, entry_ty)
                    == Some(bray_symbols::DependencyReferenceKind::Address)
                {
                    continue;
                }

                if borrowed_result && relation.exit().projections().is_empty() {
                    sources.insert((
                        argument,
                        projections
                            .iter()
                            .chain(relation.target_projections())
                            .copied()
                            .collect::<Vec<_>>(),
                    ));
                }

                let [projection] = relation.exit().projections() else {
                    continue;
                };

                if !relation.target_projections().is_empty() || !entry.projections().is_empty() {
                    continue;
                }

                // Resolve a copied borrow field only when its complete value
                // contract and physical origin both name this input.
                let expected = DependencyRequirement::direct(
                    DependencySubject::root(entry.subject_root()),
                    DependencyRequirementKind::ValueDependencies,
                );

                if template.template.requirements() != [expected]
                    || template.template.captured_values().iter().any(|row| !row.carriers.is_empty())
                {
                    continue;
                }

                let projected =
                    crate::storage::projected_value_type(request, ty.ty(), *projection)?;

                let field_ty = projected
                    .value()
                    .expect("returned borrow field retains its checked projection");

                if request.semantic_values().unborrowed_type(field_ty)
                    != request.semantic_values().unborrowed_type(entry_ty)
                {
                    continue;
                }

                self.projections
                    .entry(expression)
                    .or_default()
                    .insert(*projection, (argument, None));
            }

            if !sources.is_empty() {
                self.borrowed
                    .insert(expression, sources.into_iter().collect());
            }
        }

        Ok(())
    }
}
