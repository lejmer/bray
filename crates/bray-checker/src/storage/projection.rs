use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};
use bray_bound_tree::StorageProjection;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{DependencyProjection, TypeData, TypeId};

pub(crate) fn paths_at_root<V>(
    paths: &std::collections::BTreeMap<bray_bound_tree::StoragePath, V>,
    root: Option<bray_bound_tree::StorageIdentityId>,
) -> impl Iterator<Item = (&bray_bound_tree::StoragePath, &V)> + Clone {
    use std::ops::Bound;

    let start = root.map_or(Bound::Unbounded, |root| {
        Bound::Included(bray_bound_tree::StoragePath::root(root))
    });

    paths.range((start, Bound::Unbounded))
        .take_while(move |(path, _)| root.is_none_or(|root| path.root == root))
}

/// Tests separation of the actual backing selected from two admitted buffer owners.
pub(crate) fn buffer_backings_disjoint(
    values: &bray_symbols::SemanticValueStore,
    storage: &bray_bound_tree::StoragePlan,
    left: &bray_bound_tree::StorageTarget,
    right: &bray_bound_tree::StorageTarget,
) -> bool {
    use bray_bound_tree::{StorageOrigin, StoragePath, StorageRelationship};
    use bray_symbols::{BorrowKind, DependencyReferenceKind};

    if !left.is_exact() || !right.is_exact() {
        return false;
    }

    if left.relationship_in_slots(right, storage.identities()) == StorageRelationship::Disjoint {
        return true;
    }

    let exclusive_input = |target: &bray_bound_tree::StorageTarget| {
        let StorageOrigin::Entry { reference, layer: 1, kind: DependencyReferenceKind::Borrow, projections } = &target.origin
        else { return None; };

        let (StorageProjection::OwnedTarget, owner_path) = projections.split_last()? else { return None; };

        let ty = storage.storage_type(reference.root)?;

        (reference.projections.is_empty() && StoragePath::inline_projections(owner_path)
            && matches!(values.type_data(ty), TypeData::Borrow { kind: BorrowKind::Mutable, .. }))
            .then_some(reference.root)
    };

    // Entry permissions separate the inline owners. The selected backings belong
    // to those linear owners and preserve that separation across the relocation.
    matches!((exclusive_input(left), exclusive_input(right)), (Some(left), Some(right)) if left != right)
}

pub(crate) fn static_subject_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    root: bray_symbols::DependencySubjectRoot,
) -> crate::CheckerQueryResult<Option<TypeId>, C::UpstreamError> {
    let values = request.semantic_values();

    let Some(declaration) = root.static_declaration(values) else {
        return Ok(None);
    };

    let declared = request.context().storage_declaration_type(declaration.into())?;
    let constants = request.checked_constant_terms(declared.value())?;
    let ty = crate::constant::resolve_type_expression_template(values, declared.value(), constants.value());

    if let (Some(ty), bray_symbols::DependencySubjectRoot::StaticInstance(reference, _)) = (ty, root) {
        let selected = values.static_reference(reference);

        let ty = values.substitute_type(ty, selected.substitution())
            .expect("selected static type retains its checked specialization");

        return Ok(Some(ty));
    }

    Ok(ty)
}

/// Selects a pattern component relative to its already evaluated expression.
pub(crate) fn expression_storage_projections(
    storage: &bray_bound_tree::StoragePlan,
    expression: bray_bound_tree::BoundExpressionId,
    access: bray_bound_tree::StorageAccessId,
) -> Option<&[StorageProjection]> {
    let source = storage.node_plans(expression.into())
        .filter(|source| storage.access_contains(source.access(), access))
        .max_by_key(|source| storage.resolved_projections(source.access()).map_or(0, <[_]>::len));

    let source_path = source.and_then(|source| storage.resolved_projections(source.access()))
        .unwrap_or_default();

    storage.resolved_projections(access)?.strip_prefix(source_path)
}

/// The present-value projections introduced by a checked nullable adaptation.
pub(crate) fn nullable_wrapping(
    values: &bray_symbols::SemanticValueStore,
    source: TypeId,
    mut target: TypeId,
) -> Option<Vec<StorageProjection>> {
    let mut projections = Vec::new();

    while target != source {
        let data = values.type_data(target);

        let TypeData::Nullable(inner) = data else {
            return None;
        };

        projections.push(StorageProjection::NullableValue);
        target = *inner;
    }

    Some(projections)
}

/// Selects caller storage through the wrappers introduced by a checked input conversion.
/// Selecting the whole new wrapper retains the underlying value's dependencies.
pub(crate) fn unadapted_projections<'p>(
    values: &bray_symbols::SemanticValueStore,
    conversion: Option<&bray_bound_tree::SelectedConversion>,
    mut projections: &'p [DependencyProjection],
) -> Option<&'p [DependencyProjection]> {
    let Some(conversion) = conversion.filter(|conversion| {
        matches!(conversion.target(), bray_bound_tree::ConversionTarget::NullablePresent)
    }) else { return Some(projections); };

    let mut target = conversion.target_type();

    while target != conversion.source_type() {
        let TypeData::Nullable(inner) = *values.type_data(target) else {
            panic!("checked nullable adaptation retains its introduced layers: {conversion:?}");
        };

        if projections.is_empty() { return Some(projections); }

        projections = projections.strip_prefix(&[DependencyProjection::NullableValue])?;
        target = inner;
    }

    Some(projections)
}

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
        (_, DependencyProjection::UninitPayload) => request
            .available_compiler_known_symbols()
            .unary_representation_argument(
                request.semantic_values(), bray_compiler_known::RepresentationRole::Uninit, owner,
            ),
        (TypeData::OwnedIndirection { target, .. }, DependencyProjection::OwnedTarget) => {
            Some(*target)
        }
        (
            TypeData::Named {
                definition,
                substitution,
            },
            DependencyProjection::OwnedTarget,
        ) => request
            .context()
            .raw_buffer_element(*definition, *substitution)?
            .map(|element| {
                // This is the allocation's storage shape, not proof of an initialized slice.
                request
                    .semantic_values()
                    .intern_type(TypeData::Slice(element))
                    .expect("recognized buffer element has a slice storage type")
            }),
        (TypeData::Generator(element), DependencyProjection::OwnedTarget) => Some(
            request
                .semantic_values()
                .intern_type(TypeData::Slice(*element))
                .expect("generator owns contiguous element storage"),
        ),
        (_, DependencyProjection::AddressTarget) =>
            (crate::representation::reference_kind(request, owner) == Some(bray_symbols::DependencyReferenceKind::Address))
                .then(|| crate::representation::reference_target_type(request, owner)).flatten(),
        (TypeData::Nullable(target), DependencyProjection::NullableValue) => Some(*target),
        (TypeData::Array { .. } | TypeData::Slice(_), DependencyProjection::Element(_) | DependencyProjection::AnyElement) => {
            sequence_element_type(request, owner)
        }
        (TypeData::Tuple(elements), DependencyProjection::TupleElement(index)) => {
            usize::try_from(index.raw())
                .ok()
                .and_then(|index| elements.get(index))
                .copied()
        }
        (
            TypeData::Named {
                definition,
                substitution,
            },
            projection,
        ) => {
            let member = match (*definition, projection) {
                (
                    bray_symbols::NamedTypeSymbolId::Struct(structure),
                    DependencyProjection::ProductField(field),
                ) if request
                    .context()
                    .struct_field(field)?
                    .is_some_and(|field| field.containing_symbol() == structure.into()) =>
                {
                    Some(field.into())
                }
                (
                    bray_symbols::NamedTypeSymbolId::Union(union),
                    DependencyProjection::UnionPayloadField(field),
                ) => {
                    let variant = request
                        .context()
                        .union_payload_field(field)?
                        .and_then(|field| match field.containing_symbol() {
                            bray_symbols::AnySymbolId::UnionVariant(variant) => Some(variant),
                            _ => None,
                        });

                    match variant {
                        Some(variant)
                            if request.context().union_variant(variant)?.is_some_and(
                                |variant| variant.containing_symbol() == union.into(),
                            ) =>
                        {
                            Some(field.into())
                        }
                        _ => None,
                    }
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
                let checked =
                    crate::constant::checked_substituted_type(request, template, *substitution)?;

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

/// Resolves an owning component without reconstructing an indexed value expression.
pub(crate) fn projected_owned_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    owner: TypeId,
    projection: bray_symbols::ConstantProjectionKind,
) -> Result<DiagnosticResult<Option<TypeId>>, CheckerQueryError<C::UpstreamError>> {
    use bray_symbols::ConstantProjectionKind;

    let projection = match projection {
        ConstantProjectionKind::ProductField(field) => DependencyProjection::ProductField(field),
        ConstantProjectionKind::UnionPayloadField(field) => DependencyProjection::UnionPayloadField(field),
        ConstantProjectionKind::TupleElement(index) => DependencyProjection::TupleElement(index),
        ConstantProjectionKind::NullableValue => DependencyProjection::NullableValue,
        ConstantProjectionKind::ArrayElementOrdinal(_) => DependencyProjection::AnyElement,
        _ => unreachable!("checked ownership path contains only owning projections"),
    };

    projected_value_type(request, owner, projection)
}

/// Prepares the dereference steps of a checked projection path once for its consumers.
/// A selected access can additionally require dereferencing the final value to its reached type.
pub(crate) fn reference_path<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    projections: std::sync::Arc<[StorageProjection]>,
    reached: Option<TypeId>,
) -> Result<
    Option<(TypeId, bray_bound_tree::StorageReferencePath)>,
    CheckerQueryError<C::UpstreamError>,
> {
    prepare_reference_path(request, ty, projections, reached, None)
}

/// A portable effect records the exact number and position of descriptor reads.
pub(crate) fn effect_reference_path<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    projections: std::sync::Arc<[StorageProjection]>,
    reads: &[u32],
) -> crate::CheckerQueryResult<Option<(TypeId, bray_bound_tree::StorageReferencePath)>, C::UpstreamError> {
    prepare_reference_path(request, ty, projections, None, Some(reads))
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
                    let Some(target) = address_target_type(request, ty) else { return Ok(None); };

                    ty = target;
                    address_reads.push(index);
                    steps.push(StorageReferenceStep::ReadAddress { index: offset, target });
                }
            }
        } else {
            while let TypeData::Borrow { kind, target } = *request.semantic_values().type_data(ty) {
                if index == projections.len() && reached.is_none_or(|reached| reached == ty) { break; }

                ty = target;
                steps.push(StorageReferenceStep::ReadBorrow { index, target, mode: kind });
            }
        }

        if let Some(projection) = projections.get(index) {
            let index = index + address_reads.len();

            if *projection == StorageProjection::AddressTarget {
                let Some(target) = address_target_type(request, ty) else { return Ok(None); };

                ty = target;
                steps.push(StorageReferenceStep::ReadAddress { index, target: ty });
                continue;
            }

            let projected = projected_storage_type(request, ty, *projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            if *projection == StorageProjection::OwnedTarget {
                let pointer = crate::representation::raw_buffer_fields(request, ty)?.map(|fields| fields.pointer);

                steps.push(StorageReferenceStep::Backing { index, target: projected, pointer });
            }

            ty = projected;
        }
    }

    assert!(reads.as_mut().is_none_or(|reads| reads.peek().is_none()), "effect reads lie within the checked route");

    let projections = if address_reads.is_empty() {
        projections
    } else {
        let mut reads = address_reads.into_iter().peekable();

        (0..=projections.len()).flat_map(|index| {
            let count = std::iter::from_fn(|| reads.next_if_eq(&index)).count();

            std::iter::repeat_n(StorageProjection::AddressTarget, count).chain(projections.get(index).copied())
        }).collect()
    };

    Ok(Some((
        ty,
        bray_bound_tree::StorageReferencePath::new(projections, steps.into()),
    )))
}

fn address_target_type<C: CheckerRequestContext + ?Sized>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<TypeId> {
    if crate::representation::reference_kind(request, ty) != Some(bray_symbols::DependencyReferenceKind::Address) { return None; }

    crate::representation::reference_target_type(request, ty)
}

pub(crate) fn resolve_storage_projections<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projections: &[DependencyProjection],
) -> crate::CheckerQueryResult<Option<Vec<StorageProjection>>, C::UpstreamError> {
    resolve_projections(request, projections, false)
}

pub(crate) fn resolve_effect_projections<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projections: &[DependencyProjection],
) -> crate::CheckerQueryResult<Option<Vec<StorageProjection>>, C::UpstreamError> {
    resolve_projections(request, projections, true)
}

fn resolve_projections<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projections: &[DependencyProjection],
    bind_inputs: bool,
) -> crate::CheckerQueryResult<Option<Vec<StorageProjection>>, C::UpstreamError> {
    convert_projections(request.semantic_values(), projections, bind_inputs, |field| {
        Ok(request
            .union_payload_field(field)?
            .expect("checked field projection retains its declaration")
            .variant())
    })
}

pub(crate) fn owned_storage_projections(
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
    projections: &[bray_symbols::ConstantProjectionKind],
) -> Vec<StorageProjection> {
    projections.iter().map(|projection| owned_storage_projection(dependencies, *projection)).collect()
}

/// Translates a shared normal-return mask using its already checked projection identities.
pub(crate) fn owned_storage_preservation(
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
    preservation: &bray_symbols::DependencyValuePreservation<bray_symbols::ConstantProjectionKind>,
) -> bray_symbols::DependencyValuePreservation<StorageProjection> {
    preservation.try_map_projections(&mut |projection| {
        Ok::<_, std::convert::Infallible>(owned_storage_projection(dependencies, *projection))
    }).expect("checked ownership masks retain their prepared projections")
}

pub(crate) fn resolve_owned_storage_projections<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projections: &[bray_symbols::ConstantProjectionKind],
) -> crate::CheckerQueryResult<Vec<StorageProjection>, C::UpstreamError> {
    projections.iter().map(|projection| resolve_owned_storage_projection(request, *projection)).collect()
}

fn resolve_owned_storage_projection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projection: bray_symbols::ConstantProjectionKind,
) -> crate::CheckerQueryResult<StorageProjection, C::UpstreamError> {
    map_owned_storage_projection(projection, &mut |field| {
        Ok(request.union_payload_field(field)?
            .expect("checked owning field retains its variant").variant())
    })
}

fn owned_storage_projection(
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
    projection: bray_symbols::ConstantProjectionKind,
) -> StorageProjection {
    map_owned_storage_projection(projection, &mut |field| {
        Ok::<_, std::convert::Infallible>(dependencies.projection_variant(field))
    }).unwrap_or_else(|error| match error {})
}

fn map_owned_storage_projection<E>(
    projection: bray_symbols::ConstantProjectionKind,
    variant: &mut impl FnMut(bray_symbols::UnionPayloadFieldSymbolId) -> Result<bray_symbols::UnionVariantSymbolId, E>,
) -> Result<StorageProjection, E> {
    Ok(match projection {
        bray_symbols::ConstantProjectionKind::ProductField(field) => StorageProjection::ProductField(field),
        bray_symbols::ConstantProjectionKind::UnionPayloadField(field) => StorageProjection::ActiveUnionPayloadField {
            variant: variant(field)?, field,
        },
        bray_symbols::ConstantProjectionKind::NullableValue => StorageProjection::NullableValue,
        bray_symbols::ConstantProjectionKind::TupleElement(ordinal) => StorageProjection::TupleElement(ordinal),
        bray_symbols::ConstantProjectionKind::ArrayElementOrdinal(ordinal) => StorageProjection::ElementFromStart(ordinal),
        _ => unreachable!("checked transfer contains only owning projections"),
    })
}

pub(crate) fn storage_projections(
    values: &bray_symbols::SemanticValueStore,
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
    projections: &[DependencyProjection],
) -> Option<Vec<StorageProjection>> {
    convert_projections(values, projections, false, |field| {
        Ok::<_, std::convert::Infallible>(dependencies.projection_variant(field))
    })
    .unwrap_or_else(|error| match error {})
}

fn convert_projections<E>(
    values: &bray_symbols::SemanticValueStore,
    projections: &[DependencyProjection],
    bind_inputs: bool,
    mut variant: impl FnMut(
        bray_symbols::UnionPayloadFieldSymbolId,
    ) -> Result<bray_symbols::UnionVariantSymbolId, E>,
) -> Result<Option<Vec<StorageProjection>>, E> {
    let mut result = Vec::with_capacity(projections.len());

    for projection in projections {
        result.push(match *projection {
            DependencyProjection::ProductField(field) => StorageProjection::ProductField(field),
            DependencyProjection::TupleElement(index) => StorageProjection::TupleElement(index),
            DependencyProjection::NullableValue => StorageProjection::NullableValue,
            DependencyProjection::OwnedTarget => StorageProjection::OwnedTarget,
            DependencyProjection::UninitPayload => StorageProjection::UninitPayload,
            DependencyProjection::AnyElement => StorageProjection::AnyElement,
            DependencyProjection::AddressTarget => StorageProjection::AddressTarget,
            DependencyProjection::UnionPayloadField(field) => {
                StorageProjection::ActiveUnionPayloadField {
                    variant: variant(field)?,
                    field,
                }
            }
            DependencyProjection::Element(term) => {
                if bind_inputs && let bray_symbols::ConstantTermData::CallableArgument(ordinal) = *values.constant_term_data(term) {
                    result.push(StorageProjection::ElementFromInput(ordinal));
                    continue;
                }

                let Some(index) = constant_index(values, term) else {
                    return Ok(None);
                };

                StorageProjection::ElementFromStart(index)
            }
        });
    }

    Ok(Some(result))
}

/// The element ordinal that a constant array selector names.
fn constant_index(
    values: &bray_symbols::SemanticValueStore,
    term: bray_symbols::ConstantTermId,
) -> Option<bray_symbols::SymbolOrdinal> {
    let bray_symbols::ConstantTermData::Value(value) = values.constant_term_data(term) else {
        return None;
    };

    let bray_symbols::ConstantValueKind::Integer(index) = values.constant_value_data(*value).kind() else {
        return None;
    };

    index.to_u64().and_then(|index| u32::try_from(index).ok()).map(bray_symbols::SymbolOrdinal::new)
}

/// Selects the component of an execution value that a portable path component names.
pub(crate) fn dependency_value_projection(
    values: &bray_symbols::SemanticValueStore,
    projection: DependencyProjection,
) -> Option<bray_symbols::ConstantProjectionKind> {
    use bray_symbols::ConstantProjectionKind;

    Some(match projection {
        DependencyProjection::ProductField(field) => ConstantProjectionKind::ProductField(field),
        DependencyProjection::UnionPayloadField(field) => ConstantProjectionKind::UnionPayloadField(field),
        DependencyProjection::TupleElement(index) => ConstantProjectionKind::TupleElement(index),
        DependencyProjection::NullableValue => ConstantProjectionKind::NullableValue,
        DependencyProjection::Element(term) => ConstantProjectionKind::ArrayElementOrdinal(constant_index(values, term)?),
        DependencyProjection::AnyElement
        | DependencyProjection::AddressTarget
        | DependencyProjection::OwnedTarget
        | DependencyProjection::UninitPayload => return None,
    })
}

/// Returns the portable path component that selects a component of an execution value.
pub(crate) fn value_dependency_projection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projection: bray_symbols::ConstantProjectionKind,
) -> Option<DependencyProjection> {
    use bray_symbols::ConstantProjectionKind;

    match projection {
        ConstantProjectionKind::ProductField(field) => Some(DependencyProjection::ProductField(field)),
        ConstantProjectionKind::UnionPayloadField(field) => Some(DependencyProjection::UnionPayloadField(field)),
        ConstantProjectionKind::TupleElement(index) => Some(DependencyProjection::TupleElement(index)),
        ConstantProjectionKind::NullableValue => Some(DependencyProjection::NullableValue),
        ConstantProjectionKind::ArrayElement(index) => Some(DependencyProjection::Element(index)),
        ConstantProjectionKind::ArrayElementOrdinal(index) => {
            dependency_projection(request, StorageProjection::ElementFromStart(index))
        }
        ConstantProjectionKind::ArraySlice { .. } => None,
    }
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
        StorageProjection::AddressTarget => DependencyProjection::AddressTarget,
        StorageProjection::ActiveUnionPayloadField { field, .. } => {
            DependencyProjection::UnionPayloadField(field)
        }
        StorageProjection::Element(_)
        | StorageProjection::ElementFromInput(_)
        | StorageProjection::AnyElement
        | StorageProjection::ElementFromStart(_)
        | StorageProjection::ElementFromEnd(_) => {
            return Ok(DiagnosticResult::new(
                sequence_element_type(request, owner),
                DiagnosticBag::new(),
            ));
        }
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

pub(crate) fn dependency_projections<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projections: &[StorageProjection],
) -> Option<Vec<DependencyProjection>> {
    projections
        .iter()
        .copied()
        .map(|projection| dependency_projection(request, projection))
        .collect()
}

/// Returns the portable path component of an actual evaluated value.
pub(crate) fn dependency_projection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projection: StorageProjection,
) -> Option<DependencyProjection> {
    match projection {
        StorageProjection::ProductField(field) => Some(DependencyProjection::ProductField(field)),
        StorageProjection::TupleElement(index) => Some(DependencyProjection::TupleElement(index)),
        StorageProjection::NullableValue => Some(DependencyProjection::NullableValue),
        StorageProjection::ActiveUnionPayloadField { field, .. } => {
            Some(DependencyProjection::UnionPayloadField(field))
        }
        StorageProjection::OwnedTarget => Some(DependencyProjection::OwnedTarget),
        StorageProjection::UninitPayload => Some(DependencyProjection::UninitPayload),
        StorageProjection::AddressTarget => Some(DependencyProjection::AddressTarget),
        StorageProjection::AnyElement => Some(DependencyProjection::AnyElement),
        StorageProjection::ElementFromStart(index) => {
            let values = request.semantic_values();

            let value = values
                .intern_constant_value(bray_symbols::ConstantValueData::new(
                    crate::representation::representation_type(request, bray_compiler_known::RepresentationRole::ScalarUsize),
                    bray_symbols::ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(u64::from(index.raw()))),
                ))
                .expect("checked array index belongs to the same semantic store");

            let term = values.intern_constant_term(bray_symbols::ConstantTermData::Value(value))
                .expect("checked array selector belongs to the same semantic store");

            Some(DependencyProjection::Element(term))
        }
        _ => None,
    }
}
