use std::collections::HashMap;

use bray_ir::{
    MirBlockId, MirOperation, MirOperationId, MirPlace, MirProjection, MirProjectionKind, MirStorageKind, MirSuccessor,
    MirTerminatorKind, MirUnit,
};

use crate::body::dataflow::{BodyLocation, ForwardAnalysis, solve_forward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;

/// The places that any other code may change, because they are static or the body has made a raw pointer to them.
pub(super) struct ExposedPlaces {
    places: Box<[MirPlace]>,
    /// The exposed places at each location that has some.
    locations: HashMap<BodyLocation, DenseSet<ExposedId>>,
}

#[derive(Clone, Copy)]
struct ExposedId(usize);

impl DenseIndex for ExposedId {
    fn index(self) -> usize {
        self.0
    }

    fn from_index(index: usize) -> Self {
        Self(index)
    }
}

/// Follows which places the body has exposed on some way to a point.
struct Exposure {
    entry: DenseSet<ExposedId>,
    unreached: DenseSet<ExposedId>,
    exposing: HashMap<MirOperationId, DenseSet<ExposedId>>,
}

impl ExposedPlaces {
    /// Finds the exposed places, given what each operation that makes a raw pointer points into.
    pub(super) fn find(unit: &MirUnit, facts: &BodyFacts, pointers: Vec<(MirOperationId, MirPlace)>) -> Self {
        // A static of the language never changes. Other code can write to a native one.
        let mut places = unit
            .storages_with_ids()
            .filter(|(_, storage)| matches!(storage.kind(), MirStorageKind::NativeStatic(_)))
            .map(|(id, storage)| MirPlace::new(id, [], storage.ty()))
            .collect::<Vec<_>>();

        let statics = places.len();

        let pointers = pointers
            .into_iter()
            .map(|(operation, place)| {
                let position = places.iter().position(|known| *known == place).unwrap_or_else(|| {
                    places.push(place);

                    places.len() - 1
                });

                (operation, ExposedId(position))
            })
            .collect::<Vec<_>>();

        let mut locations = HashMap::new();

        if !places.is_empty() {
            let unreached = DenseSet::empty(places.len());
            let mut entry = unreached.clone();
            let mut exposing = HashMap::<_, DenseSet<_>>::new();

            (0..statics).for_each(|index| entry.insert(ExposedId(index)));

            for (operation, place) in pointers {
                exposing.entry(operation).or_insert_with(|| unreached.clone()).insert(place);
            }

            let exposure = Exposure { entry, unreached, exposing };
            let exposed = solve_forward(unit, facts, &exposure);

            for block in facts.order() {
                exposed.replay(&exposure, unit, *block, |location, state| {
                    if state.iter().next().is_some() {
                        locations.insert(location, state.clone());
                    }
                });
            }
        }

        Self { places: places.into(), locations }
    }

    pub(super) fn at(&self, location: BodyLocation) -> impl Iterator<Item = &MirPlace> {
        self.locations
            .get(&location)
            .into_iter()
            .flat_map(|exposed| exposed.iter().map(|id| &self.places[id.index()]))
    }
}

impl ForwardAnalysis for Exposure {
    type State = DenseSet<ExposedId>;

    fn unreached(&self) -> Self::State {
        self.unreached.clone()
    }

    fn entry(&self) -> Self::State {
        self.entry.clone()
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, _: &MirOperation) {
        if let Some(exposed) = self.exposing.get(&id) {
            state.union_with(exposed);
        }
    }

    fn apply_terminator(&self, _: &mut Self::State, _: MirBlockId, _: &MirTerminatorKind) {}

    fn apply_edge(&self, _: &mut Self::State, _: MirBlockId, _: &MirSuccessor<'_>) {}

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}

/// Returns everything that a raw pointer to a place may reach: the place itself, or the whole sequence when it is an
/// element, because an offset leads from one element to another.
pub(super) fn pointed_into(unit: &MirUnit, place: &MirPlace) -> MirPlace {
    let is_element = |projection: &MirProjection| {
        matches!(
            projection.kind(),
            MirProjectionKind::ElementFromStart(_)
                | MirProjectionKind::ElementFromEnd(_)
                | MirProjectionKind::Index(_)
                | MirProjectionKind::Slice { .. }
        )
    };

    let projections = place.projections();

    let Some(element) = projections.iter().position(is_element) else {
        return place.clone();
    };

    let before = &projections[..element];

    let storage = || {
        unit.storage(place.storage())
            .expect("a loan's storage belongs to its body")
            .ty()
    };

    MirPlace::new(
        place.storage(),
        before.iter().cloned(),
        before.last().map_or_else(storage, MirProjection::result_type),
    )
}
