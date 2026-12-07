use bray_symbols::{DependencyMutationKind as Mutation, DependencyStorageEffect as Effect};
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{StorageInvalidation, StoragePath};
use bray_symbols::{TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::super::shape::{Shape, cached_shape};


/// Observations at the projections below one typed root.

pub(super) fn prepare_effects<'a, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    effects: impl IntoIterator<Item = &'a bray_symbols::DependencyStorageEffect>,
    shapes: &mut BTreeMap<TypeId, Shape>,
    complete_reference_types: &mut BTreeMap<TypeId, bool>,
    reference_type: impl Fn(&bray_symbols::DependencySubject) -> Option<TypeId>,
) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
    let mut atomic = false;

    'effects: for effect in effects {
        let (mut ty, projections, reads) = match effect {
            Effect::Atomic
            | Effect::Direct { kind: Mutation::Atomic, .. }
            | Effect::Indirect { kind: Mutation::Atomic, .. }
            | Effect::UnboundedMutation { kind: Mutation::Atomic, .. } => {
                atomic = true;
                continue;
            }
            Effect::Direct { kind: Mutation::Replace(ty), .. }
            | Effect::Indirect { kind: Mutation::Replace(ty), .. }
            | Effect::UnboundedMutation { kind: Mutation::Replace(ty), .. } => (*ty, &[][..], &[][..]),
            Effect::Direct {
                access_type: Some(ty),
                kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                ..
            }
            | Effect::Indirect {
                access_type: Some(ty),
                kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                ..
            }
            | Effect::UnboundedMutation {
                access_type: Some(ty),
                kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                ..
            } if crate::representation::reference_kind(request, *ty)
                == Some(bray_symbols::DependencyReferenceKind::Address) =>
            {
                let Some(ty) = crate::representation::reference_target_type(request, *ty) else {
                    continue;
                };

                (ty, &[][..], &[][..])
            }
            Effect::Direct {
                subject,
                kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                ..
            } => {
                let Some(ty) = reference_type(subject) else {
                    continue;
                };

                (ty, &[][..], &[][..])
            }
            Effect::Indirect {
                reference,
                projections,
                reads,
                kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                ..
            } => {
                let Some(ty) = reference_type(reference) else {
                    continue;
                };

                // A lifecycle root already denotes its physical receiver.
                (
                    crate::representation::reference_target_type(request, ty).unwrap_or(ty),
                    projections.as_ref(),
                    reads.as_ref(),
                )
            }
            _ => continue,
        };

        let mut reads = reads.iter().copied().peekable();

        for index in 0..=projections.len() {
            while reads.next_if(|read| *read as usize == index).is_some() {
                let Some(target) = crate::representation::reference_target_type(request, ty) else {
                    continue 'effects;
                };

                ty = target;
            }

            let Some(projection) = projections.get(index) else {
                break;
            };

            let projected = crate::storage::projected_value_type(request, ty, *projection)?;

            let Some(projected) = *projected.value() else {
                continue 'effects;
            };

            ty = projected;
        }

        // A backing region's mutation type is its element, independently of extent.
        if projections.last() == Some(&bray_symbols::DependencyProjection::OwnedTarget)
            && let TypeData::Slice(element) = request.semantic_values().type_data(ty)
        {
            ty = *element;
        }

        cached_shape(request, ty, shapes, complete_reference_types)?;
    }

    Ok(atomic)
}

/// Intersects physical may-alias observations with the atomic operation's closed write domain.
pub(crate) fn restrict(invalidation: StorageInvalidation, frame: &StorageInvalidation) -> StorageInvalidation {
    let StorageInvalidation::Observed {
        transition,
        accesses: frame_paths,
        stable_descriptors: descriptors,
        ..
    } = frame
    else {
        unreachable!("prepared atomic frame contains resolved observations");
    };

    let (
        mut accesses,
        mut referents,
        mut snapshots,
        affected_pointees,
        mut stable_descriptors,
        stable_values,
        stable_reference_slots,
        normal_snapshots,
        stable_pointees,
    ) = match invalidation {
        StorageInvalidation::Observed {
            accesses,
            referents,
            snapshots,
            affected_pointees,
            stable_descriptors,
            stable_values,
            stable_reference_slots,
            normal_snapshots,
            stable_pointees,
            ..
        } => (
            accesses,
            referents,
            snapshots,
            affected_pointees,
            stable_descriptors,
            stable_values,
            stable_reference_slots,
            normal_snapshots,
            stable_pointees,
        ),
        StorageInvalidation::All {
            stable_values,
            mut stable_descriptors,
            stable_reference_slots,
            normal_snapshots,
            stable_pointees,
            ..
        } => {
            let mut accesses = frame_paths.clone();

            accesses.retain(|_, paths| {
                paths.retain(|path| {
                    !stable_values
                        .iter()
                        .any(|(stable, kind)| kind.is_immutable_inline() && stable.contains(path))
                });

                !paths.is_empty()
            });

            stable_descriptors.extend(descriptors.iter().cloned());

            return StorageInvalidation::Observed {
                transition: *transition,
                scope: bray_bound_tree::StorageMutationScope::Unbounded,
                accesses,
                referents: BTreeSet::new(),
                snapshots: BTreeMap::new(),
                affected_pointees: None,
                stable_descriptors,
                stable_values,
                stable_reference_slots,
                normal_snapshots,
                stable_pointees,
            };
        }
        StorageInvalidation::Unchanged => return StorageInvalidation::Unchanged,
    };

    let intersect = |path: &StoragePath| {
        frame_paths
            .values()
            .flatten()
            .filter_map(|candidate| {
                if path.contains(candidate) {
                    Some(candidate.clone())
                } else if candidate.contains(path) {
                    Some(path.clone())
                } else {
                    None
                }
            })
            .collect::<BTreeSet<_>>()
    };

    accesses.retain(|_, paths| {
        *paths = paths.iter().flat_map(&intersect).collect::<BTreeSet<_>>().into_iter().collect();

        !paths.is_empty()
    });

    referents = referents.iter().flat_map(intersect).collect();
    snapshots.retain(|path, _| accesses.values().flatten().any(|changed| changed == path));
    stable_descriptors.extend(descriptors.iter().cloned());

    StorageInvalidation::Observed {
        transition: *transition,
        scope: bray_bound_tree::StorageMutationScope::Unbounded,
        accesses,
        referents,
        snapshots,
        affected_pointees,
        stable_descriptors,
        stable_values,
        stable_reference_slots,
        normal_snapshots,
        stable_pointees,
    }
}
