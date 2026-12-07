use super::super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Origin, Place, ReferenceBounds, ReferenceExit, ReferenceExitValue};
use crate::storage::dependency_projection;
use bray_bound_tree::StorageProjection;
use bray_symbols::DependencySubjectRoot;
use bray_symbols::{
    DependencyBorrowRelation, DependencyProjection, DependencyReferenceProvenance, DependencyStoredValue,
    DependencyStoredValuePath, DependencySubject,
};
use std::collections::{BTreeMap, BTreeSet};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    // Map storage within the producing exit while its allocation anchors are still distinct.
    pub(super) fn stored_values(
        &self,
        exit: &ReferenceExit<'_>,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        type Paths = BTreeMap<DependencyStoredValuePath, (BTreeSet<DependencyStoredValuePath>, bool)>;

        let anchors = self.storage_anchors(exit)?;

        let mut paths = Paths::new();

        for (destination, sources, complete) in exit.whole_sources() {
            let Some((destination, _, precise)) = self.stored_endpoint(destination, false, &anchors)? else {
                continue;
            };

            let mut mapped = BTreeSet::new();
            let mut complete = complete && precise;

            for source in sources {
                if let Some((source, _, precise)) = self.stored_endpoint(source, true, &anchors)? {
                    mapped.insert(source);
                    complete &= precise;
                } else {
                    complete = false;
                }
            }

            let entry = paths.entry(destination).or_insert_with(|| (BTreeSet::new(), true));

            entry.0.extend(mapped);
            entry.1 &= complete;
        }

        let mut values = paths
            .into_iter()
            .map(|(destination, (sources, complete))| DependencyStoredValue::new(destination, sources, complete))
            .collect::<Vec<_>>();

        let (physical_values, references) = self.physical_storage(exit, &anchors, |destination| {
            matches!(&destination.origin, Origin::Allocation { .. } | Origin::Returned { .. })
                || destination
                    .projections()
                    .contains(&bray_bound_tree::StorageProjection::OwnedTarget)
        })?;

        values.extend(physical_values);

        Ok((values, references))
    }

    pub(super) fn written_storage(
        &self,
        exit: &ReferenceExit<'_>,
        writes: &crate::analysis::storage_flow::ReachedInputWrites,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        let anchors = self.storage_anchors(exit)?;

        self.physical_storage(exit, &anchors, |destination| {
            writes.values().any(|written| written.target.contains_storage(destination))
        })
    }

    fn physical_storage(
        &self,
        exit: &ReferenceExit<'_>,
        anchors: &super::super::stored::StorageAnchors,
        include: impl Fn(&crate::analysis::storage_flow::memory::Target) -> bool,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        type Physical = BTreeMap<DependencyStoredValuePath, (BTreeSet<DependencyBorrowRelation>, bool)>;

        // Physical reference payloads keep their actual reference origins.
        // These bounds do not forward borrow authority to the caller. Known
        // origins remain may-dependencies when additional origins are unknown.
        let mut physical = Physical::new();

        for (destination, value) in exit.stored_bindings() {
            if !include(destination) {
                continue;
            }

            let Some((endpoint, place, precise)) = self.stored_endpoint(destination, false, anchors)? else {
                continue;
            };

            let entry = physical.entry(endpoint.clone()).or_insert_with(|| (BTreeSet::new(), true));

            let Some(ty) = self.storage.identity_type(place.root) else {
                entry.1 = false;
                continue;
            };

            let Some(kind) = self.physical_reference_kind(&place, ty)? else {
                entry.1 = false;
                continue;
            };

            if endpoint.dereferences() != 0 {
                entry.1 = false;
                continue;
            }

            entry.1 &= precise;

            let ReferenceExitValue::Address { targets, nullable, bounds } = value else {
                if precise {
                    entry
                        .0
                        .insert(DependencyBorrowRelation::new_no_payload(endpoint.subject().clone(), kind));
                }

                continue;
            };

            entry.1 &= bounds == ReferenceBounds::Known;

            if nullable {
                if destination.is_exact() {
                    entry
                        .0
                        .insert(DependencyBorrowRelation::new_empty(endpoint.subject().clone(), kind));
                } else {
                    entry.1 = false;
                }
            }

            for target in targets {
                if target.previous {
                    entry.1 = false;
                }

                let precise_source = match &target.origin {
                    Origin::Entry { reference, projections, .. } => {
                        self.stored_projections(&reference.projections)
                            .is_some_and(|(_, precise)| precise)
                            && self.stored_projections(projections).is_some_and(|(_, precise)| precise)
                    }
                    Origin::Storage(place) => {
                        self.stored_projections(&place.projections).is_some_and(|(_, precise)| precise)
                    }
                    _ => true,
                };

                if !precise_source {
                    entry.1 = false;
                }

                let Some(relation) = self.result_reference(&place, &target.origin, ty, false, true)? else {
                    entry.1 = false;
                    continue;
                };

                if relation.is_backing_region() {
                    entry.0.insert(relation);
                } else if relation.entry().is_some() {
                    entry
                        .0
                        .insert(relation.with_provenance(DependencyReferenceProvenance::InputRegions));
                } else {
                    entry.1 = false;
                }
            }
        }

        let mut values = Vec::new();
        let mut references = Vec::new();

        for (destination, (relations, complete)) in physical {
            references.extend(relations);

            if !complete {
                values.push(DependencyStoredValue::new(destination, [], false));
            }
        }

        Ok((values, references))
    }

    fn stored_endpoint(
        &self,
        target: &crate::analysis::storage_flow::memory::Target,
        source: bool,
        anchors: &super::super::stored::StorageAnchors,
    ) -> crate::CheckerQueryResult<Option<(bray_symbols::DependencyStoredValuePath, Place, bool)>, C::UpstreamError>
    {
        if target.previous {
            return Ok(None);
        }

        let (place, terminal) = match &target.origin {
            Origin::Storage(place) => {
                let Some(root) = self.formal_root(place.root) else {
                    return Ok(None);
                };

                if source == (root == DependencySubjectRoot::Result) {
                    return Ok(None);
                }

                (place.clone(), 0)
            }
            Origin::Entry { reference, layer, kind, projections } => {
                let Some(root) = self.formal_root(reference.root) else {
                    return Ok(None);
                };

                if root == DependencySubjectRoot::Result {
                    return Ok(None);
                }

                let mut projections = projections.to_vec();
                let mut terminal = *layer;

                if *kind == bray_symbols::DependencyReferenceKind::Address {
                    projections.insert(0, StorageProjection::AddressTarget);
                    terminal = terminal.checked_sub(1).expect("entry reference has a positive layer");
                }

                let mut combined = reference.projections.to_vec();

                combined.extend(projections.iter().copied());

                if !projections.is_empty() {
                    let Some(ty) = self.storage.identity_type(reference.root) else {
                        return Ok(None);
                    };

                    let Some((_, prepared)) =
                        crate::storage::reference_path(self.request, ty, combined.clone().into(), None)?
                    else {
                        return Ok(None);
                    };

                    let implied = prepared
                        .reads()
                        .filter(|(_, index, _, _)| *index == reference.projections.len())
                        .count();

                    let expected = if *kind == bray_symbols::DependencyReferenceKind::Address {
                        *layer
                    } else {
                        terminal
                    };

                    if implied != expected {
                        return Ok(None);
                    }

                    terminal = 0;
                }

                (Place { root: reference.root, projections: combined.into() }, terminal)
            }
            Origin::Allocation { allocation, projections, .. }
            | Origin::Returned { reference: allocation, projections, .. }
                if !source =>
            {
                let allocated = matches!(&target.origin, Origin::Allocation { .. });

                let Some((anchor, prefix, owned)) = anchors
                    .get(&(allocation.clone(), allocated))
                    .into_iter()
                    .flatten()
                    .find(|(_, prefix, _)| projections.starts_with(prefix))
                else {
                    return Ok(None);
                };

                let mut path = anchor.projections.to_vec();

                path.push(if *owned {
                    StorageProjection::OwnedTarget
                } else {
                    StorageProjection::AddressTarget
                });

                path.extend_from_slice(&projections[prefix.len()..]);

                let Some(ty) = self.storage.identity_type(anchor.root) else {
                    return Ok(None);
                };

                if crate::storage::reference_path(self.request, ty, path.clone().into(), None)?.is_none() {
                    return Ok(None);
                }

                (Place { root: anchor.root, projections: path.into() }, 0)
            }
            _ => return Ok(None),
        };

        let Some(root) = self.formal_root(place.root) else {
            return Ok(None);
        };

        let Some((projections, precise)) = self.stored_projections(&place.projections) else {
            return Ok(None);
        };

        Ok(Some((
            DependencyStoredValuePath::new(
                DependencySubject::new(root, projections),
                u32::try_from(terminal).expect("checked borrow depth fits the portable path"),
            ),
            place,
            precise,
        )))
    }

    // These paths describe may-carry storage, so dynamic selectors may widen
    // without changing the authority-bearing projection conversion.
    pub(super) fn stored_projections(
        &self,
        projections: &[bray_bound_tree::StorageProjection],
    ) -> Option<(Vec<bray_symbols::DependencyProjection>, bool)> {
        let mut precise = true;
        let mut result = Vec::with_capacity(projections.len());

        for projection in projections.iter().copied() {
            result.push(match projection {
                StorageProjection::AnyElement => DependencyProjection::AnyElement,
                StorageProjection::Element(_)
                | StorageProjection::ElementFromInput(_)
                | StorageProjection::ElementFromEnd(_) => {
                    precise = false;

                    DependencyProjection::AnyElement
                }
                _ => dependency_projection(self.request, projection)?,
            });
        }

        Some((result, precise))
    }

    pub(super) fn physical_reference_kind(
        &self,
        slot: &Place,
        mut ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyReferenceKind>, C::UpstreamError> {
        for projection in slot.projections.iter().copied() {
            let projected = crate::storage::projected_storage_type(self.request, ty, projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            ty = projected;
        }

        Ok(crate::representation::reference_kind(self.request, ty))
    }
}
