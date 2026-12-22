use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};
use bray_bound_tree::StorageProjection;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{TypeData, TypeId};

/// Resolves a checked storage component using its established declaration and substitution.
pub fn projected_storage_type<C: CheckerRequestContext + ?Sized>(
    context: &C,
    owner: TypeId,
    projection: StorageProjection,
) -> Result<DiagnosticResult<Option<TypeId>>, CheckerQueryError<C::UpstreamError>> {
    let owner = context.semantic_values().unborrowed_type(owner);

    let data = context.semantic_values().type_data(owner);

    let mut diagnostics = DiagnosticBag::new();

    let slice_of = |element| {
        context
            .semantic_values()
            .intern_type(TypeData::Slice(element))
            .expect("an element type belongs to the same semantic store")
    };

    let ty = match (data, projection) {
        (TypeData::Error, _) => Some(owner),
        (_, StorageProjection::UninitPayload) => {
            context.available_compiler_known_symbols().unary_representation_argument(
                context.semantic_values(),
                bray_compiler_known::RepresentationRole::Uninit,
                owner,
            )
        }
        (TypeData::OwnedIndirection { target, .. }, StorageProjection::OwnedTarget) => Some(*target),
        (TypeData::Named { definition, substitution }, StorageProjection::OwnedTarget) => {
            context
                .raw_buffer_element(*definition, *substitution)?
                // This is the allocation's storage shape, not proof of an initialized slice.
                .map(slice_of)
        }
        (TypeData::Generator(element), StorageProjection::OwnedTarget) => Some(slice_of(*element)),
        (_, StorageProjection::AddressTarget | StorageProjection::AddressElement(_)) => {
            address_target_type(context, owner)
        }
        (_, StorageProjection::AddressRange { .. }) => address_target_type(context, owner).map(slice_of),
        (_, StorageProjection::SliceRange { .. }) => sequence_element_type(context, owner).map(slice_of),
        (TypeData::Nullable(target), StorageProjection::NullableValue) => Some(*target),
        (
            TypeData::Array { .. } | TypeData::Slice(_),
            StorageProjection::Element(_)
            | StorageProjection::ElementFromInput(_)
            | StorageProjection::AnyElement
            | StorageProjection::ElementFromStart(_)
            | StorageProjection::ElementFromEnd(_),
        ) => sequence_element_type(context, owner),
        (TypeData::Tuple(elements), StorageProjection::TupleElement(index)) => {
            usize::try_from(index.raw()).ok().and_then(|index| elements.get(index)).copied()
        }
        // Source can't name the bounds of a range. Its representation is a pair of them.
        (TypeData::Named { .. }, StorageProjection::TupleElement(_)) => {
            context.available_compiler_known_symbols().unary_representation_argument(
                context.semantic_values(),
                bray_compiler_known::RepresentationRole::Range,
                owner,
            )
        }
        (TypeData::Named { definition, substitution }, projection) => {
            let member = match (*definition, projection) {
                (bray_symbols::NamedTypeSymbolId::Struct(structure), StorageProjection::ProductField(field))
                    if context
                        .struct_field(field)?
                        .is_some_and(|field| field.containing_symbol() == structure.into()) =>
                {
                    Some(field.into())
                }
                (
                    bray_symbols::NamedTypeSymbolId::Union(union),
                    StorageProjection::ActiveUnionPayloadField { variant, field },
                ) if context
                    .union_variant(variant)?
                    .is_some_and(|variant| variant.containing_symbol() == union.into()) =>
                {
                    Some(field.into())
                }
                _ => None,
            };

            let queried = member.map(|member| context.storage_declaration_type(member)).transpose()?;

            let template = queried.as_ref().map(|queried| {
                diagnostics.add_range(queried.diagnostics().iter().cloned());

                queried.value()
            });

            if let Some(template) = template {
                let checked = crate::constant::checked_substituted_type(context, template, *substitution)?;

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
                    let Some(target) = address_target_type(request.context(), ty) else {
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
                let Some(target) = address_target_type(request.context(), ty) else {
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

            let projected = projected_storage_type(request.context(), ty, *projection)?;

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

fn address_target_type<C: CheckerRequestContext + ?Sized>(context: &C, ty: TypeId) -> Option<TypeId> {
    if !crate::representation::is_raw_address(context, ty) {
        return None;
    }

    crate::representation::reference_target_type(context, ty)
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

fn sequence_element_type<C: CheckerRequestContext + ?Sized>(context: &C, owner: TypeId) -> Option<TypeId> {
    match context
        .semantic_values()
        .type_data(context.semantic_values().unborrowed_type(owner))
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
