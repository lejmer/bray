use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{StorageInvalidation, StoragePath, StoragePlan, StorageProjection};
use bray_symbols::{TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::super::shape::cached_shape;

use bray_bound_tree::StorageObservationKind as Observation;

/// Observations at the projections below one typed root.

use super::model::{AtomicDomain, Footprint, RootObservations};

/// Observations that may include protected atomic payloads, including unknown raw reachability.
/// Ordinary fields remain live: an atomic update neither replaces nor retires their owner.
pub(crate) fn prepare<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
) -> Result<Footprint, CheckerQueryError<C::UpstreamError>> {
    let mut footprint = Footprint::default();

    let static_types = footprint.observe_accesses(request, storage, dependencies);

    // Logical clauses observe only fields actually projected by the expression.
    // Expanding unrelated pointees would demand unrelated callable contracts.
    let clause = matches!(
        storage.kind(),
        bray_bound_tree::BoundUnitKind::ContractClause | bray_bound_tree::BoundUnitKind::PredicateDefinition
    );

    for (root, identity) in storage.identity_entries() {
        let access = storage.root_access(root);
        let ty = storage.storage_type(root);

        if clause || ty.is_none() {
            let path = StoragePath::root(root);

            if let Some(ty) = ty
                && matches!(request.semantic_values().type_data(ty), TypeData::Borrow { .. })
            {
                footprint.references.push((path.clone(), ty));
            }

            if let Some(access) = access {
                footprint.atomic_domain().0.insert(access, vec![path]);
            }

            continue;
        }

        let ty = ty.expect("a represented root retains its storage type");

        let shared = match request.semantic_values().type_data(ty) {
            TypeData::Borrow { kind: bray_symbols::BorrowKind::Shared, target } => Some(*target),
            _ => None,
        };

        let ty = shared.unwrap_or(ty);

        let (observations, complete_value) =
            footprint.root_shape(request, root, &identity, ty, static_types.get(&root))?;

        if complete_value {
            let path = StoragePath::root(root);

            if shared.is_some() {
                // Borrowed owners retain their whole observation only while the
                // existing referent and exposure checks preserve this exact value.
                footprint
                    .borrowed_observations
                    .entry(path.clone())
                    .or_insert_with(|| (bray_symbols::BorrowKind::Shared, ty, Vec::new()))
                    .2
                    .push((path, Observation::Mutable));
            } else if identity.is_invocation_owned(storage.kind()) {
                footprint
                    .owned_observations
                    .entry(root)
                    .or_default()
                    .push((path, Observation::Mutable));
            }
        }

        let borrowed_paths = borrowed_paths(request, &observations, shared.map(|_| ty));
        let owned = identity.is_invocation_owned(storage.kind());

        let paths: Vec<_> = observations
            .iter()
            .filter_map(|(projections, observation)| {
                footprint.record_root_observation(
                    root,
                    &identity,
                    (owned, shared.is_some()),
                    &borrowed_paths,
                    projections,
                    observation,
                )
            })
            .collect();

        if !paths.is_empty()
            && let Some(access) = access
        {
            footprint.atomic_domain().0.insert(access, paths);
        }
    }

    // Each evaluated capture reads the prepared range for its storage path.
    footprint.references.sort_by(|(left, _), (right, _)| left.cmp(right));

    Ok(footprint)
}

/// The reference slots among a root's observations that hold loans, keyed by their projections, with the loan's
/// kind and target type. A root that is itself a shared loan of `shared` is the slot with no projections.
fn borrowed_paths<'observations, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    observations: &'observations RootObservations,
    shared: Option<TypeId>,
) -> BTreeMap<&'observations [StorageProjection], (bray_symbols::BorrowKind, TypeId)> {
    let mut borrowed_paths = observations
        .iter()
        .filter_map(|(path, observation)| {
            let Observation::Reference(ty) = observation else {
                return None;
            };

            let data = request.semantic_values().type_data(*ty);

            let TypeData::Borrow { kind, target } = data else {
                return None;
            };

            Some((path.as_slice(), (*kind, *target)))
        })
        .collect::<BTreeMap<_, _>>();

    if let Some(ty) = shared {
        borrowed_paths.insert(&[], (bray_symbols::BorrowKind::Shared, ty));
    }

    borrowed_paths
}

impl Footprint {
    /// The access paths and stable observations of the atomic observation domain that construction fills.
    fn atomic_domain(&mut self) -> AtomicDomain<'_> {
        let Some(StorageInvalidation::Observed { accesses, stable_descriptors, stable_values, .. }) = &mut self.atomic
        else {
            unreachable!("footprint construction starts with its complete observation domain");
        };

        (accesses, stable_descriptors, stable_values)
    }

    /// The observations of a typed root, kept only where every static specialization that aliases the root has
    /// them, and whether every one of those shapes completely describes the value. Records the root's references
    /// and, for storage initialized at entry, its whole sources.
    fn root_shape<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        root: bray_bound_tree::StorageIdentityId,
        identity: &bray_bound_tree::StorageIdentity,
        ty: TypeId,
        static_types: Option<&BTreeSet<TypeId>>,
    ) -> crate::CheckerQueryResult<(RootObservations, bool), C::UpstreamError> {
        let complete_reference_types = std::sync::Arc::get_mut(&mut self.complete_reference_types)
            .expect("a new footprint owns its type cache before publication");

        let shape = cached_shape(request, ty, &mut self.shapes, complete_reference_types)?;

        self.references.extend(
            shape
                .references
                .iter()
                .map(|(projections, ty)| (StoragePath { root, projections: projections.clone().into() }, *ty)),
        );

        if identity.is_initialized_at_entry() {
            self.whole_sources.extend(
                shape
                    .whole_sources
                    .iter()
                    .map(|(projections, ty)| (StoragePath { root, projections: projections.clone().into() }, *ty)),
            );
        }

        let mut observations = shape.observations.iter().cloned().collect::<BTreeSet<_>>();

        let mut complete_value = shape.complete_value;

        // Aliasing groups static specializations by declaration. Preserve a marker
        // only when every selected storage shape proves that same observation.
        for ty in static_types.into_iter().flatten() {
            let shape = cached_shape(request, *ty, &mut self.shapes, complete_reference_types)?;

            complete_value &= shape.complete_value;

            self.references.extend(
                shape
                    .references
                    .iter()
                    .map(|(projections, ty)| (StoragePath { root, projections: projections.clone().into() }, *ty)),
            );

            shape.merge_observations(&mut observations);
        }

        Ok((observations, complete_value))
    }

    /// Record one observation of a typed root as an owned, borrowed, marker or discriminant observation, keyed by
    /// `owned` and `shared` for an invocation-owned or shared root. Atomic operations preserve address descriptors.
    /// Returns the path of a mutable observation, which only the atomic operation's own accesses can change.
    fn record_root_observation(
        &mut self,
        root: bray_bound_tree::StorageIdentityId,
        identity: &bray_bound_tree::StorageIdentity,
        (owned, shared): (bool, bool),
        borrowed_paths: &BTreeMap<&[StorageProjection], (bray_symbols::BorrowKind, TypeId)>,
        projections: &[StorageProjection],
        observation: &Observation,
    ) -> Option<StoragePath> {
        let path = StoragePath { root, projections: projections.into() };

        let borrowed = match observation {
            Observation::Value
            | Observation::InlineBits
            | Observation::Address
            | Observation::Identity
            | Observation::Marker(_)
            | Observation::Discriminant
            | Observation::Initialization => (0..=projections.len()).rev().find_map(|length| {
                borrowed_paths
                    .get(&projections[..length])
                    .map(|(kind, ty)| (StoragePath { root, projections: projections[..length].into() }, *kind, *ty))
            }),
            _ => None,
        };

        match observation {
            Observation::Reference(_) => {
                if owned
                    && StoragePath::inline_projections(projections)
                    && !(0..projections.len()).any(|length| borrowed_paths.contains_key(&projections[..length]))
                {
                    // A write to a sibling can reach the containing value without
                    // changing this inline slot or the loan stored in it.
                    self.owned_observations
                        .entry(root)
                        .or_default()
                        .push((path, Observation::Identity));
                }

                None
            }
            Observation::Identity | Observation::Marker(_) | Observation::Initialization => {
                if shared || owned || matches!(identity, bray_bound_tree::StorageIdentity::Static(_)) {
                    if let Observation::Marker(ty) = observation
                        && borrowed.is_none()
                    {
                        // Borrowed markers use their loan's physical referents
                        // below. A logical reference slot is not that storage.
                        self.empty_markers.insert(path.clone(), *ty);
                    }

                    if let Some((reference, kind, ty)) = borrowed {
                        self.borrowed_observations
                            .entry(reference)
                            .or_insert_with(|| (kind, ty, Vec::new()))
                            .2
                            .push((path, *observation));
                    } else {
                        self.owned_observations.entry(root).or_default().push((path, *observation));
                    }
                }

                None
            }
            Observation::Discriminant => {
                if borrowed.is_none() && owned {
                    self.owned_observations
                        .entry(root)
                        .or_default()
                        .push((path.clone(), Observation::Discriminant));
                }

                if let Some((reference, kind, ty)) = borrowed {
                    self.borrowed_observations
                        .entry(reference)
                        .or_insert_with(|| (kind, ty, Vec::new()))
                        .2
                        .push((path.clone(), Observation::Discriminant));
                }

                if shared || owned {
                    self.discriminants.entry(root).or_default().insert(path);
                }

                None
            }
            Observation::Value | Observation::InlineBits | Observation::Address => {
                if *observation == Observation::Address {
                    let (_, descriptors, values) = self.atomic_domain();

                    observation.record_preservation(path.clone(), descriptors, values);
                }

                if let Some((reference, kind, ty)) = borrowed {
                    self.borrowed_observations
                        .entry(reference)
                        .or_insert_with(|| (kind, ty, Vec::new()))
                        .2
                        .push((path.clone(), *observation));
                } else if owned {
                    self.owned_observations
                        .entry(root)
                        .or_default()
                        .push((path.clone(), *observation));
                }

                // Atomic operations cannot change ordinary inline values
                // or address descriptors. Their protected payload remains
                // a separate mutable observation.
                None
            }
            Observation::Mutable => Some(path),
        }
    }
}
