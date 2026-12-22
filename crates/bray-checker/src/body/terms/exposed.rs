use std::collections::{HashMap, HashSet};

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirStorageKind, MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::TypeData;

use super::reach::stops_the_body;
use crate::body::dataflow::{BodyLocation, ForwardAnalysis, body_block, body_operation, solve_forward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::loans::{BodyLoans, LoanAnalysis, LoanId, LoanState};

/// The places that code may change through a raw pointer without naming them.
pub(super) struct ExposedPlaces {
    places: Box<[MirPlace]>,
    /// The places at each location that any other code may change, because they are static or the body has handed out a
    /// raw pointer to them.
    locations: HashMap<BodyLocation, DenseSet<ExposedId>>,
    /// The places that the pointers of each raw write or copy may address.
    addressed: HashMap<MirOperationId, DenseSet<ExposedId>>,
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
struct Exposure<'found> {
    entry: DenseSet<ExposedId>,
    unreached: DenseSet<ExposedId>,
    exposing: &'found HashMap<BodyLocation, DenseSet<ExposedId>>,
}

/// The raw pointers of a body, and where other code gets them.
///
/// Until then only the body can use a pointer. Storing it in a local, passing it to another block or lending a local that
/// holds it to an operation that runs no other code keeps it in the body.
struct Pointers<'body> {
    unit: &'body MirUnit,
    body: &'body BodyLoans<'body>,
    analysis: LoanAnalysis<'body>,
    /// The operations that may change what lies outside the body or what a raw pointer addresses.
    changing: &'body HashSet<MirOperationId>,
    /// The loans that code can write through when it gets a raw pointer that the body uses.
    loans: DenseSet<LoanId>,
}

impl<'body> Pointers<'body> {
    fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        body: &'body BodyLoans<'body>,
        changing: &'body HashSet<MirOperationId>,
    ) -> Self {
        let loans = &body.loans;
        let analysis = LoanAnalysis::new(unit, facts, loans);
        let mut pointed = DenseSet::empty(loans.len());

        let is_pointer = |operand: &MirOperand| unit.operand_type(operand).is_some_and(|ty| loans.is_raw_pointer(ty));

        for block in facts.order() {
            body.held.replay(&analysis, unit, *block, |location, state| {
                for_each_input(unit, location, |operand| {
                    if is_pointer(operand) {
                        // Nothing may write through a pointer that comes from a shared borrow.
                        for loan in state.writable(loans, &analysis.operand(state, operand), false) {
                            pointed.insert(loan);
                        }
                    }
                });
            });
        }

        Self { unit, body, analysis, changing, loans: pointed }
    }

    /// Returns the loans of raw pointers that other code gets at a location.
    fn handed_out(&self, state: &LoanState, location: BodyLocation) -> DenseSet<LoanId> {
        let mut handed = DenseSet::empty(self.body.loans.len());

        let hand_out = |operand: &MirOperand, handed: &mut DenseSet<LoanId>| {
            handed.union_with(&self.analysis.reached_through_operand(state, operand));

            // What a borrow itself reaches is only lent.
            if !self.is_borrow(operand) {
                handed.union_with(&self.analysis.operand(state, operand));
            }
        };

        match location {
            BodyLocation::Operation(id) => {
                let operation = body_operation(self.unit, id).kind();

                match operation {
                    MirOperationKind::Store { destination, value, .. } if !self.is_local(destination) => {
                        hand_out(value, &mut handed);
                    }
                    MirOperationKind::Memory(memory) => match memory.kind() {
                        kind if kind.runs_outside_code() => {
                            operation.for_each_operand(|operand| hand_out(operand, &mut handed))
                        }
                        // Any code can make the pointer again from its address.
                        CheckedMemoryOperationKind::ExposeAddress { .. } => {
                            operation.for_each_operand(|operand| hand_out(operand, &mut handed))
                        }
                        kind if self.writes_memory(id, kind) => {
                            for (index, operand) in memory.operands().iter().enumerate() {
                                if kind.takes_value(index) {
                                    hand_out(operand, &mut handed);
                                } else if matches!(kind, CheckedMemoryOperationKind::Copy { .. }) {
                                    handed.union_with(&self.analysis.reached_through_operand(state, operand));
                                }
                            }
                        }
                        _ => {}
                    },
                    MirOperationKind::Async(_) => operation.for_each_operand(|operand| hand_out(operand, &mut handed)),
                    _ if self.changing.contains(&id) => {
                        operation.for_each_operand(|operand| hand_out(operand, &mut handed));

                        // Code that ends a value gets everything in it.
                        operation.for_each_place_effect(|storage, projections, effect| {
                            if effect == MirPlaceEffect::End {
                                handed.union_with(&self.analysis.reached_from_place(state, storage, projections));
                            }
                        });
                    }
                    _ => {}
                }
            }
            BodyLocation::Terminator(block) => {
                let terminator = body_block(self.unit, block).terminator().kind();

                if stops_the_body(terminator) {
                    terminator.for_each_input(|operand| hand_out(operand, &mut handed));
                }
            }
        }

        handed.intersect_with(&self.loans);

        handed
    }

    /// Returns the loans of the raw pointers that a raw write or copy gets.
    fn addressed(&self, state: &LoanState, operation: MirOperationId) -> DenseSet<LoanId> {
        let loans = &self.body.loans;
        let mut addressed = DenseSet::empty(loans.len());

        if let MirOperationKind::Memory(memory) = body_operation(self.unit, operation).kind()
            && self.writes_memory(operation, memory.kind())
        {
            for (index, operand) in memory.operands().iter().enumerate() {
                let is_pointer = self.unit.operand_type(operand).is_some_and(|ty| loans.is_raw_pointer(ty));

                if is_pointer && !memory.kind().takes_value(index) {
                    addressed.union_with(&self.analysis.operand(state, operand));
                }
            }

            addressed.intersect_with(&self.loans);
        }

        addressed
    }

    /// Whether a memory operation of the body may leave something else in memory.
    fn writes_memory(&self, id: MirOperationId, operation: &CheckedMemoryOperationKind) -> bool {
        self.changing.contains(&id)
            && !matches!(
                operation,
                CheckedMemoryOperationKind::Read { .. } | CheckedMemoryOperationKind::VolatileRead { .. }
            )
    }

    fn is_borrow(&self, operand: &MirOperand) -> bool {
        self.unit
            .operand_type(operand)
            .is_some_and(|ty| matches!(self.body.loans.values().type_data(ty), TypeData::Borrow { .. }))
    }

    /// Whether a place lies in a local of the body.
    fn is_local(&self, place: &MirPlace) -> bool {
        place
            .projections()
            .iter()
            .all(|projection| *projection.kind() != MirProjectionKind::Dereference)
            && self
                .unit
                .storage(place.storage())
                .is_some_and(|storage| matches!(storage.kind(), MirStorageKind::Local | MirStorageKind::Temporary))
    }
}

impl ExposedPlaces {
    /// Finds the places, given the operations that may change what lies outside the body or what a raw pointer addresses.
    pub(super) fn find(
        unit: &MirUnit,
        facts: &BodyFacts,
        body: &BodyLoans<'_>,
        changing: &HashSet<MirOperationId>,
    ) -> Self {
        let pointers = Pointers::new(unit, facts, body, changing);

        // A static of the language never changes. Other code can write to a native one.
        let mut places = unit
            .storages_with_ids()
            .filter(|(_, storage)| matches!(storage.kind(), MirStorageKind::NativeStatic(_)))
            .map(|(id, storage)| MirPlace::new(id, [], storage.ty()))
            .collect::<Vec<_>>();

        let statics = places.len();

        let exposed = pointers
            .loans
            .iter()
            .map(|loan| {
                let place = pointed_into(unit, body.loans.loan(loan).place());

                let position = places.iter().position(|known| *known == place).unwrap_or_else(|| {
                    places.push(place);

                    places.len() - 1
                });

                (loan, ExposedId(position))
            })
            .collect::<HashMap<_, _>>();

        let mut found = Self {
            places: places.into(),
            locations: HashMap::new(),
            addressed: HashMap::new(),
        };

        if found.places.is_empty() {
            return found;
        }

        let unreached = DenseSet::empty(found.places.len());
        let mut exposing = HashMap::new();

        if !exposed.is_empty() {
            let places_of = |loans: &DenseSet<LoanId>| {
                let mut places = unreached.clone();

                loans.iter().for_each(|loan| places.insert(exposed[&loan]));

                (!places.is_empty()).then_some(places)
            };

            for block in facts.order() {
                body.held.replay(&pointers.analysis, unit, *block, |location, state| {
                    if let Some(places) = places_of(&pointers.handed_out(state, location)) {
                        exposing.insert(location, places);
                    }

                    if let BodyLocation::Operation(id) = location
                        && let Some(places) = places_of(&pointers.addressed(state, id))
                    {
                        found.addressed.insert(id, places);
                    }
                });
            }
        }

        let mut entry = unreached.clone();

        (0..statics).for_each(|index| entry.insert(ExposedId(index)));

        let exposure = Exposure { entry, unreached, exposing: &exposing };
        let exposed = solve_forward(unit, facts, &exposure);

        for block in facts.order() {
            exposed.replay(&exposure, unit, *block, |location, state| {
                let mut state = state.clone();

                // The code that gets a pointer may already change what it points to.
                if let Some(exposing) = exposing.get(&location) {
                    state.union_with(exposing);
                }

                if !state.is_empty() {
                    found.locations.insert(location, state);
                }
            });
        }

        found
    }

    /// Returns the places that any other code may change at a location.
    pub(super) fn at(&self, location: BodyLocation) -> impl Iterator<Item = &MirPlace> {
        self.locations
            .get(&location)
            .into_iter()
            .flat_map(|exposed| exposed.iter().map(|id| &self.places[id.index()]))
    }

    /// Returns the places that the pointers of a raw write or copy may address.
    pub(super) fn addressed(&self, operation: MirOperationId) -> impl Iterator<Item = &MirPlace> {
        self.addressed
            .get(&operation)
            .into_iter()
            .flat_map(|addressed| addressed.iter().map(|id| &self.places[id.index()]))
    }
}

impl ForwardAnalysis for Exposure<'_> {
    type State = DenseSet<ExposedId>;

    fn unreached(&self) -> Self::State {
        self.unreached.clone()
    }

    fn entry(&self) -> Self::State {
        self.entry.clone()
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, _: &MirOperation) {
        if let Some(exposed) = self.exposing.get(&BodyLocation::Operation(id)) {
            state.union_with(exposed);
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, _: &MirTerminatorKind) {
        if let Some(exposed) = self.exposing.get(&BodyLocation::Terminator(block)) {
            state.union_with(exposed);
        }
    }

    fn apply_edge(&self, _: &mut Self::State, _: MirBlockId, _: &MirSuccessor<'_>) {}

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}

/// Returns everything that a raw pointer to a place may reach: the place itself, or the whole sequence when it is an
/// element, because an offset leads from one element to another.
fn pointed_into(unit: &MirUnit, place: &MirPlace) -> MirPlace {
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

/// Visits what an operation or a terminator gets, also what it passes to other blocks.
fn for_each_input(unit: &MirUnit, location: BodyLocation, mut visit: impl FnMut(&MirOperand)) {
    match location {
        BodyLocation::Operation(id) => body_operation(unit, id).kind().for_each_operand(visit),
        BodyLocation::Terminator(block) => {
            let terminator = body_block(unit, block).terminator().kind();

            terminator.for_each_input(&mut visit);

            terminator.for_each_successor_edge(|successor| successor.arguments().iter().for_each(&mut visit));
        }
    }
}
