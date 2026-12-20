use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};
use bray_bound_tree::StorageProjection;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{DependencyProjection, TypeData, TypeId};

/// Resolves one checked value projection while preserving declaration diagnostics and substitution.
pub(crate) fn projected_value_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    owner: TypeId,
    projection: DependencyProjection,
) -> Result<DiagnosticResult<Option<TypeId>>, CheckerQueryError<C::UpstreamError>> {
    let owner = request.semantic_values().unborrowed_type(owner);

    let data = request.semantic_values().type_data(owner);

    let mut diagnostics = DiagnosticBag::new();

    let ty = match (data, projection) {
        (TypeData::Error, _) => Some(owner),
        (_, DependencyProjection::UninitPayload) => {
            request.available_compiler_known_symbols().unary_representation_argument(
                request.semantic_values(),
                bray_compiler_known::RepresentationRole::Uninit,
                owner,
            )
        }
        (TypeData::OwnedIndirection { target, .. }, DependencyProjection::OwnedTarget) => Some(*target),
        (TypeData::Named { definition, substitution }, DependencyProjection::OwnedTarget) => {
            request
                .context()
                .raw_buffer_element(*definition, *substitution)?
                .map(|element| {
                    // This is the allocation's storage shape, not proof of an initialized slice.
                    request
                        .semantic_values()
                        .intern_type(TypeData::Slice(element))
                        .expect("recognized buffer element has a slice storage type")
                })
        }
        (TypeData::Generator(element), DependencyProjection::OwnedTarget) => Some(
            request
                .semantic_values()
                .intern_type(TypeData::Slice(*element))
                .expect("generator owns contiguous element storage"),
        ),
        (_, DependencyProjection::AddressTarget) => (crate::representation::reference_kind(request, owner)
            == Some(bray_symbols::DependencyReferenceKind::Address))
        .then(|| crate::representation::reference_target_type(request, owner))
        .flatten(),
        (TypeData::Nullable(target), DependencyProjection::NullableValue) => Some(*target),
        (
            TypeData::Array { .. } | TypeData::Slice(_),
            DependencyProjection::Element(_) | DependencyProjection::AnyElement,
        ) => sequence_element_type(request, owner),
        (TypeData::Tuple(elements), DependencyProjection::TupleElement(index)) => {
            usize::try_from(index.raw()).ok().and_then(|index| elements.get(index)).copied()
        }
        (TypeData::Named { definition, substitution }, projection) => {
            let member = match (*definition, projection) {
                (bray_symbols::NamedTypeSymbolId::Struct(structure), DependencyProjection::ProductField(field))
                    if request
                        .context()
                        .struct_field(field)?
                        .is_some_and(|field| field.containing_symbol() == structure.into()) =>
                {
                    Some(field.into())
                }
                (
                    bray_symbols::NamedTypeSymbolId::Union(union),
                    DependencyProjection::UnionPayloadField { variant, field },
                ) if request
                    .context()
                    .union_variant(variant)?
                    .is_some_and(|variant| variant.containing_symbol() == union.into()) =>
                {
                    Some(field.into())
                }
                _ => None,
            };

            let queried = member
                .map(|member| request.context().storage_declaration_type(member))
                .transpose()?;

            let template = queried.as_ref().map(|queried| {
                diagnostics.add_range(queried.diagnostics().iter().cloned());

                queried.value()
            });

            if let Some(template) = template {
                let checked = crate::constant::checked_substituted_type(request, template, *substitution)?;

                let (ty, type_diagnostics) = checked.into_parts();

                diagnostics.add_range(type_diagnostics);

                ty
            } else {
                None
            }
        }
        _ => None,
    };

    Ok(DiagnosticResult::new(ty, diagnostics))
}

/// Prepares the dereference steps of a checked projection path once for its consumers.
/// A selected access can additionally require dereferencing the final value to its reached type.
pub(crate) fn reference_path<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    projections: std::sync::Arc<[StorageProjection]>,
    reached: Option<TypeId>,
) -> Result<Option<(TypeId, bray_bound_tree::StorageReferencePath)>, CheckerQueryError<C::UpstreamError>> {
    prepare_reference_path(request, ty, projections, reached, None)
}

fn prepare_reference_path<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    mut ty: TypeId,
    projections: std::sync::Arc<[StorageProjection]>,
    reached: Option<TypeId>,
    reads: Option<&[u32]>,
) -> crate::CheckerQueryResult<Option<(TypeId, bray_bound_tree::StorageReferencePath)>, C::UpstreamError> {
    use bray_bound_tree::StorageReferenceStep;

    let mut steps = Vec::new();
    let mut reads = reads.map(|reads| reads.iter().copied().peekable());
    let mut address_reads = Vec::new();

    for index in 0..=projections.len() {
        if let Some(reads) = &mut reads {
            while reads.next_if(|position| *position as usize == index).is_some() {
                let offset = index + address_reads.len();

                if let TypeData::Borrow { kind, target } = *request.semantic_values().type_data(ty) {
                    ty = target;
                    steps.push(StorageReferenceStep::ReadBorrow { index: offset, target, mode: kind });
                } else {
                    let Some(target) = address_target_type(request, ty) else {
                        return Ok(None);
                    };

                    ty = target;
                    address_reads.push(index);
                    steps.push(StorageReferenceStep::ReadAddress { index: offset, target });
                }
            }
        } else {
            while let TypeData::Borrow { kind, target } = *request.semantic_values().type_data(ty) {
                if index == projections.len() && reached.is_none_or(|reached| reached == ty) {
                    break;
                }

                ty = target;
                steps.push(StorageReferenceStep::ReadBorrow { index, target, mode: kind });
            }
        }

        if let Some(projection) = projections.get(index) {
            let index = index + address_reads.len();

            if projection.is_raw_place() {
                let Some(target) = address_target_type(request, ty) else {
                    return Ok(None);
                };

                ty = match projection {
                    StorageProjection::AddressRange { .. } => request
                        .semantic_values()
                        .intern_type(TypeData::Slice(target))
                        .expect("a raw element type belongs to the same semantic store"),
                    _ => target,
                };

                steps.push(StorageReferenceStep::ReadAddress { index, target: ty });
                continue;
            }

            let projected = projected_storage_type(request, ty, *projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            if *projection == StorageProjection::OwnedTarget {
                let pointer = crate::representation::raw_buffer_pointer(request, ty)?;

                steps.push(StorageReferenceStep::Backing { index, target: projected, pointer });
            }

            ty = projected;
        }
    }

    assert!(
        reads.as_mut().is_none_or(|reads| reads.peek().is_none()),
        "effect reads lie within the checked route"
    );

    let projections = if address_reads.is_empty() {
        projections
    } else {
        let mut reads = address_reads.into_iter().peekable();

        (0..=projections.len())
            .flat_map(|index| {
                let count = std::iter::from_fn(|| reads.next_if_eq(&index)).count();

                std::iter::repeat_n(StorageProjection::AddressTarget, count).chain(projections.get(index).copied())
            })
            .collect()
    };

    Ok(Some((
        ty,
        bray_bound_tree::StorageReferencePath::new(projections, steps.into()),
    )))
}

fn address_target_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Option<TypeId> {
    if crate::representation::reference_kind(request, ty) != Some(bray_symbols::DependencyReferenceKind::Address) {
        return None;
    }

    crate::representation::reference_target_type(request, ty)
}

/// Selects the storage component that a component of a constant term names.
pub(crate) fn constant_storage_projection(
    projection: bray_symbols::ConstantProjectionKind,
) -> Option<StorageProjection> {
    use bray_symbols::ConstantProjectionKind;

    Some(match projection {
        ConstantProjectionKind::ProductField(field) => StorageProjection::ProductField(field),
        ConstantProjectionKind::UnionPayloadField { variant, field } => {
            StorageProjection::ActiveUnionPayloadField { variant, field }
        }
        ConstantProjectionKind::NullableValue => StorageProjection::NullableValue,
        ConstantProjectionKind::TupleElement(index) => StorageProjection::TupleElement(index),
        ConstantProjectionKind::ArrayElementOrdinal(index) => StorageProjection::ElementFromStart(index),
        ConstantProjectionKind::ArrayElement(_) | ConstantProjectionKind::ArraySlice { .. } => return None,
    })
}

/// Returns the component of a constant term that names a storage component.
pub(crate) fn constant_projection(projection: StorageProjection) -> Option<bray_symbols::ConstantProjectionKind> {
    use bray_symbols::ConstantProjectionKind;

    Some(match projection {
        StorageProjection::ProductField(field) => ConstantProjectionKind::ProductField(field),
        StorageProjection::ActiveUnionPayloadField { variant, field } => {
            ConstantProjectionKind::UnionPayloadField { variant, field }
        }
        StorageProjection::NullableValue => ConstantProjectionKind::NullableValue,
        StorageProjection::TupleElement(index) => ConstantProjectionKind::TupleElement(index),
        StorageProjection::ElementFromStart(index) => ConstantProjectionKind::ArrayElementOrdinal(index),
        _ => return None,
    })
}

/// Resolves a checked storage component using its established declaration and substitution.
pub fn projected_storage_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    owner: TypeId,
    projection: StorageProjection,
) -> Result<DiagnosticResult<Option<TypeId>>, CheckerQueryError<C::UpstreamError>> {
    let projection = match projection {
        StorageProjection::ProductField(field) => DependencyProjection::ProductField(field),
        StorageProjection::TupleElement(index) => DependencyProjection::TupleElement(index),
        StorageProjection::NullableValue => DependencyProjection::NullableValue,
        StorageProjection::OwnedTarget => DependencyProjection::OwnedTarget,
        StorageProjection::UninitPayload => DependencyProjection::UninitPayload,
        StorageProjection::AddressTarget | StorageProjection::AddressElement(_) => DependencyProjection::AddressTarget,
        StorageProjection::AddressRange { .. } => {
            let element = projected_storage_type(request, owner, StorageProjection::AddressTarget)?;

            return Ok(element.map(|element| {
                element.map(|element| {
                    request
                        .semantic_values()
                        .intern_type(TypeData::Slice(element))
                        .expect("a raw element type belongs to the same semantic store")
                })
            }));
        }
        StorageProjection::ActiveUnionPayloadField { variant, field } => {
            DependencyProjection::UnionPayloadField { variant, field }
        }
        StorageProjection::Element(_)
        | StorageProjection::ElementFromInput(_)
        | StorageProjection::AnyElement
        | StorageProjection::ElementFromStart(_)
        | StorageProjection::ElementFromEnd(_) => DependencyProjection::AnyElement,
        StorageProjection::SliceRange { .. } => {
            let slice = sequence_element_type(request, owner).map(|element| {
                request
                    .semantic_values()
                    .intern_type(TypeData::Slice(element))
                    .expect("checked sequence element belongs to the same semantic store")
            });

            return Ok(DiagnosticResult::new(slice, DiagnosticBag::new()));
        }
    };

    projected_value_type(request, owner, projection)
}

fn sequence_element_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    owner: TypeId,
) -> Option<TypeId> {
    match request
        .semantic_values()
        .type_data(request.semantic_values().unborrowed_type(owner))
    {
        TypeData::Array { element, .. } | TypeData::Slice(element) => Some(*element),
        _ => None,
    }
}

/// Canonicalizes built-in literal selectors at storage planning, before alias analysis.
pub(super) fn element_projection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    literals: &bray_bound_tree::CheckedLiteralValues,
    selector: bray_bound_tree::BoundExpressionId,
) -> StorageProjection {
    let index = literals.expression(selector).and_then(|value| {
        let value = request.semantic_values().constant_value_data(value);

        match value.kind() {
            bray_symbols::ConstantValueKind::Integer(index) => {
                index.to_u64().and_then(|index| u32::try_from(index).ok())
            }
            _ => None,
        }
    });

    match index {
        Some(index) => StorageProjection::ElementFromStart(bray_symbols::SymbolOrdinal::new(index)),
        None => StorageProjection::Element(selector),
    }
}
