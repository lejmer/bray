use crate::compilation::binder::BindingQueryResult;
use bray_binder::{BindingError, BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_bound_tree::{
    BoundDependencyContract, BoundDependencyGuard, BoundDependencyRequirement,
    BoundDependencySubject, StorageAccessId, StorageIdentity, StoragePlan, StorageProjection,
};
use bray_symbols::{
    DeclarationDirectivesQuery, DependencyContractTemplateData, DependencyContractTemplateId,
    DependencyGuard, DependencyProjection, DependencyRequirement, DependencyRequirementKind,
    DependencySubject, DependencySubjectRoot, DirectiveKind, StaticInstanceTemplateQuery,
    StaticStorageDuration, StaticSymbolId, SymbolOrdinal, SymbolQueryRequest,
};

use crate::compilation::binder::CompilationBindingContext;

pub(in crate::compilation) fn extend_dependency_contract_with_statics(
    context: &CompilationBindingContext<'_>,
    contract: DependencyContractTemplateId,
    dependencies: &[StaticSymbolId],
) -> BindingQueryResult<DependencyContractTemplateId> {
    if dependencies.is_empty() {
        return Ok(contract);
    }

    let template = context
        .semantic_values()
        .dependency_contract_template_data(contract);

    let mut requirements = template.requirements().to_vec();

    for dependency in dependencies {
        requirements.push(DependencyRequirement::direct(
            DependencySubject::root(static_dependency_root(context, *dependency)?),
            DependencyRequirementKind::StorageAlive,
        ));
    }

    Ok(context
        .semantic_values()
        .intern_dependency_contract_template(template.with_requirements(requirements)).unwrap_or_else(|error| panic!("extend_dependency_contract_with_statics must satisfy its checked construction contract: {error:?}")))
}

pub(in crate::compilation::binder::symbol) fn portable_dependency_contract(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    contract: &BoundDependencyContract,
) -> BindingQueryResult<DependencyContractTemplateId> {
    let mut requirements = Vec::new();

    for requirement in contract.requirements() {
        if let Some(requirement) = portable_requirement(context, storage, requirement)? {
            requirements.push(requirement);
        }
    }

    Ok(context
        .semantic_values()
        .intern_dependency_contract_template(DependencyContractTemplateData::new(requirements)).unwrap_or_else(|error| panic!("portable_dependency_contract must satisfy its checked construction contract: {error:?}")))
}

fn portable_requirement(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    requirement: &BoundDependencyRequirement,
) -> BindingQueryResult<Option<DependencyRequirement>> {
    match requirement {
        BoundDependencyRequirement::Direct { subject, kind } => {
            let Some(subject) = portable_bound_subject(context, storage, *subject)? else {
                return Ok(None);
            };

            Ok(Some(DependencyRequirement::direct(
                subject.subject,
                (*kind).into(),
            )))
        }
        BoundDependencyRequirement::Value { source, path, .. } => {
            let Some(mut subject) = portable_subject(context, storage, *source)? else {
                return Ok(None);
            };

            for projection in path.projections() {
                let Some(projection) = portable_projection(*projection) else {
                    return Ok(None);
                };

                subject.append_projection(projection);
            }

            Ok(Some(DependencyRequirement::direct(
                subject.subject,
                DependencyRequirementKind::ValueDependencies,
            )))
        }
        BoundDependencyRequirement::Guarded(guarded) => {
            let Some(guard) = portable_guard(context, storage, guarded.guard())? else {
                return Ok(None);
            };

            let mut requirements = Vec::new();

            for requirement in guarded.requirements() {
                let Some(requirement) = portable_requirement(context, storage, requirement)? else {
                    return Ok(None);
                };

                requirements.push(requirement);
            }

            Ok(Some(DependencyRequirement::guarded(guard, requirements)))
        }
    }
}

fn portable_guard(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    guard: BoundDependencyGuard,
) -> BindingQueryResult<Option<DependencyGuard>> {
    match guard {
        BoundDependencyGuard::NullablePresent(access) => Ok(portable_guard_subject(
            context,
            storage,
            access,
            |projection| matches!(projection, StorageProjection::NullableValue),
        )?
        .map(|subject| DependencyGuard::NullablePresent(subject.subject))),
        BoundDependencyGuard::ActiveUnionVariant { access, variant } => {
            Ok(
                portable_guard_subject(context, storage, access, |projection| {
                    matches!(
                        projection,
                        StorageProjection::ActiveUnionPayloadField {
                            variant: candidate,
                            ..
                        } if *candidate == variant
                    )
                })?
                .map(|subject| DependencyGuard::ActiveUnionVariant {
                    subject: subject.subject,
                    variant,
                }),
            )
        }
        BoundDependencyGuard::BorrowCapabilityActive(_)
        | BoundDependencyGuard::ScopedCapabilityLive(_) => Ok(None),
    }
}

fn portable_bound_subject(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    subject: BoundDependencySubject,
) -> BindingQueryResult<Option<PortableSubject>> {
    match subject {
        BoundDependencySubject::Storage(identity) => {
            portable_storage_identity(context, storage, identity)
        }
        BoundDependencySubject::StorageAccess(access) => portable_subject(context, storage, access),
        BoundDependencySubject::BorrowCapability(capability) => {
            let capability = storage.borrow_capability(capability).ok_or_else(|| {
                panic!("A storage borrow identity has no retained capability. in portable_bound_subject, borrow: {:?}", capability)
            })?;

            portable_subject(context, storage, capability.access())
        }
        BoundDependencySubject::ImplementationWitness(witness) => Ok(Some(PortableSubject::root(
            DependencySubjectRoot::ImplementationWitness(witness),
        ))),
        BoundDependencySubject::ImplementationRequirement(requirement) => {
            Ok(Some(PortableSubject::root(
                DependencySubjectRoot::ImplementationRequirement(requirement),
            )))
        }
        BoundDependencySubject::ProductStatic(id) => Ok(Some(PortableSubject::root(
            DependencySubjectRoot::ProductStatic(id),
        ))),
        BoundDependencySubject::ExactThreadStatic(id) => Ok(Some(PortableSubject::root(
            DependencySubjectRoot::ExactThreadStatic(id),
        ))),
        BoundDependencySubject::ScopedCapability(_)
        | BoundDependencySubject::LifecycleObligation(_) => Ok(None),
    }
}

fn portable_subject(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    access: StorageAccessId,
) -> BindingQueryResult<Option<PortableSubject>> {
    let projection_count = storage
        .resolved_projections(access)
        .unwrap_or_else(|| {
            panic!("portable dependency must retain planned storage access {access:?}")
        })
        .len();

    portable_subject_with_projection_count(context, storage, access, projection_count)
}

fn portable_guard_subject(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    access: StorageAccessId,
    is_guard_projection: impl FnOnce(&StorageProjection) -> bool,
) -> BindingQueryResult<Option<PortableSubject>> {
    let projections = storage.resolved_projections(access).unwrap_or_else(|| {
        panic!("portable dependency must retain planned storage access {access:?}")
    });

    let projection_count = if projections.last().is_some_and(is_guard_projection) {
        projections.len().saturating_sub(1)
    } else {
        projections.len()
    };

    portable_subject_with_projection_count(context, storage, access, projection_count)
}

fn portable_subject_with_projection_count(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    access: StorageAccessId,
    projection_count: usize,
) -> BindingQueryResult<Option<PortableSubject>> {
    let Some(identity) = storage.root_identity(access) else {
        panic!("portable dependency must retain its root storage identity for access {access:?}");
    };

    let Some(mut subject) = portable_storage_identity(context, storage, identity)? else {
        return Ok(None);
    };

    for projection in storage
        .resolved_projections(access)
        .unwrap_or_else(|| {
            panic!("portable dependency must retain planned storage access {access:?}")
        })
        .iter()
        .take(projection_count)
    {
        let Some(projection) = portable_projection(*projection) else {
            return Ok(None);
        };

        subject.append_projection(projection);
    }

    Ok(Some(subject))
}

fn portable_projection(projection: StorageProjection) -> Option<DependencyProjection> {
    Some(match projection {
        StorageProjection::ProductField(field) => DependencyProjection::ProductField(field),
        StorageProjection::TupleElement(ordinal) => DependencyProjection::TupleElement(ordinal),
        StorageProjection::ActiveUnionPayloadField { variant, field } => {
            DependencyProjection::UnionPayloadField { variant, field }
        }
        StorageProjection::NullableValue => DependencyProjection::NullableValue,
        StorageProjection::OwnedTarget => DependencyProjection::OwnedTarget,
        StorageProjection::UninitPayload => DependencyProjection::UninitPayload,
        StorageProjection::AddressTarget => DependencyProjection::AddressTarget,
        StorageProjection::ElementFromStart(_)
        | StorageProjection::ElementFromEnd(_)
        | StorageProjection::Element(_)
        | StorageProjection::ElementFromInput(_)
        | StorageProjection::AnyElement
        | StorageProjection::SliceRange { .. } => return None,
    })
}

fn portable_storage_identity(
    context: &CompilationBindingContext<'_>,
    storage: &StoragePlan,
    identity: bray_bound_tree::StorageIdentityId,
) -> BindingQueryResult<Option<PortableSubject>> {
    let identity = storage.identity(identity).ok_or_else(|| {
        panic!("A planned storage identity is absent from its source body's storage plan. in portable_storage_identity, identity: {:?}", identity)
    })?;

    let root = match identity {
        StorageIdentity::Parameter(parameter) => {
            let parameter = context.symbols().callable_parameter(parameter).ok_or(
                BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(parameter.into())),
            )?;

            DependencySubjectRoot::Parameter(SymbolOrdinal::new(parameter.ordinal()))
        }
        StorageIdentity::PredicateParameter(parameter) => {
            let parameter = context.symbols().predicate_parameter(parameter).ok_or(
                BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(parameter.into())),
            )?;

            DependencySubjectRoot::Parameter(SymbolOrdinal::new(parameter.ordinal()))
        }
        StorageIdentity::Receiver(_) => DependencySubjectRoot::Receiver,
        StorageIdentity::Static(selection) => {
            let root = static_dependency_root(context, selection.template().declaration())?;
            let duration = root.static_duration().expect("static declarations retain their ownership domain");

            let reference = context.semantic_values().intern_static_reference(selection.as_ref().clone())
                .expect("planned static reference fits the semantic store");

            DependencySubjectRoot::StaticInstance(reference, duration)
        }
        StorageIdentity::Result(_) | StorageIdentity::PostconditionResult(_) => {
            DependencySubjectRoot::Result
        }
        StorageIdentity::LocalOwned(_)
        | StorageIdentity::Alternative { .. }
        | StorageIdentity::ContractParameter(_)
        | StorageIdentity::AnonymousParameter(_)
        | StorageIdentity::Temporary(_)
        | StorageIdentity::Evaluated(_)
        | StorageIdentity::InvocationInput { .. }
        | StorageIdentity::CustomIndexBorrow(_)
        | StorageIdentity::InvocationResult(_)
        | StorageIdentity::ScopedCapability { .. }
        | StorageIdentity::ScopedResultReplacement(_)
        | StorageIdentity::Allocation(_)
        | StorageIdentity::CompilerCreated(_)
        | StorageIdentity::Error(_) => return Ok(None),
    };

    Ok(Some(PortableSubject::root(root)))
}

pub(in crate::compilation) fn static_dependency_root(
    context: &CompilationBindingContext<'_>,
    id: bray_symbols::StaticSymbolId,
) -> BindingQueryResult<DependencySubjectRoot> {
    if context.imported_semantic_address(id.into())?.is_some() {
        let template = context
            .resolve_symbol_query(SymbolQueryRequest::<StaticInstanceTemplateQuery>::new(id))?;

        return Ok(match template.value().duration() {
            StaticStorageDuration::Product => DependencySubjectRoot::ProductStatic(id),
            StaticStorageDuration::ExactThread => DependencySubjectRoot::ExactThreadStatic(id),
        });
    }

    let directives = context.resolve_symbol_query(SymbolQueryRequest::<
        DeclarationDirectivesQuery,
    >::new(id.into()))?;

    Ok(
        if directives
            .value()
            .directives()
            .iter()
            .any(|directive| directive.kind() == DirectiveKind::ThreadLocal)
        {
            DependencySubjectRoot::ExactThreadStatic(id)
        } else {
            DependencySubjectRoot::ProductStatic(id)
        },
    )
}

struct PortableSubject {
    subject: DependencySubject,
}

impl PortableSubject {
    fn root(root: DependencySubjectRoot) -> Self {
        Self {
            subject: DependencySubject::root(root),
        }
    }

    fn append_projection(&mut self, projection: DependencyProjection) {
        self.subject = DependencySubject::new(
            self.subject.subject_root(),
            self.subject
                .projections()
                .iter()
                .copied()
                .chain([projection]),
        );
    }
}
