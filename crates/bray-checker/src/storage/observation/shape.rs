use bray_compiler_known::RepresentationRole;
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::StorageProjection;
use bray_symbols::{DeclaredStorageShape, NamedTypeSymbolId, TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use bray_bound_tree::StorageObservationKind as Observation;

#[derive(Debug)]
pub(super) struct Shape {
    pub(super) observations: Vec<(Vec<StorageProjection>, Observation)>,
    pub(super) references: Vec<(Vec<StorageProjection>, TypeId)>,
    pub(super) whole_sources: Vec<(Vec<StorageProjection>, TypeId)>,
    pub(super) complete_value: bool,
    inline_only: bool,
    pub(super) complete_references: bool,
    // Inline ownership differs from observable referents and protected contents.
    // None means that this type's possible inline ownership remains unknown.
    pub(super) inline_carriers: Option<BTreeSet<TypeId>>,
}

impl Shape {
    pub(super) fn merge_observations(&self, observations: &mut BTreeSet<(Vec<StorageProjection>, Observation)>) {
        observations.retain(|observation| {
            !matches!(
                observation.1,
                Observation::Value | Observation::Identity | Observation::Marker(_)
            ) || self.observations.contains(observation)
        });

        observations.extend(
            self.observations
                .iter()
                .filter(|(_, observation)| {
                    !matches!(observation, Observation::Value | Observation::Identity | Observation::Marker(_))
                })
                .cloned(),
        );
    }

    pub(super) fn is_reference_free(&self) -> bool {
        self.complete_references && self.references.is_empty()
    }

    pub(super) fn carries_no_borrows(&self, values: &bray_symbols::SemanticValueStore) -> bool {
        self.complete_references
            && !self
                .references
                .iter()
                .any(|(_, ty)| matches!(values.type_data(*ty), TypeData::Borrow { .. }))
    }

    fn unknown(ty: TypeId) -> Self {
        // Opaque reachable state does not expose this value's inline storage.
        Self {
            observations: vec![
                (Vec::new(), Observation::Identity),
                (Vec::new(), Observation::InlineBits),
                (Vec::new(), Observation::Mutable),
            ],
            references: Vec::new(),
            whole_sources: vec![(Vec::new(), ty)],
            complete_value: false,
            inline_only: false,
            complete_references: false,
            inline_carriers: None,
        }
    }
}

pub(crate) fn carries_no_borrows<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
    let shape = paths(request, ty, &mut BTreeSet::new(), &mut BTreeMap::new())?;

    Ok(shape.carries_no_borrows(request.semantic_values()))
}

fn known_shape<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    role: bray_compiler_known::RepresentationRole,
    reference: bool,
    visiting: &mut BTreeSet<NamedTypeSymbolId>,
    complete_reference_types: &mut BTreeMap<TypeId, bool>,
) -> Result<Shape, CheckerQueryError<C::UpstreamError>> {
    if matches!(role, RepresentationRole::Unit | RepresentationRole::Never) {
        return Ok(Shape {
            observations: Vec::new(),
            references: Vec::new(),
            whole_sources: Vec::new(),
            complete_value: !reference,
            inline_only: true,
            complete_references: true,
            inline_carriers: Some(BTreeSet::new()),
        });
    }

    let scalar = crate::representation::is_scalar(role);

    let observation = if scalar {
        Observation::Value
    } else if crate::representation::is_address(role) {
        Observation::Address
    } else if matches!(role, RepresentationRole::Future | RepresentationRole::Task) {
        // Runtime progress changes the protected frame, not the owned handle's identity.
        Observation::Identity
    } else {
        Observation::Mutable
    };

    let mut shape = Shape {
        observations: vec![(Vec::new(), observation)],
        references: Vec::new(),
        whole_sources: Vec::new(),
        complete_value: (scalar || role == RepresentationRole::FunctionPointer) && !reference,
        inline_only: scalar,
        complete_references: scalar || matches!(observation, Observation::Address),
        inline_carriers: (scalar || matches!(observation, Observation::Address)).then(BTreeSet::new),
    };

    if matches!(role, RepresentationRole::Atomic | RepresentationRole::Uninit) {
        let element = request
            .available_compiler_known_symbols()
            .unary_representation_argument(request.semantic_values(), role, ty)
            .expect("checked protected storage retains its payload type");

        let element = paths(request, element, visiting, complete_reference_types)?;

        if role == RepresentationRole::Uninit {
            shape.observations.push((Vec::new(), Observation::Initialization));

            shape.references = element
                .references
                .iter()
                .map(|(path, ty)| {
                    (
                        std::iter::once(StorageProjection::UninitPayload)
                            .chain(path.iter().copied())
                            .collect(),
                        *ty,
                    )
                })
                .collect();

            shape.whole_sources = element
                .whole_sources
                .iter()
                .map(|(path, ty)| {
                    (
                        std::iter::once(StorageProjection::UninitPayload)
                            .chain(path.iter().copied())
                            .collect(),
                        *ty,
                    )
                })
                .collect();
        }

        shape.complete_references = if role == RepresentationRole::Uninit {
            element.complete_references
        } else {
            element.is_reference_free()
        };

        // Protected storage exposes no ordinary payload value. A reference-free
        // slot retains its opaque snapshot while its inline bytes are unreachable.
        shape.complete_value = !reference && role == RepresentationRole::Uninit && element.is_reference_free();

        shape.inline_carriers = element.inline_carriers;
    }

    Ok(shape)
}

pub(super) fn cached_shape<'a, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    shapes: &'a mut BTreeMap<TypeId, Shape>,
    complete_reference_types: &mut BTreeMap<TypeId, bool>,
) -> Result<&'a Shape, CheckerQueryError<C::UpstreamError>> {
    Ok(match shapes.entry(ty) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(paths(request, ty, &mut BTreeSet::new(), complete_reference_types)?)
        }
    })
}

fn paths<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    visiting: &mut BTreeSet<NamedTypeSymbolId>,
    complete_reference_types: &mut BTreeMap<TypeId, bool>,
) -> Result<Shape, CheckerQueryError<C::UpstreamError>> {
    let mut shape = value_paths(request, ty, visiting, complete_reference_types)?;

    // Record the slot even when its referent has no observable fields. Terminal
    // ownership includes retained dependencies that the body never names.
    if crate::representation::reference_kind(request, ty).is_some() {
        shape.observations.push((Vec::new(), Observation::Reference(ty)));

        shape.references.push((Vec::new(), ty));

        // A reference value has one explicit pointer slot, independently of its pointee shape.
        shape.complete_references = true;
        shape.inline_carriers = Some(BTreeSet::new());
    }

    if shape.complete_references {
        complete_reference_types.insert(ty, shape.is_reference_free());
    }

    Ok(shape)
}

fn value_paths<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    visiting: &mut BTreeSet<NamedTypeSymbolId>,
    complete_reference_types: &mut BTreeMap<TypeId, bool>,
) -> Result<Shape, CheckerQueryError<C::UpstreamError>> {
    if request.is_cancelled() {
        return Err(CheckerQueryError::Cancelled);
    }

    let data = request.semantic_values().type_data(ty);
    let reference = matches!(data, TypeData::Borrow { .. });

    let nested_borrow = matches!(data, TypeData::Borrow { target, .. }
        if matches!(request.semantic_values().type_data(*target), TypeData::Borrow { .. }));

    let ty = request.semantic_values().unborrowed_type(ty);
    let data = request.semantic_values().type_data(ty);
    let mut fields = Vec::new();
    let mut complete_references = true;
    let mut inline_carriers = Some(BTreeSet::new());

    let role = match data {
        TypeData::Callable(_) => Some(bray_compiler_known::RepresentationRole::FunctionPointer),
        _ => crate::representation::type_representation(request, ty),
    };

    if let Some(role) = role.filter(|role| {
        !matches!(
            role,
            bray_compiler_known::RepresentationRole::Result | bray_compiler_known::RepresentationRole::RunResult
        )
    }) {
        let mut shape = known_shape(request, ty, role, reference, visiting, complete_reference_types)?;

        shape.inline_only &= !nested_borrow;

        return Ok(shape);
    }

    let definition = match data {
        TypeData::Named { definition, substitution } => {
            let buffer_element = request.context().raw_buffer_element(*definition, *substitution)?;

            // A recursive reference widens only that component, not its siblings.
            if !visiting.insert(*definition) {
                return Ok(Shape::unknown(ty));
            }

            if let Some(element) = buffer_element {
                // Inline pointer fields cover backing with no embedded references.
                // Reference-bearing or opaque elements still require the retained-loan bound.
                let element = paths(request, element, visiting, complete_reference_types)?;

                complete_references = element.is_reference_free();
            }

            let representation = request.declared_type_representation(*definition)?;

            if representation.value().is_recovered() || representation.diagnostics().has_errors() {
                complete_references = false;
                inline_carriers = None;
            }

            let members: Vec<_> = match representation.value().storage() {
                DeclaredStorageShape::Structure(members) => members
                    .iter()
                    .map(|member| (member.field().map(StorageProjection::ProductField), member.ty()))
                    .collect(),
                DeclaredStorageShape::Union(variants) => variants
                    .iter()
                    .flat_map(|variant| {
                        variant.members().iter().map(move |member| {
                            (
                                member.field().map(|field| StorageProjection::ActiveUnionPayloadField {
                                    variant: variant.variant(),
                                    field,
                                }),
                                member.ty(),
                            )
                        })
                    })
                    .collect(),
            };

            for (projection, template) in members {
                let Some(projection) = projection else {
                    visiting.remove(definition);

                    return Ok(Shape::unknown(ty));
                };

                let checked = crate::constant::checked_substituted_type(request, template, *substitution)?;

                let Some(ty) = *checked.value() else {
                    visiting.remove(definition);

                    return Ok(Shape::unknown(ty));
                };

                fields.push((projection, ty));
            }

            Some(*definition)
        }
        TypeData::Array { element, .. } => {
            let element = paths(request, *element, visiting, complete_reference_types)?;

            return Ok(array_shape(request, ty, element, reference, nested_borrow));
        }
        TypeData::Nullable(element) => {
            fields.push((StorageProjection::NullableValue, *element));

            None
        }
        TypeData::Tuple(elements) => {
            fields.extend(elements.iter().enumerate().map(|(index, ty)| {
                (
                    StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(
                        index.try_into().expect("tuple ordinal fits its checked type"),
                    )),
                    *ty,
                )
            }));

            None
        }
        _ => return Ok(Shape::unknown(ty)),
    };

    let mut result = vec![(Vec::new(), Observation::Identity)];
    let mut references = Vec::new();
    let mut whole_sources = Vec::new();

    if definition.is_some()
        && let Some(carriers) = &mut inline_carriers
    {
        carriers.insert(ty);
    }

    if matches!(definition, Some(NamedTypeSymbolId::Struct(_))) && fields.is_empty() {
        result.push((Vec::new(), Observation::Marker(ty)));
    }

    if matches!(
        data,
        TypeData::Nullable(_) | TypeData::Named { definition: NamedTypeSymbolId::Union(_), .. }
    ) {
        result.push((Vec::new(), Observation::Discriminant));
    }

    let mut complete_value = !reference;
    let mut inline_only = !nested_borrow && inline_carriers.is_some();

    for (field, ty) in fields {
        let shape = paths(request, ty, visiting, complete_reference_types)?;

        references.extend(
            shape
                .references
                .iter()
                .map(|(path, ty)| (std::iter::once(field).chain(path.iter().copied()).collect(), *ty)),
        );

        whole_sources.extend(
            shape
                .whole_sources
                .iter()
                .map(|(path, ty)| (std::iter::once(field).chain(path.iter().copied()).collect(), *ty)),
        );

        complete_value &= shape.complete_value;

        inline_only &= shape.inline_only && shape.is_reference_free();
        complete_references &= shape.complete_references;

        match (&mut inline_carriers, shape.inline_carriers) {
            (Some(markers), Some(field_markers)) => markers.extend(field_markers),
            (_, None) => inline_carriers = None,
            (None, Some(_)) => {}
        }

        result.extend(
            shape
                .observations
                .into_iter()
                .map(|(path, descriptor)| (std::iter::once(field).chain(path).collect(), descriptor)),
        );
    }

    if let Some(definition) = definition {
        visiting.remove(&definition);
    }

    if inline_only
        && !result.iter().any(|(path, observation)| {
            path.is_empty() && matches!(observation, Observation::Value | Observation::Marker(_))
        })
    {
        result.push((Vec::new(), Observation::Value));
    }

    Ok(Shape {
        observations: result,
        references,
        whole_sources,
        complete_value,
        inline_only,
        complete_references,
        inline_carriers,
    })
}

fn array_shape<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    element: Shape,
    reference: bool,
    nested_borrow: bool,
) -> Shape {
    let mut shape = Shape::unknown(ty);

    shape.whole_sources = element
        .whole_sources
        .iter()
        .map(|(path, ty)| {
            (
                std::iter::once(StorageProjection::AnyElement)
                    .chain(path.iter().copied())
                    .collect(),
                *ty,
            )
        })
        .collect();

    // Element shape proves this without enumerating the array extent.
    shape.complete_references = element.is_reference_free();
    shape.complete_value = !reference && element.complete_value;
    shape.inline_only = !nested_borrow && element.inline_only && element.is_reference_free();
    shape.inline_carriers = element.inline_carriers;

    if shape.inline_only {
        shape.observations.push((Vec::new(), Observation::Value));
    } else if let Some(length) = crate::constant::known_array_length(request.semantic_values(), ty)
        && length
            .checked_mul(element.observations.len().max(element.references.len()))
            .is_some_and(|work| work <= crate::ExecutionCondition::WORK_LIMIT)
    {
        for index in 0..length {
            let index = bray_symbols::SymbolOrdinal::new(
                u32::try_from(index).expect("bounded array observation index fits an ordinal"),
            );

            shape.observations.extend(element.observations.iter().map(|(path, kind)| {
                (
                    std::iter::once(StorageProjection::ElementFromStart(index))
                        .chain(path.iter().copied())
                        .collect(),
                    *kind,
                )
            }));

            shape.references.extend(element.references.iter().map(|(path, ty)| {
                (
                    std::iter::once(StorageProjection::ElementFromStart(index))
                        .chain(path.iter().copied())
                        .collect(),
                    *ty,
                )
            }));
        }
    }

    shape
}
