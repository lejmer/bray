use bray_bound_tree::CheckedMemoryOperationKind as Operation;
use bray_symbols::DependencyStorageEffect as Effect;
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{StorageInvalidation, StoragePath, StoragePlan, StorageProjection};
use bray_symbols::{NamedTypeSymbolId, TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::super::shape::{Shape, cached_shape};

use bray_bound_tree::StorageObservationKind as Observation;

/// Observations at the projections below one typed root.

use super::effects::{prepare_effects};

pub(super) type RootObservations = BTreeSet<(Vec<StorageProjection>, Observation)>;

/// Observations at the access paths below one root.
type PathObservations = Vec<(StoragePath, Observation)>;

/// The access paths, stable descriptors and stable values of an atomic observation domain.
pub(super) type AtomicDomain<'footprint> = (
    &'footprint mut BTreeMap<bray_bound_tree::StorageAccessId, Vec<StoragePath>>,
    &'footprint mut BTreeSet<StoragePath>,
    &'footprint mut BTreeMap<StoragePath, Observation>,
);

#[derive(Debug, Default)]
pub(crate) struct Footprint {
    pub(crate) atomic: Option<StorageInvalidation>,
    pub(crate) references: Vec<(StoragePath, TypeId)>,
    pub(crate) whole_sources: Vec<(StoragePath, TypeId)>,
    pub(crate) complete_reference_types: std::sync::Arc<BTreeMap<TypeId, bool>>,
    pub(crate) owned_observations: BTreeMap<bray_bound_tree::StorageIdentityId, PathObservations>,
    pub(crate) borrowed_observations: BTreeMap<StoragePath, (bray_symbols::BorrowKind, TypeId, PathObservations)>,
    pub(crate) empty_markers: BTreeMap<StoragePath, TypeId>,
    pub(crate) discriminants: BTreeMap<bray_bound_tree::StorageIdentityId, BTreeSet<StoragePath>>,
    pub(super) shapes: BTreeMap<TypeId, Shape>,
}

impl Footprint {
    pub(crate) fn references_below<'a>(
        &'a self,
        path: &'a StoragePath,
    ) -> impl Iterator<Item = (&'a StoragePath, TypeId)> {
        let first = self.references.partition_point(|(candidate, _)| candidate < path);

        self.references[first..]
            .iter()
            .take_while(move |(candidate, _)| path.contains(candidate))
            .map(|(candidate, ty)| (candidate, *ty))
    }

    pub(crate) fn typed_observations(&self, ty: TypeId) -> impl Iterator<Item = (&[StorageProjection], Observation)> {
        self.shapes
            .get(&ty)
            .into_iter()
            .flat_map(|shape| shape.observations.iter())
            .map(|(path, kind)| (path.as_slice(), *kind))
    }

    pub(crate) fn prepare_inline_whole_sources<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        ty: TypeId,
    ) -> Result<Vec<std::sync::Arc<[StorageProjection]>>, CheckerQueryError<C::UpstreamError>> {
        let complete = std::sync::Arc::get_mut(&mut self.complete_reference_types)
            .expect("entry type preparation precedes storage-state initialization");

        let shape = cached_shape(request, ty, &mut self.shapes, complete)?;
        let mut sources = Vec::new();

        for (path, reached) in shape
            .whole_sources
            .iter()
            .filter(|(path, _)| !path.is_empty() && StoragePath::inline_projections(path))
        {
            let projections = std::sync::Arc::from(path.as_slice());

            if let Some((_, route)) =
                super::super::super::reference_path(request, ty, std::sync::Arc::clone(&projections), Some(*reached))?
                && route.steps().is_empty()
            {
                sources.push(projections);
            }
        }

        Ok(sources)
    }

    pub(crate) fn carries_no_borrows(&self, values: &bray_symbols::SemanticValueStore, ty: TypeId) -> bool {
        self.shapes.get(&ty).is_some_and(|shape| shape.carries_no_borrows(values))
    }

    pub(crate) fn reference_shape(&self, ty: TypeId) -> (bool, Vec<&[StorageProjection]>) {
        let shape = self.shapes.get(&ty).expect("assignment target shape is prepared");

        let candidates = shape
            .references
            .iter()
            .map(|(path, _)| path.as_slice())
            .collect::<BTreeSet<_>>();

        let mut slots = Vec::<&[StorageProjection]>::new();

        for path in candidates {
            // A stored descriptor is inline. Its reached fields belong to another value.
            if slots.last().is_none_or(|parent| !path.starts_with(parent)) {
                slots.push(path);
            }
        }

        (shape.complete_references, slots)
    }

    pub(super) fn observe_accesses<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        dependencies: &bray_bound_tree::CheckedDependencyContracts,
    ) -> BTreeMap<bray_bound_tree::StorageIdentityId, BTreeSet<TypeId>> {
        self.atomic = Some(StorageInvalidation::Observed {
            transition: bray_bound_tree::StorageObservationTransition::Contents,
            scope: bray_bound_tree::StorageMutationScope::Unbounded,
            affected_pointees: None,
            accesses: BTreeMap::new(),
            snapshots: BTreeMap::new(),
            referents: BTreeSet::new(),
            stable_descriptors: BTreeSet::new(),
            stable_values: BTreeMap::new(),
            stable_reference_slots: Default::default(),
            normal_snapshots: Default::default(),
            stable_pointees: Default::default(),
        });

        let mut static_types = BTreeMap::<_, BTreeSet<_>>::new();

        let entry_owners = request
            .trusted_contracts()
            .into_iter()
            .flat_map(|contracts| {
                contracts.required_witnesses.iter().flat_map(|witness| {
                    witness
                        .subject
                        .carrier_inputs(request.semantic_values(), dependencies, witness.containing_value)
                })
            })
            .collect::<BTreeSet<_>>();

        for (access_id, access) in storage.access_entries() {
            if let bray_bound_tree::StorageAccessRoot::Storage(root) = access.root()
                && access.projections().is_empty()
                && !self.owned_observations.contains_key(&root)
                && storage
                    .identity(root)
                    .is_some_and(|identity| identity.is_invocation_owned(storage.kind()))
                && storage.storage_type(root).is_some_and(|ty| {
                    crate::representation::reference_kind(request, ty)
                        == Some(bray_symbols::DependencyReferenceKind::Address)
                })
                && crate::ExecutionPlace::storage_identity(storage, root)
                    .is_some_and(|owner| entry_owners.contains(&crate::ValueName::initial(&owner)))
            {
                // This owned slot is a protocol witness for the current entry.
                // Keeping its address value grants no unowned pointee permission.
                self.owned_observations
                    .entry(root)
                    .or_default()
                    .push((StoragePath::root(root), Observation::Identity));
            }

            let ty = request.semantic_values().unborrowed_type(access.reached_type());

            if matches!(
                request.semantic_values().type_data(ty),
                TypeData::Nullable(_) | TypeData::Named { definition: NamedTypeSymbolId::Union(_), .. }
            ) && let Some(path) = storage.logical_path(access_id)
            {
                self.discriminants.entry(path.root).or_default().insert(path.clone());
            }

            if let bray_bound_tree::StorageAccessRoot::Storage(root) = access.root()
                && access.projections().is_empty()
                && matches!(storage.identity(root), Some(bray_bound_tree::StorageIdentity::Static(_)))
            {
                static_types.entry(root).or_default().insert(access.reached_type());
            }
        }

        static_types
    }

    pub(crate) fn prepare_stores<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        memory: &bray_bound_tree::CheckedMemoryOperations,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let mut atomic = false;

        let complete_reference_types = std::sync::Arc::get_mut(&mut self.complete_reference_types)
            .expect("a new footprint owns its type cache before publication");

        let pointees = self
            .references
            .iter()
            .filter(|_| {
                !matches!(
                    storage.kind(),
                    bray_bound_tree::BoundUnitKind::ContractClause
                        | bray_bound_tree::BoundUnitKind::PredicateDefinition
                )
            })
            .filter_map(|(_, ty)| match request.semantic_values().type_data(*ty) {
                TypeData::Borrow { target, .. } => Some(*target),
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        for ty in pointees {
            cached_shape(request, ty, &mut self.shapes, complete_reference_types)?;
        }

        for plan in storage
            .access_plans()
            .iter()
            .filter(|plan| plan.purpose() == bray_bound_tree::StorageAccessPurpose::Assignment)
        {
            let ty = storage
                .access(plan.access())
                .expect("assignment retains its checked destination")
                .reached_type();

            cached_shape(request, ty, &mut self.shapes, complete_reference_types)?;
        }

        // Extend the existing closed-operation preparation. Each concrete pointee
        // shares the same cached shape used by ordinary assignment observations.
        for operation in memory.operations() {
            atomic |= matches!(
                operation.kind(),
                Operation::AtomicStore { .. }
                    | Operation::AtomicExchange { .. }
                    | Operation::AtomicCompareExchange { .. }
                    | Operation::AtomicFetch { .. }
            );

            let pointee = match operation.kind() {
                Operation::Read {
                    pointee,
                    kind: bray_bound_tree::MemoryReadKind::Move,
                }
                | Operation::VolatileRead {
                    pointee,
                    kind: bray_bound_tree::MemoryReadKind::Move,
                    ..
                }
                | Operation::Write { pointee }
                | Operation::Copy { pointee, .. }
                | Operation::VolatileWrite { pointee, .. } => *pointee,
                Operation::UninitMove { element }
                | Operation::UninitAssumeInitialized { element }
                | Operation::UninitWrite { element } => *element,
                _ => continue,
            };

            cached_shape(request, pointee, &mut self.shapes, complete_reference_types)?;
        }

        Ok(atomic)
    }

    pub(crate) fn prepare_effects<'a, C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        effects: impl IntoIterator<Item = &'a Effect>,
        reference_type: impl Fn(&bray_symbols::DependencySubject) -> Option<TypeId>,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let complete_reference_types = std::sync::Arc::get_mut(&mut self.complete_reference_types)
            .expect("effect observations are prepared before their type cache is published");

        prepare_effects(request, effects, &mut self.shapes, complete_reference_types, reference_type)
    }

    /// Borrows the original classification from the nearest owning or loan context.
    pub(crate) fn observations<'a>(
        &'a self,
        path: &'a StoragePath,
    ) -> impl Iterator<Item = (&'a StoragePath, Observation)> {
        let borrowed = (0..=path.projections.len()).rev().find_map(|length| {
            self.borrowed_observations.get(&StoragePath {
                root: path.root,
                projections: path.projections[..length].into(),
            })
        });

        let values = borrowed
            .map(|(_, _, values)| values)
            .or_else(|| self.owned_observations.get(&path.root));

        values
            .into_iter()
            .flatten()
            .filter(|(observed, _)| path.contains(observed))
            .map(|(path, kind)| (path, *kind))
    }

    /// Tag-free stores, with whether they also preserve unrelated identities.
    pub(crate) fn tag_free_store(&self, ty: TypeId) -> Option<bool> {
        let shape = self.shapes.get(&ty)?;

        (shape.is_reference_free()
            && !shape
                .observations
                .iter()
                .any(|(_, observation)| *observation == Observation::Discriminant))
        .then_some(
            shape.complete_value
                && shape
                    .observations
                    .iter()
                    .all(|(_, observation)| matches!(observation, Observation::Value | Observation::Address)),
        )
    }

    /// Nominal carriers transported inline by this already classified value type.
    /// Reachability and mutation authority remain with the resolved operation.
    pub(crate) fn inline_carriers(&self, ty: TypeId) -> Option<&BTreeSet<TypeId>> {
        self.shapes.get(&ty)?.inline_carriers.as_ref()
    }
}
