use bray_bound_tree::{
    AsyncStorageCleanupRequirement, BoundSourceAnchor, StorageCleanupPart,
    StorageCleanupProjection, StorageCleanupProjectionKind, StorageProjection, StorageProtocolCall,
};
use bray_symbols::{DeclaredStorageShape, DependencyProjection, SymbolOrdinal, TypeData, TypeId};

use super::cleanup::{CleanupShape, CleanupShapeResolver};
use crate::{CheckerQueryError, CheckerRequestContext};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CleanupExpansion {
    MovedPaths,
    DestructorReceiver,
    FullDisposal,
    /// Every part stored inline, including the parts a destructor ends. A box is a leaf.
    Inputs,
}

impl<C: CheckerRequestContext + ?Sized> CleanupShapeResolver<'_, C> {
    pub(super) fn represented_parts(
        &mut self,
        ty: TypeId,
        moved: &[&[StorageProjection]],
        expansion: CleanupExpansion,
        source: BoundSourceAnchor,
    ) -> Result<Option<Vec<StorageCleanupPart>>, CheckerQueryError<C::UpstreamError>> {
        let mut parts = Vec::new();

        if self.append_parts(ty, moved, expansion, source, &mut Vec::new(), &mut parts)? {
            return Ok(Some(parts));
        }

        Ok(None)
    }

    fn append_parts(
        &mut self,
        ty: TypeId,
        moved: &[&[StorageProjection]],
        expansion: CleanupExpansion,
        source: BoundSourceAnchor,
        path: &mut Vec<StorageCleanupProjection>,
        parts: &mut Vec<StorageCleanupPart>,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let cleanup = self.requirement(ty)?;

        if matches!(cleanup, AsyncStorageCleanupRequirement::Recovered(_)) {
            return Ok(false);
        }

        let structural = matches!(expansion, CleanupExpansion::FullDisposal | CleanupExpansion::Inputs);

        if expansion == CleanupExpansion::FullDisposal {
            self.expanded_types.insert(ty);
        }

        if structural && path.iter().any(|projection| projection.source_type() == ty) {
            // A recursive part has no finite path. Full disposal reports it by type.
            self.recursive_cleanup |= expansion == CleanupExpansion::FullDisposal;

            return Ok(true);
        }

        if path.len() >= self.request.context().maximum_recursion_depth() {
            self.report_recursion_limit(path.len().saturating_add(1));

            return Ok(false);
        }

        if structural && matches!(cleanup, AsyncStorageCleanupRequirement::None) {
            return Ok(true);
        }

        if expansion == CleanupExpansion::MovedPaths && moved.iter().all(|path| path.is_empty()) {
            return Ok(match cleanup {
                AsyncStorageCleanupRequirement::None => true,
                AsyncStorageCleanupRequirement::Cleanup(phases) => {
                    parts.push(StorageCleanupPart::new(path.iter().copied(), phases));

                    true
                }
                AsyncStorageCleanupRequirement::Recovered(_) => false,
            });
        }

        let data = self.request.semantic_values().type_data(ty);

        let mut release = None;
        let mut requires_whole_value = false;
        let mut destructor_owns_parts = false;

        let children = match data {
            // A box's target is not stored inline, and a call cannot check it.
            TypeData::OwnedIndirection { .. } if expansion == CleanupExpansion::Inputs => return Ok(true),
            TypeData::OwnedIndirection { storage, target } => {
                let Some(borrow) = self.storage_call(*storage, *target, "StorageBorrowMut")? else {
                    return Ok(false);
                };

                let Some(selected_release) =
                    self.storage_call(*storage, *target, "StorageRelease")?
                else {
                    return Ok(false);
                };

                release = Some(selected_release);

                vec![(StorageCleanupProjectionKind::OwnedTarget(borrow), *target)]
            }
            TypeData::Tuple(elements) => {
                let mut children = Vec::with_capacity(elements.len());

                for (index, element) in elements.iter().enumerate() {
                    let Ok(index) = u32::try_from(index) else {
                        return Ok(false);
                    };

                    children.push((
                        StorageCleanupProjectionKind::Component(StorageProjection::TupleElement(
                            SymbolOrdinal::new(index),
                        )),
                        *element,
                    ));
                }

                children
            }
            TypeData::Nullable(element) => vec![(
                StorageCleanupProjectionKind::Component(StorageProjection::NullableValue),
                *element,
            )],
            TypeData::Array { element, length } => vec![(
                StorageCleanupProjectionKind::ArrayElements(*length),
                *element,
            )],
            TypeData::Named {
                definition,
                substitution,
            } => {
                if structural && self.owns_hidden_cleanup(ty, *definition, *substitution)? {
                    let phases = match cleanup {
                        AsyncStorageCleanupRequirement::Cleanup(phases) => phases,
                        AsyncStorageCleanupRequirement::Recovered(_) => return Ok(false),
                        AsyncStorageCleanupRequirement::None => {
                            unreachable!("compiler-owned disposal retains its cleanup requirement")
                        }
                    };

                    parts.push(StorageCleanupPart::new(path.iter().copied(), phases));

                    return Ok(true);
                }

                let lifecycle = self.request.declared_type_lifecycle(*definition)?;

                self.diagnostics.add_range(lifecycle.diagnostics().clone());

                if lifecycle.diagnostics().has_errors() {
                    return Ok(false);
                }

                if expansion == CleanupExpansion::MovedPaths
                    && (*lifecycle.value() != bray_symbols::TypeLifecycle::None)
                {
                    self.report_incomplete_lifecycle(ty, source)?;

                    return Ok(false);
                }

                requires_whole_value = *lifecycle.value() != bray_symbols::TypeLifecycle::None;

                if expansion == CleanupExpansion::FullDisposal && requires_whole_value {
                    let destructor = self.request.context().lifecycle_callable(
                        ty,
                        bray_symbols::TypeAssociatedLifecycleSlot::Destructor,
                    )?;

                    self.diagnostics.add_range(destructor.diagnostics().clone());

                    if destructor.diagnostics().has_errors() {
                        return Ok(false);
                    }

                    destructor_owns_parts = destructor.value().is_some();

                    parts.push(StorageCleanupPart::new(
                        path.iter().copied(),
                        bray_bound_tree::AsyncCleanupPhases::Lifecycle,
                    ));
                }

                let Some(children) = self.named_cleanup_children(*definition, *substitution)?
                else {
                    return Ok(false);
                };

                children
            }
            _ if structural => {
                if let AsyncStorageCleanupRequirement::Cleanup(phases) = cleanup {
                    parts.push(StorageCleanupPart::new(path.iter().copied(), phases));

                    return Ok(true);
                }

                return Ok(false);
            }
            _ => return Ok(false),
        };

        self.cleanup_types.insert(
            ty,
            bray_bound_tree::StorageCleanupType::new(ty, cleanup).with_components(
                children.iter().map(|(projection, result)| {
                    StorageCleanupProjection::new(*projection, ty, *result)
                }),
                release,
                requires_whole_value,
            ),
        );

        // A declared consuming destructor includes its represented-part cleanup.
        // Its checked summary already covers those transitions on every outcome.
        // Expand children only when this invocation owns their cleanup itself.
        if destructor_owns_parts {
            return Ok(true);
        }

        if moved
            .iter()
            .filter_map(|path| path.first())
            .any(|projection| {
                !children
                    .iter()
                    .any(|(child, _)| child.contains(*projection))
            })
        {
            return Ok(false);
        }

        for (projection, child_type) in children.into_iter().rev() {
            let child_moves = moved
                .iter()
                .filter_map(|path| {
                    path.split_first()
                        .filter(|(head, _)| projection.contains(**head))
                        .map(|(_, tail)| tail)
                })
                .collect::<Vec<_>>();

            path.push(StorageCleanupProjection::new(projection, ty, child_type));

            let complete = self.append_parts(
                child_type,
                &child_moves,
                if structural {
                    expansion
                } else {
                    CleanupExpansion::MovedPaths
                },
                source,
                path,
                parts,
            )?;

            path.pop();

            if !complete {
                return Ok(false);
            }
        }

        if let Some(release) = release {
            parts.push(StorageCleanupPart::release_storage(
                path.iter().copied(),
                release,
            ));
        }

        Ok(true)
    }

    pub(crate) fn has_source_lifecycle(
        &self,
        ty: TypeId,
        part: Option<&bray_bound_tree::StorageCleanupPart>,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        if part.is_some_and(|part| part.release().is_some() || !part.phases().includes_lifecycle()) {
            return Ok(false);
        }

        match self.request.semantic_values().type_data(ty) {
            TypeData::Named { definition, substitution } => self.owns_hidden_cleanup(ty, *definition, *substitution)
                .map(|hidden| !hidden),
            _ => Ok(false),
        }
    }

    pub(crate) fn owns_hidden_cleanup(
        &self,
        ty: TypeId,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        Ok(crate::representation::type_representation(self.request, ty)
            .and_then(CleanupShape::opaque)
            .is_some()
            || self
                .request
                .context()
                .raw_buffer_element(definition, substitution)?
                .is_some())
    }

    fn named_cleanup_children(
        &mut self,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> crate::CheckerQueryResult<
        Option<Vec<(StorageCleanupProjectionKind, TypeId)>>,
        C::UpstreamError,
    > {
        let representation = self.request.declared_type_representation(definition)?;

        self.diagnostics
            .add_range(representation.diagnostics().clone());

        if representation.value().is_recovered() {
            return Ok(None);
        }

        let mut children = Vec::new();

        match representation.value().storage() {
            DeclaredStorageShape::Structure(members) => {
                for (index, member) in members.iter().enumerate() {
                    let projection = match member.field() {
                        Some(field) => StorageProjection::ProductField(field),
                        None => {
                            let Ok(index) = u32::try_from(index) else {
                                return Ok(None);
                            };

                            StorageProjection::TupleElement(SymbolOrdinal::new(index))
                        }
                    };

                    let Some(ty) = self.member_type(member.ty(), substitution)? else {
                        return Ok(None);
                    };

                    children.push((StorageCleanupProjectionKind::Component(projection), ty));
                }
            }
            DeclaredStorageShape::Union(variants) => {
                for variant in variants.iter() {
                    for (index, member) in variant.members().iter().enumerate() {
                        let projection = match member.field() {
                            Some(field) => StorageCleanupProjectionKind::Component(
                                StorageProjection::ActiveUnionPayloadField {
                                    variant: variant.variant(),
                                    field,
                                },
                            ),
                            None => {
                                let Ok(index) = u32::try_from(index) else {
                                    return Ok(None);
                                };

                                StorageCleanupProjectionKind::UnionPayloadElement {
                                    variant: variant.variant(),
                                    ordinal: SymbolOrdinal::new(index),
                                }
                            }
                        };

                        let Some(ty) = self.member_type(member.ty(), substitution)? else {
                            return Ok(None);
                        };

                        children.push((projection, ty));
                    }
                }
            }
        }

        Ok(Some(children))
    }

    fn storage_call(
        &mut self,
        storage: TypeId,
        target: TypeId,
        member: &str,
    ) -> Result<Option<StorageProtocolCall>, CheckerQueryError<C::UpstreamError>> {
        let Some(member) = bray_compiler_known::CompilerKnownDeclarationKey::try_new(member) else {
            return Ok(None);
        };

        let selected =
            crate::storage::selected_storage_protocol_call(self.request, storage, target, &member)?;

        let (call, diagnostics) = selected.into_parts();

        self.diagnostics.add_range(diagnostics);

        Ok(call)
    }
}

impl<C: CheckerRequestContext + ?Sized> CleanupShapeResolver<'_, C> {
    fn full_disposal(
        &mut self,
        ty: TypeId,
        source: BoundSourceAnchor,
    ) -> crate::CheckerQueryResult<
        std::sync::Arc<[crate::asynchronous::ResolvedCleanupPart]>,
        C::UpstreamError,
    > {
        if let Some(parts) = self.full_parts.get(&ty) {
            return Ok(std::sync::Arc::clone(parts));
        }

        self.recursive_cleanup = false;
        self.expanded_types.clear();

        let parts = self.represented_parts(ty, &[], CleanupExpansion::FullDisposal, source)?;

        let mut receivers = parts
            .into_iter()
            .flatten()
            .map(|part| {
                (
                    part.projections()
                        .last()
                        .map_or(ty, |projection| projection.result_type()),
                    Some(part),
                )
            })
            .collect::<Vec<_>>();

        if self.recursive_cleanup {
            // A recursive subtree has no finite source access path. Its selected declarations still
            // incur their obligations, but a concrete parent's field evidence cannot prove them.
            receivers.extend(self.expanded_types.iter().copied().map(|ty| (ty, None)));
        }

        let receivers: std::sync::Arc<[_]> = receivers.into();

        self.full_parts
            .insert(ty, std::sync::Arc::clone(&receivers));

        Ok(receivers)
    }

    /// The parts of an input of type `ty` that a call checks against the actual value: each
    /// future or open-typed part stored inline, with its path. Parts behind owned storage, inside
    /// a recursive type or in an array too long to expand have no such path. The callee's own
    /// cleanup keeps their type obligations.
    pub(crate) fn input_parts(
        &mut self,
        ty: TypeId,
    ) -> crate::CheckerQueryResult<Vec<(Vec<DependencyProjection>, TypeId)>, C::UpstreamError> {
        let source = self.request.unit().key().source();

        let Some(parts) = self.represented_parts(ty, &[], CleanupExpansion::Inputs, source)? else {
            return Ok(Vec::new());
        };

        let parts = parts
            .into_iter()
            .map(|part| (part.projections().last().map_or(ty, |projection| projection.result_type()), Some(part)))
            .collect::<Vec<_>>();

        let request = self.request;
        let mut inputs = Vec::new();

        visit_cleanup_parts(request.semantic_values(), &parts, |reached, part, indices, _| {
            if !crate::dependency::call_checks_input(request, reached) {
                return Ok::<_, std::convert::Infallible>(());
            }

            let mut indices = indices.iter().copied();

            // An array that stays unexpanded, such as one of generic length, names any element.
            let path = part.into_iter().flat_map(|part| part.projections()).map(|projection| {
                let component = match projection.projection() {
                    StorageCleanupProjectionKind::Component(component) => component,
                    StorageCleanupProjectionKind::ArrayElements(_) => indices.next()
                        .map_or(StorageProjection::AnyElement, StorageProjection::ElementFromStart),
                    StorageCleanupProjectionKind::UnionPayloadElement { .. } => return None,
                    StorageCleanupProjectionKind::OwnedTarget(_) => unreachable!("input parts stop at boxes"),
                };

                crate::storage::dependency_projection(request, component)
            }).collect::<Option<Vec<_>>>();

            inputs.extend(path.map(|path| (path, reached)));

            Ok(())
        }).unwrap_or_else(|error| match error {});

        Ok(inputs)
    }
}

/// Visits resolved cleanup parts, expanding each array of known length into its elements while
/// the total work stays within the analysis limit. A part inside an array that stays unexpanded
/// has fewer indices than array projections. The last part of that array reports its length.
pub(crate) fn visit_cleanup_parts<E>(
    values: &bray_symbols::SemanticValueStore,
    parts: &[crate::asynchronous::ResolvedCleanupPart],
    mut visit: impl FnMut(TypeId, Option<&StorageCleanupPart>, &[SymbolOrdinal], Option<usize>) -> Result<(), E>,
) -> Result<(), E> {
    visit_cleanup_group(values, parts, 0, crate::ExecutionCondition::WORK_LIMIT, &mut Vec::new(), &mut visit)
}

fn visit_cleanup_group<E>(
    values: &bray_symbols::SemanticValueStore,
    mut parts: &[crate::asynchronous::ResolvedCleanupPart],
    depth: usize,
    budget: usize,
    indices: &mut Vec<SymbolOrdinal>,
    visit: &mut impl FnMut(TypeId, Option<&StorageCleanupPart>, &[SymbolOrdinal], Option<usize>) -> Result<(), E>,
) -> Result<(), E> {
    while let Some((ty, part)) = parts.first() {
        let projection = |part: Option<&StorageCleanupPart>| part.and_then(|part| part.projections().get(depth).copied());

        let Some(first) = projection(part.as_ref()) else {
            visit(*ty, part.as_ref(), indices, None)?;
            parts = &parts[1..];
            continue;
        };

        let count = parts.iter().take_while(|(_, part)| projection(part.as_ref()) == Some(first)).count();

        let (group, remaining) = parts.split_at(count);

        if let StorageCleanupProjectionKind::ArrayElements(_) = first.projection() {
            let extent = crate::constant::known_array_length(values, first.source_type())
                .filter(|length| length.checked_mul(group.len()).is_some_and(|work| work <= budget));

            if let Some(extent) = extent {
                for index in (0..extent).rev() {
                    indices.push(SymbolOrdinal::new(u32::try_from(index)
                        .expect("bounded array cleanup index fits an ordinal")));

                    visit_cleanup_group(values, group, depth + 1, budget / extent, indices, visit)?;
                    indices.pop();
                }
            } else {
                for (index, (ty, part)) in group.iter().enumerate() {
                    let repeat = (index + 1 == group.len()).then_some(group.len());

                    visit(*ty, part.as_ref(), indices, repeat)?;
                }
            }
        } else {
            visit_cleanup_group(values, group, depth + 1, budget, indices, visit)?;
        }

        parts = remaining;
    }

    Ok(())
}

pub(crate) fn full_cleanup_parts<C: CheckerRequestContext + ?Sized>(
    resolver: &mut CleanupShapeResolver<'_, C>,
    ty: TypeId,
    source: BoundSourceAnchor,
    destructor_receiver: bool,
) -> crate::CheckerQueryResult<
    bray_diagnostics::DiagnosticResult<Vec<crate::asynchronous::ResolvedCleanupPart>>,
    C::UpstreamError,
> {
    let mut receivers = Vec::new();

    let selected = if destructor_receiver {
        resolver.represented_parts(ty, &[], CleanupExpansion::DestructorReceiver, source)?
    } else {
        None
    };

    if let Some(selected) = selected.as_deref() {
        for part in selected {
            let reached = part
                .projections()
                .last()
                .map_or(ty, |projection| projection.result_type());

            if part.release().is_some() || !part.phases().includes_lifecycle() {
                // This occurrence owns the selected projection while the published plan retains it.
                receivers.push((reached, Some(part.clone())));

                continue;
            }

            let nested = resolver.full_disposal(reached, source)?;

            receivers.extend(nested.iter().map(|(ty, nested)| {
                let part = nested.as_ref().map(|nested| {
                    let projections = part
                        .projections()
                        .iter()
                        .copied()
                        .chain(nested.projections().iter().copied());

                    match nested.release() {
                        Some(release) => StorageCleanupPart::release_storage(projections, release),
                        None => StorageCleanupPart::new(projections, nested.phases()),
                    }
                });

                (*ty, part)
            }));
        }
    } else {
        // Each storage access owns its paths, while type expansion is shared across accesses.
        receivers.extend(resolver.full_disposal(ty, source)?.iter().cloned());
    }

    Ok(bray_diagnostics::DiagnosticResult::new(
        receivers,
        std::mem::take(&mut resolver.diagnostics),
    ))
}
