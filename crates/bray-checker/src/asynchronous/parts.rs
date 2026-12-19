use bray_bound_tree::{
    AsyncStorageCleanupRequirement, StorageCleanupPart, StorageCleanupProjection, StorageCleanupProjectionKind,
    StorageProjection, StorageProtocolCall,
};
use bray_symbols::{DeclaredStorageShape, SymbolOrdinal, TypeData, TypeId};

use super::cleanup::CleanupShapeResolver;
use crate::{CheckerQueryError, CheckerRequestContext};

/// Which parts of a value end by themselves.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CleanupExpansion {
    /// The parts that the body moves out, and the parts around them. A value with whole-value lifecycle behavior ends
    /// whole, because the flow checker rejects a body that may let one end without a moved part.
    MovedPaths,
    /// A destructor's receiver, whose own lifecycle behavior is the destructor, so its parts end by themselves.
    DestructorReceiver,
}

impl<C: CheckerRequestContext + ?Sized> CleanupShapeResolver<'_, C> {
    pub(super) fn represented_parts(
        &mut self,
        ty: TypeId,
        moved: &[&[StorageProjection]],
        expansion: CleanupExpansion,
    ) -> Result<Option<Vec<StorageCleanupPart>>, CheckerQueryError<C::UpstreamError>> {
        let mut parts = Vec::new();

        if self.append_parts(ty, moved, expansion, &mut Vec::new(), &mut parts)? {
            return Ok(Some(parts));
        }

        Ok(None)
    }

    fn append_parts(
        &mut self,
        ty: TypeId,
        moved: &[&[StorageProjection]],
        expansion: CleanupExpansion,
        path: &mut Vec<StorageCleanupProjection>,
        parts: &mut Vec<StorageCleanupPart>,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let cleanup = self.requirement(ty)?;

        if matches!(cleanup, AsyncStorageCleanupRequirement::Recovered(_)) {
            return Ok(false);
        }

        if path.len() >= self.request.context().maximum_recursion_depth() {
            self.report_recursion_limit(path.len().saturating_add(1));

            return Ok(false);
        }

        if expansion == CleanupExpansion::MovedPaths && moved.iter().all(|path| path.is_empty()) {
            append_whole(cleanup, path, parts);

            return Ok(true);
        }

        let data = self.request.semantic_values().type_data(ty);

        let mut release = None;
        let mut requires_whole_value = false;

        let children = match data {
            TypeData::OwnedIndirection { storage, target } => {
                let Some(borrow) = self.storage_call(*storage, *target, "StorageBorrowMut")? else {
                    return Ok(false);
                };

                let Some(selected_release) = self.storage_call(*storage, *target, "StorageRelease")? else {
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
                        StorageCleanupProjectionKind::Component(StorageProjection::TupleElement(SymbolOrdinal::new(
                            index,
                        ))),
                        *element,
                    ));
                }

                children
            }
            TypeData::Nullable(element) => {
                vec![(
                    StorageCleanupProjectionKind::Component(StorageProjection::NullableValue),
                    *element,
                )]
            }
            TypeData::Array { element, length } => {
                vec![(StorageCleanupProjectionKind::ArrayElements(*length), *element)]
            }
            TypeData::Named { definition, substitution } => {
                let lifecycle = self.request.declared_type_lifecycle(*definition)?;

                self.diagnostics.add_range(lifecycle.diagnostics().clone());

                if lifecycle.diagnostics().has_errors() {
                    return Ok(false);
                }

                requires_whole_value = *lifecycle.value() != bray_symbols::TypeLifecycle::None;

                if expansion == CleanupExpansion::MovedPaths && requires_whole_value {
                    append_whole(cleanup, path, parts);

                    return Ok(true);
                }

                let Some(children) = self.named_cleanup_children(*definition, *substitution)? else {
                    return Ok(false);
                };

                children
            }
            _ => return Ok(false),
        };

        let shape = self.resolve(ty)?;

        self.cleanup_types.insert(
            ty,
            shape.cleanup_type(ty).with_components(
                children
                    .iter()
                    .map(|(projection, result)| StorageCleanupProjection::new(*projection, ty, *result)),
                release,
                requires_whole_value,
            ),
        );

        if moved
            .iter()
            .filter_map(|path| path.first())
            .any(|projection| !children.iter().any(|(child, _)| child.contains(*projection)))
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

            let complete = self.append_parts(child_type, &child_moves, CleanupExpansion::MovedPaths, path, parts)?;

            path.pop();

            if !complete {
                return Ok(false);
            }
        }

        if let Some(release) = release {
            parts.push(StorageCleanupPart::release_storage(path.iter().copied(), release));
        }

        Ok(true)
    }

    fn named_cleanup_children(
        &mut self,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> crate::CheckerQueryResult<Option<Vec<(StorageCleanupProjectionKind, TypeId)>>, C::UpstreamError> {
        let representation = self.request.declared_type_representation(definition)?;

        self.diagnostics.add_range(representation.diagnostics().clone());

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
                        let projection =
                            match member.field() {
                                Some(field) => StorageCleanupProjectionKind::Component(
                                    StorageProjection::ActiveUnionPayloadField { variant: variant.variant(), field },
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

        let selected = crate::storage::selected_storage_protocol_call(self.request, storage, target, &member)?;

        let (call, diagnostics) = selected.into_parts();

        self.diagnostics.add_range(diagnostics);

        Ok(call)
    }
}

/// Adds the cleanup of the whole value at `path`, when it needs any.
fn append_whole(
    cleanup: AsyncStorageCleanupRequirement,
    path: &[StorageCleanupProjection],
    parts: &mut Vec<StorageCleanupPart>,
) {
    if let AsyncStorageCleanupRequirement::Cleanup(phases) = cleanup {
        parts.push(StorageCleanupPart::new(path.iter().copied(), phases));
    }
}
