use bray_bound_tree::{ConversionTarget, SelectedConversion};
use bray_symbols::{
    DependencyContractTemplateData, DependencyProjection, DependencyRequirement, DependencyRequirementKind,
    DependencyStorageEffect, DependencySubject, DependencySubjectRoot, SymbolOrdinal, TypeData,
};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(in crate::dependency::call) fn conversion_dependencies<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    conversion: &SelectedConversion,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    match conversion.target() {
        ConversionTarget::Trait { fulfillment, .. } => {
            super::templates::invocation_dependencies(request, *fulfillment, None, [DependencySubjectRoot::Receiver])
        }
        ConversionTarget::TraitConstraint { member, dispatch, .. } => super::templates::invocation_dependencies(
            request,
            *member,
            Some(*dispatch),
            [DependencySubjectRoot::Receiver],
        ),
        ConversionTarget::Composite(children) => composite_conversion_dependencies(request, conversion, children),
        ConversionTarget::Identity
        | ConversionTarget::CallableContract
        | ConversionTarget::NullablePresent
        | ConversionTarget::BuiltInScalar
        | ConversionTarget::CVariadicPromotion => Ok(direct_conversion_dependencies(request, conversion.target())),
    }
}

/// Sequences the dependencies of each converted element of an aggregate, projected onto that element.
fn composite_conversion_dependencies<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    conversion: &SelectedConversion,
    children: &[SelectedConversion],
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    let shape = request.semantic_values().type_data(conversion.source_type());

    let mut result = DependencyContractTemplateData::new([]).with_possible_effects([]);

    let may_skip_child = match shape {
        TypeData::Nullable(_) => true,
        TypeData::Array { length, .. } => match request.semantic_values().constant_term_integer(*length) {
            Some(length) if length.is_zero() => return Ok(result),
            Some(_) => false,
            None => true,
        },
        TypeData::Tuple(_) => false,
        _ => panic!("composite conversion retains its checked aggregate shape"),
    };

    for (ordinal, child) in children.iter().enumerate() {
        let child = conversion_dependencies(request, child)?;
        let normal_completion = may_skip_child || child.normal_completion();
        let child = child.with_normal_completion(normal_completion);

        let child = child
            .try_map_requirements(|output, requirements| {
                if output == bray_symbols::DependencyCallOutput::SynchronousCleanup {
                    return Ok(requirements.to_vec());
                }

                crate::dependency::witness::map_requirements::<std::convert::Infallible>(
                    requirements,
                    &mut |subject, kind, _| {
                        // Array elements form one dependency summary. Retain the
                        // aggregate instead of manufacturing an element identity.
                        let subject = project_subject(subject, ordinal, shape)
                            .unwrap_or_else(|| DependencySubject::root(DependencySubjectRoot::Receiver));

                        Ok(vec![DependencyRequirement::direct(subject, kind)])
                    },
                )
            })
            .expect("conversion projection preserves checked dependency equation bindings");

        let project_effect = |effect: &DependencyStorageEffect| project_effect(effect, ordinal, shape);
        let effects = child.effects().iter().map(project_effect).collect::<Vec<_>>();

        let project_cell_changes = |cells: Option<&[DependencyStorageEffect]>| {
            if matches!(shape, TypeData::Nullable(_)) {
                return None;
            }

            let cells = bray_base::sorted_unique_shared_slice(
                cells?
                    .iter()
                    .map(project_effect)
                    .filter(DependencyStorageEffect::is_cell_change),
            );

            (!cells.is_empty()).then_some(cells)
        };

        let outcomes = child
            .captured_values()
            .iter()
            .cloned()
            .map(|mut outcome| {
                let project = |path: &bray_symbols::DependencyStoredValuePath| {
                    let subject = path.subject();

                    if !matches!(
                        subject.subject_root(),
                        DependencySubjectRoot::Receiver | DependencySubjectRoot::Result
                    ) {
                        return path.clone();
                    }

                    match project_component(subject, ordinal, shape) {
                        Some(subject) => bray_symbols::DependencyStoredValuePath::new(subject, path.dereferences()),
                        None => bray_symbols::DependencyStoredValuePath::new(
                            DependencySubject::root(subject.subject_root()),
                            0,
                        ),
                    }
                };

                outcome.stored_values =
                    bray_symbols::DependencyStoredValue::normalize(outcome.stored_values.iter().map(|stored| {
                        bray_symbols::DependencyStoredValue::new(
                            project(stored.destination()),
                            stored.sources().iter().map(project),
                            stored.is_complete() && !matches!(shape, TypeData::Array { .. }),
                        )
                    }));

                let effects = outcome
                    .effects
                    .iter()
                    .map(|guarded| bray_symbols::GuardedEffect {
                        effect: project_effect(&guarded.effect),
                        guard: guarded.guard,
                    })
                    .collect::<Vec<_>>();

                outcome.cell_changes = project_cell_changes(outcome.cell_changes.as_deref());

                outcome.with_effects(effects)
            })
            .collect::<Vec<_>>();

        let failures = child.failure_outcomes().map(|rows| {
            rows.iter()
                .cloned()
                .map(|mut row| {
                    // A child guard names the child's receiver. Composition loses its
                    // condition when the outer conversion cannot name that receiver,
                    // and with it the facts that the effect path conditions name.
                    row.guard = None;

                    row.effects =
                        row.effects.as_deref().map(|effects| {
                            bray_symbols::guarded_effects(effects.iter().map(|guarded| {
                                bray_symbols::GuardedEffect::unconditional(project_effect(&guarded.effect))
                            }))
                        });

                    row.cell_changes = project_cell_changes(row.cell_changes.as_deref());

                    // Component operands are not the aggregate receiver's entry values.
                    row.writes = std::sync::Arc::new([]);

                    row
                })
                .collect::<Vec<_>>()
        });

        let child = child
            .with_captured_values(outcomes)
            .with_failure_outcomes(failures)
            .with_possible_effects(effects);

        let child = if matches!(shape, TypeData::Nullable(_)) {
            child
                .try_map_requirements(|output, requirements| {
                    if output == bray_symbols::DependencyCallOutput::SynchronousCleanup {
                        return Ok(requirements.to_vec());
                    }

                    Ok::<_, std::convert::Infallible>(vec![DependencyRequirement::guarded(
                        bray_symbols::DependencyGuard::NullablePresent(DependencySubject::root(
                            DependencySubjectRoot::Receiver,
                        )),
                        requirements.iter().cloned(),
                    )])
                })
                .expect("nullable conversion dependency guard is infallible")
        } else {
            child
        };

        result = sequence_dependencies(result, child);
    }

    Ok(result)
}

/// A conversion that reads its receiver directly. Value-preserving targets also transfer the receiver to the result.
fn direct_conversion_dependencies<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    target: &ConversionTarget,
) -> DependencyContractTemplateData {
    let mut result = DependencyContractTemplateData::new([DependencyRequirement::direct(
        DependencySubject::root(DependencySubjectRoot::Receiver),
        DependencyRequirementKind::ValueDependencies,
    )])
    .with_possible_effects([]);

    if matches!(
        target,
        ConversionTarget::Identity | ConversionTarget::CallableContract | ConversionTarget::NullablePresent
    ) {
        let values = request.semantic_values();

        let input = values
            .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
            .expect("canonical conversion input belongs to the checked semantic store");

        let nullable = matches!(target, ConversionTarget::NullablePresent);
        let value = bray_symbols::CapturedValueTemplate::Input(input);

        let value = if nullable {
            bray_symbols::CapturedValueTemplate::Operation(
                bray_symbols::CapturedValueOperation::Present,
                [value].into(),
            )
        } else {
            value
        };

        let transfer = bray_symbols::DependencyOwnedTransfer::new(
            input,
            nullable.then_some(bray_symbols::ConstantProjectionKind::NullableValue),
        )
        .with_preservation(bray_symbols::DependencyValuePreservation::all());

        let outcome = bray_symbols::CapturedValueOutcome::new(
            None,
            [(DependencySubject::root(DependencySubjectRoot::Result), value)],
        )
        .with_ownership(bray_symbols::DependencyOwnedResult::Transfer(transfer));

        result = result.with_captured_values([outcome]);
    }

    result
}

fn project_subject(subject: &DependencySubject, ordinal: usize, shape: &TypeData) -> Option<DependencySubject> {
    if subject.subject_root() != DependencySubjectRoot::Receiver {
        return Some(subject.clone());
    }

    project_component(subject, ordinal, shape)
}

fn project_component(subject: &DependencySubject, ordinal: usize, shape: &TypeData) -> Option<DependencySubject> {
    let prefix = match shape {
        TypeData::Tuple(_) => DependencyProjection::TupleElement(SymbolOrdinal::new(
            u32::try_from(ordinal).expect("tuple conversion has a finite component count"),
        )),
        TypeData::Nullable(_) => DependencyProjection::NullableValue,
        TypeData::Array { .. } => return None,
        _ => panic!("composite conversion retains its checked aggregate shape"),
    };

    Some(DependencySubject::new(
        subject.subject_root(),
        std::iter::once(prefix).chain(subject.projections().iter().copied()),
    ))
}

fn project_effect(effect: &DependencyStorageEffect, ordinal: usize, shape: &TypeData) -> DependencyStorageEffect {
    // Projection retains the callee's immutable reference suffix and mutation kind.
    let (effect, discharged) = effect.retirement_parts();

    let projected = match effect {
        DependencyStorageEffect::OrderedRetirement { .. } => unreachable!("retirement has one discharge prefix"),
        DependencyStorageEffect::Direct { addressed, subject, kind, access_type } => {
            project_subject(subject, ordinal, shape)
                .map(|subject| DependencyStorageEffect::Direct {
                    addressed: *addressed,
                    subject,
                    kind: *kind,
                    access_type: *access_type,
                })
                .unwrap_or_else(|| DependencyStorageEffect::unresolved(*kind, *access_type))
        }
        DependencyStorageEffect::Indirect {
            addressed,
            reads,
            reference,
            projections,
            kind,
            access_type,
        } => project_subject(reference, ordinal, shape)
            .map(|reference| DependencyStorageEffect::Indirect {
                addressed: *addressed,
                reads: std::sync::Arc::clone(reads),
                reference,
                projections: std::sync::Arc::clone(projections),
                kind: *kind,
                access_type: *access_type,
            })
            // A uniform array summary cannot select one runtime element. Use the
            // existing unresolved-alias meaning, never a path in the element type.
            .unwrap_or_else(|| DependencyStorageEffect::unresolved(*kind, *access_type)),
        DependencyStorageEffect::Invocation(invocation) => {
            invocation.map_routes(|route| project_effect(route, ordinal, shape))
        }
        DependencyStorageEffect::UnboundedMutation { .. }
        | DependencyStorageEffect::Atomic
        | DependencyStorageEffect::Escape
        | DependencyStorageEffect::Ambient
        | DependencyStorageEffect::Unknown => effect.clone(),
    };

    if projected.is_addressed_retirement() && !discharged.is_empty() {
        let duties = discharged
            .iter()
            .map(|effect| project_effect(effect, ordinal, shape))
            .filter(DependencyStorageEffect::is_addressed_discharge);

        projected.with_retirement_discharges(bray_base::sorted_unique_shared_slice(duties))
    } else {
        projected
    }
}

pub(super) fn sequence_dependencies(
    first: DependencyContractTemplateData,
    next: DependencyContractTemplateData,
) -> DependencyContractTemplateData {
    let requirements = first.requirements().iter().chain(next.requirements()).cloned();

    let normal = first.normal_completion() && next.normal_completion();

    let mut result = DependencyContractTemplateData::new(requirements)
        .with_possible_effects(first.effects().iter().chain(next.effects()).cloned())
        .with_synchronous_cleanup(first.synchronous_cleanup().iter().chain(next.synchronous_cleanup()).cloned())
        .with_normal_completion(normal);

    let reports = [first.completion_reports(), next.completion_reports()];

    if normal {
        let effects = first.normal_effects().iter().chain(next.normal_effects()).cloned();

        let cells = if next.normal_effects().is_empty() {
            &first
        } else {
            &next
        };

        let cell_changes =
            bray_symbols::common_cell_changes(cells.captured_values().iter().map(|row| row.cell_changes.as_ref()));

        let stored = [first.stored_values(), next.stored_values()];

        let report = reports.iter().any(Option::is_some).then(|| {
            bray_base::sorted_unique_shared_slice(
                reports
                    .iter()
                    .flatten()
                    .flat_map(|report| report.iter().cloned())
                    .map(bray_symbols::ReportRequirement::unconditional),
            )
        });

        result = result.with_captured_values([bray_symbols::CapturedValueOutcome::new(None, [])
            .with_effects(effects.map(bray_symbols::GuardedEffect::unconditional))
            .with_cell_changes(cell_changes)
            .with_storage([], stored.iter().flat_map(|values| values.iter().cloned()))
            .with_report(report)]);
    }

    let failures = |contract: &DependencyContractTemplateData| {
        contract.failure_outcomes().map(<[_]>::to_vec).unwrap_or_else(|| {
            vec![bray_symbols::CapturedFailureOutcome {
                kind: None,
                guard: None,
                report: None,
                effects: Some(
                    contract
                        .effects()
                        .iter()
                        .cloned()
                        .map(bray_symbols::GuardedEffect::unconditional)
                        .collect(),
                ),
                cell_changes: None,
                writes: std::sync::Arc::new([]),
                references: std::sync::Arc::new([]),
                stored_values: std::sync::Arc::new([]),
            }]
        })
    };

    let mut outcomes = failures(&first);

    if first.normal_completion() {
        outcomes.extend(failures(&next).into_iter().map(|mut row| {
            let effects = row.effects.as_deref().map_or_else(
                || {
                    next.effects()
                        .iter()
                        .cloned()
                        .map(bray_symbols::GuardedEffect::unconditional)
                        .collect()
                },
                <[_]>::to_vec,
            );

            row.effects = Some(bray_symbols::guarded_effects(
                first
                    .normal_effects()
                    .iter()
                    .cloned()
                    .map(bray_symbols::GuardedEffect::unconditional)
                    .chain(effects),
            ));

            if let Some(completed) = &reports[0] {
                row.report = Some(bray_base::sorted_unique_shared_slice(
                    completed
                        .iter()
                        .cloned()
                        .map(bray_symbols::ReportRequirement::unconditional)
                        .chain(row.report.as_deref().into_iter().flatten().cloned()),
                ));
            }

            row
        }));
    }

    result.with_failure_outcomes(Some(outcomes))
}
