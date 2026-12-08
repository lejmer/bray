use super::super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Origin, Place, ReferenceBounds, ReferenceExit};
use crate::storage::{dependency_projection, dependency_projections};
use bray_bound_tree::StorageProjection;
use bray_symbols::{DependencyBorrowRelation, DependencySubject};
use bray_symbols::{DependencySubjectRoot, TypeData};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(super) fn borrow_relations(
        &self,
        references: &ReferenceExit<'_>,
    ) -> crate::CheckerQueryResult<Vec<DependencyBorrowRelation>, C::UpstreamError> {
        let mut relations = Vec::new();
        let mut unbounded = std::collections::BTreeSet::new();
        let mut allocations = std::collections::BTreeMap::new();

        // A portable anchor denotes one producing region. A mixed slot cannot
        // name two regions, even if both came from the same source site.
        for (slot, address, bounds) in references.addresses() {
            if bounds == ReferenceBounds::Unknown || address.targets.len() != 1 {
                continue;
            }

            let target = address.targets.first().expect("one region identifies its producer");

            let Origin::Allocation { allocation, projections, .. } = &target.origin else {
                continue;
            };

            let Some(root) = self.formal_root(slot.root) else {
                continue;
            };

            let Some(ty) = self.storage.identity_type(slot.root) else {
                continue;
            };

            if !projections.contains(&StorageProjection::OwnedTarget)
                && self.reference_kind(slot, ty)? == Some(bray_symbols::DependencyReferenceKind::Address)
                && let Some(exit) = dependency_projections(self.request, &slot.projections)
            {
                allocations
                    .entry((allocation, target.previous))
                    .or_insert_with(|| DependencySubject::new(root, exit));
            }
        }

        for (slot, target, exact, bounds) in references.targets() {
            if self.formal_root(slot.root).is_none() {
                continue;
            }

            let Some(ty) = self.storage.identity_type(slot.root) else {
                continue;
            };

            let allocation_relation = if let Origin::Allocation { allocation, projections, .. } = &target.origin
                && bounds != ReferenceBounds::Unknown
                && !projections.contains(&StorageProjection::OwnedTarget)
                && let Some(anchor) = allocations.get(&(allocation, target.previous))
                && let Some(exit) = dependency_projections(self.request, &slot.projections)
                && let Some(target_projections) = dependency_projections(self.request, projections)
                && self.reference_kind(slot, ty)? == Some(bray_symbols::DependencyReferenceKind::Address)
            {
                let exit = DependencySubject::new(
                    self.formal_root(slot.root).expect("allocation output has a formal root"),
                    exit,
                );

                Some(
                    DependencyBorrowRelation::new_allocation(
                        anchor.clone(),
                        exit,
                        bray_symbols::DependencyReferenceKind::Address,
                    )
                    .with_target_projections(target_projections),
                )
            } else {
                None
            };

            let relation = if allocation_relation.is_some() {
                allocation_relation
            } else {
                self.result_reference(slot, &target.origin, ty, exact, false)?
            };

            if let Some(relation) = relation {
                let bounded = match bounds {
                    ReferenceBounds::Known => true,
                    ReferenceBounds::InputRegions => true,
                    ReferenceBounds::Displaced => relation.kind() == bray_symbols::DependencyReferenceKind::Address,
                    ReferenceBounds::Unknown => false,
                };

                if bounded {
                    let exact = exact && relation.entry().is_some();

                    let relation = relation.with_exactness(exact);

                    let relation = if bounds == ReferenceBounds::InputRegions
                        || relation.allocation().is_some() && (target.previous || bounds == ReferenceBounds::Displaced)
                        || relation
                            .target_projections()
                            .contains(&bray_symbols::DependencyProjection::AnyElement)
                    {
                        relation.with_provenance(bray_symbols::DependencyReferenceProvenance::InputRegions)
                    } else {
                        relation
                    };

                    relations.push((slot.clone(), relation));
                } else {
                    unbounded.insert(slot.clone());
                }
            } else {
                unbounded.insert(slot.clone());
            }
        }

        let empty = references.empty_slots().map(|slot| (slot, false));
        let absent = references.no_payload_slots().map(|slot| (slot, true));

        for (slot, absent) in empty.chain(absent) {
            let Some(root) = self.formal_root(slot.root) else {
                continue;
            };

            let ty = self
                .storage
                .identity_type(slot.root)
                .expect("published reference has its storage type");

            let Some(kind) = self.reference_kind(slot, ty)? else {
                continue;
            };

            let Some(projections) = dependency_projections(self.request, &slot.projections) else {
                continue;
            };

            let exit = bray_symbols::DependencySubject::new(root, projections);

            let relation = if absent {
                DependencyBorrowRelation::new_no_payload(exit, kind)
            } else {
                DependencyBorrowRelation::new_empty(exit, kind)
            };

            relations.push((slot.clone(), relation));
        }

        Ok(relations
            .into_iter()
            .filter_map(|(slot, relation)| (!unbounded.contains(&slot)).then_some(relation))
            .collect())
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn reference_kind(
        &self,
        slot: &Place,
        mut ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyReferenceKind>, C::UpstreamError> {
        let Some(projections) = dependency_projections(self.request, &slot.projections) else {
            return Ok(None);
        };

        for projection in projections {
            let projected = crate::storage::projected_value_type(self.request, ty, projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            ty = projected;
        }

        Ok(crate::representation::reference_kind(self.request, ty))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn formal_root(
        &self,
        identity: bray_bound_tree::StorageIdentityId,
    ) -> Option<DependencySubjectRoot> {
        let reference = match self.storage.identity(identity)? {
            bray_bound_tree::StorageIdentity::Parameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Surface(parameter.into())
            }
            bray_bound_tree::StorageIdentity::ContractParameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::AnonymousParameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::Receiver(receiver) => {
                bray_bound_tree::BoundReferenceTarget::Surface(receiver.into())
            }
            bray_bound_tree::StorageIdentity::Result(_) => {
                return Some(DependencySubjectRoot::Result);
            }
            bray_bound_tree::StorageIdentity::Static(selection) => {
                let declaration = selection.template().declaration();
                let values = self.request.semantic_values();

                let duration = self.request.static_dependencies()[&declaration]
                    .static_duration()
                    .expect("prepared static roots retain their ownership domain");

                let reference = values
                    .intern_static_reference(selection.as_ref().clone())
                    .expect("planned static references fit the semantic store");

                return Some(DependencySubjectRoot::StaticInstance(reference, duration));
            }
            _ => return None,
        };

        crate::dependency::parameter_root(self.request, reference)
    }

    pub(super) fn result_reference(
        &self,
        slot: &Place,
        origin: &Origin,
        ty: bray_symbols::TypeId,
        exact: bool,
        physical: bool,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyBorrowRelation>, C::UpstreamError> {
        let static_source = match origin {
            Origin::Storage(path) => self
                .formal_root(path.root)
                .filter(|root| root.is_static())
                .map(|root| (root, path.projections.as_ref())),
            Origin::Static { root, projections, .. } => Some((*root, projections.as_ref())),
            _ => None,
        };

        if let Some((root, projections)) = static_source {
            let Some(entry) = dependency_projections(self.request, projections) else {
                return Ok(None);
            };

            let Some(exit) = dependency_projections(self.request, &slot.projections) else {
                return Ok(None);
            };

            let kind = if physical {
                self.physical_reference_kind(slot, ty)?
            } else {
                self.reference_kind(slot, ty)?
            };

            let Some(kind) = kind else {
                return Ok(None);
            };

            let exit_root = self
                .formal_root(slot.root)
                .expect("static borrow exits through a formal subject");

            return Ok(Some(DependencyBorrowRelation::new(
                Some(DependencySubject::new(root, entry)),
                DependencySubject::new(exit_root, exit),
                kind,
            )));
        }

        let source = match origin {
            Origin::Entry { reference: path, .. } => Some((path, true)),
            Origin::Storage(path) => Some((path, false)),
            Origin::Allocation { .. } | Origin::Returned { .. } | Origin::BackingRegion | Origin::Static { .. } => None,
        };

        let Some((target, stored_reference)) = source else {
            let Some(exit) = (if physical {
                self.stored_projections(&slot.projections).map(|(path, _)| path)
            } else {
                dependency_projections(self.request, &slot.projections)
            }) else {
                return Ok(None);
            };

            let kind = if physical {
                self.physical_reference_kind(slot, ty)?
            } else {
                self.reference_kind(slot, ty)?
            };

            // An ordinary borrow's lifetime is established separately. Static and
            // forwarded external origins need no invented alias to a call input.
            return Ok(kind
                .filter(|kind| {
                    *kind == bray_symbols::DependencyReferenceKind::Address
                        || !matches!(origin, Origin::Allocation { .. })
                })
                .map(|kind| {
                    let exit = bray_symbols::DependencySubject::new(
                        self.formal_root(slot.root).expect("reference exit has a formal root"),
                        exit,
                    );

                    if origin.is_backing_region() || matches!(origin, Origin::Allocation { .. }) {
                        bray_symbols::DependencyBorrowRelation::new_backing_region(exit, kind)
                    } else {
                        bray_symbols::DependencyBorrowRelation::new(None, exit, kind)
                    }
                }));
        };

        let Some(root) = self.formal_root(target.root) else {
            return Ok(None);
        };

        if root == DependencySubjectRoot::Result {
            return Ok(None);
        }

        let Some(entry) = (if physical {
            self.stored_projections(&target.projections).map(|(path, _)| path)
        } else {
            dependency_projections(self.request, &target.projections)
        }) else {
            return Ok(None);
        };

        let Some(exit) = (if physical {
            self.stored_projections(&slot.projections).map(|(path, _)| path)
        } else {
            dependency_projections(self.request, &slot.projections)
        }) else {
            return Ok(None);
        };

        let Some(mut entry_type) = self.storage.identity_type(target.root) else {
            return Ok(None);
        };

        if !stored_reference && !matches!(self.request.semantic_values().type_data(entry_type), TypeData::Borrow { .. })
        {
            return Ok(None);
        }

        for projection in &entry {
            let projected = crate::storage::projected_value_type(self.request, entry_type, *projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            entry_type = projected;
        }

        // This target is the field's storage, not a reference value held in that field.
        if !stored_reference
            && !entry.is_empty()
            && crate::representation::reference_kind(self.request, entry_type).is_some()
        {
            return Ok(None);
        }

        let kind = if physical {
            self.physical_reference_kind(slot, ty)?
        } else {
            self.reference_kind(slot, ty)?
        };

        let Some(kind) = kind else {
            return Ok(None);
        };

        let target_projections = match origin {
            Origin::Entry { projections, .. } if physical => self.stored_projections(projections).map(|(path, _)| path),
            Origin::Entry { projections, .. }
                if !exact
                    || projections
                        .iter()
                        .any(|projection| matches!(projection, StorageProjection::ElementFromInput(_))) =>
            {
                projections
                    .iter()
                    .copied()
                    .map(|projection| match projection {
                        bray_bound_tree::StorageProjection::Element(_)
                        | bray_bound_tree::StorageProjection::ElementFromInput(_)
                        | bray_bound_tree::StorageProjection::AnyElement
                        | bray_bound_tree::StorageProjection::ElementFromStart(_)
                        | bray_bound_tree::StorageProjection::ElementFromEnd(_) => {
                            Some(bray_symbols::DependencyProjection::AnyElement)
                        }
                        projection => dependency_projection(self.request, projection),
                    })
                    .collect::<Option<Vec<_>>>()
            }
            Origin::Entry { projections, .. } => dependency_projections(self.request, projections),
            _ => Some(Vec::new()),
        };

        let Some(target_projections) = target_projections else {
            return Ok(None);
        };

        Ok(Some(
            bray_symbols::DependencyBorrowRelation::new(
                Some(bray_symbols::DependencySubject::new(root, entry)),
                bray_symbols::DependencySubject::new(
                    self.formal_root(slot.root).expect("reference exit has a formal root"),
                    exit,
                ),
                kind,
            )
            .with_dereferences(match origin {
                Origin::Entry { layer, .. } => {
                    u32::try_from(layer - 1).expect("borrow layers fit the bounded source type")
                }
                _ => 0,
            })
            .with_target_projections(target_projections),
        ))
    }
}
