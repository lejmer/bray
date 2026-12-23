use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirStorageId,
    MirTerminatorKind, MirValueId,
};
use bray_symbols::BorrowKind;

use super::analysis::TermAnalysis;
use super::reach::{changes, stops_the_body};
use super::renaming::Route;
use super::solved::{BodyTerms, TermsAt};
use crate::ExecutionCondition;
use crate::execution_guarantees::parts::with_step;
use crate::flow::dataflow::{BodyLocation, body_operation};
use crate::flow::dense::DenseIndex;
use crate::flow::liveness::LivenessState;
use crate::flow::loans::{Holder, LoanAnalysis, LoanId, LoanOrigin, is_behind_reference};

/// A borrow that goes through a reference, and what holds it.
enum Through {
    Loan(LoanId),
    /// A borrow that lowering makes to reach a place, with the value and the storage that hold it.
    Lowered(Vec<Holder>),
}

/// A place that a location writes to.
#[derive(Clone, Debug)]
pub(in crate::flow) struct WrittenPlace {
    pub(in crate::flow) storage: MirStorageId,
    pub(in crate::flow) projections: Box<[MirProjection]>,
    /// What the write leaves there, when the body knows it.
    pub(in crate::flow) stored: Option<ExecutionCondition>,
    pub(super) route: Route,
}

impl WrittenPlace {
    /// Returns the place that a number of projections lead to on the way to this one.
    fn before(&self, terms: &TermsAt<'_>, projections: usize) -> MirPlace {
        let ty = match self.projections[..projections].last() {
            Some(projection) => projection.result_type(),
            None => terms
                .analysis
                .unit
                .storage(self.storage)
                .expect("a written storage belongs to its body")
                .ty(),
        };

        MirPlace::new(self.storage, self.projections[..projections].iter().cloned(), ty)
    }
}

impl BodyTerms<'_> {
    /// Returns the places that others can write to once the body completes at a location with a result, because the
    /// result or something outside the body holds a mutable borrow that the body made of them.
    pub(in crate::flow) fn lent_places(
        &self,
        location: BodyLocation,
        result: Option<&MirOperand>,
    ) -> Vec<WrittenPlace> {
        let TermAnalysis { unit, facts, body, .. } = self.analysis;

        let loans = &body.loans;
        let analysis = LoanAnalysis::new(unit, facts, loans);
        let mut lent = Vec::new();

        body.held.replay(&analysis, unit, facts.block(location), |at, state| {
            if at != location {
                return;
            }

            let mut held = state.stored_outside().clone();

            if let Some(result) = result {
                held.union_with(&analysis.operand(state, result));
            }

            lent.extend(held.iter().filter_map(|loan| self.lent_place(loan)));
        });

        lent
    }

    /// Returns the places that the body can still write to through a mutable borrow after an operation, although the
    /// reference on the way to them has another value then. `live` says what the body may still read from there.
    pub(in crate::flow) fn left_places(
        &self,
        id: MirOperationId,
        live: impl FnOnce() -> LivenessState,
    ) -> Vec<WrittenPlace> {
        let TermAnalysis { unit, facts, body, .. } = self.analysis;

        let loans = &body.loans;
        let mut left = Vec::new();

        body_operation(unit, id)
            .kind()
            .for_each_place_effect(|storage, projections, effect| {
                if effect == MirPlaceEffect::Assign && projections.is_empty() {
                    let borrowed = loans.borrowing(storage).iter().copied();

                    left.extend(borrowed.filter(|loan| loans.loan(*loan).is_behind_reference()));
                }
            });

        if left.is_empty() {
            return Vec::new();
        }

        let live = live();
        let location = BodyLocation::Operation(id);
        let analysis = LoanAnalysis::new(unit, facts, loans);

        body.held.replay(&analysis, unit, facts.block(location), |at, state| {
            if at == location {
                left.retain(|loan| state.holders(loans, *loan).iter().any(|holder| live.is_live(holder)));
            }
        });

        left.into_iter().filter_map(|loan| self.lent_place(loan)).collect()
    }

    /// Returns the place that whoever holds a mutable borrow of the body can write to.
    fn lent_place(&self, loan: LoanId) -> Option<WrittenPlace> {
        let TermAnalysis { facts, body, .. } = self.analysis;

        let loan = body.loans.loan(loan);

        if !loan.is_made_by_body() || loan.kind() != BorrowKind::Mutable {
            return None;
        }

        let (storage, projections) = facts.move_paths().named(loan.place().storage(), loan.place().projections());

        Some(WrittenPlace {
            storage,
            projections: projections.into(),
            stored: None,
            route: Route::Borrowed,
        })
    }

    /// Returns the storages whose references the body may still use from each location of a block on, given what each
    /// location may still read: the storages that it reads, and those that a borrow which is still read goes through.
    /// A borrow that lowering makes to reach a place has no loan, so its result and the storage that it goes to hold
    /// it.
    pub(in crate::flow) fn references_in_use(
        &self,
        block: MirBlockId,
        live: &HashMap<BodyLocation, LivenessState>,
    ) -> HashMap<BodyLocation, HashSet<MirStorageId>> {
        let TermAnalysis { unit, facts, body, .. } = self.analysis;

        let loans = &body.loans;
        let analysis = LoanAnalysis::new(unit, facts, loans);
        let paths = facts.move_paths();
        let mut in_use = HashMap::new();

        let mut stored = HashMap::<MirValueId, Vec<Holder>>::new();

        for operation in unit.operations() {
            if let MirOperationKind::Store { destination, value: MirOperand::Value(value), .. } = operation.kind()
                && destination.projections().is_empty()
            {
                stored.entry(*value).or_default().push(Holder::Storage(destination.storage()));
            }
        }

        // The borrows that go through a reference in each storage. A call can make one too, of what its input leads to.
        let mut through = HashMap::<MirStorageId, Vec<Through>>::new();

        for loan in (0..loans.len()).map(LoanId::from_index) {
            let borrow = loans.loan(loan);

            let (named, projections) = paths.named(borrow.place().storage(), borrow.place().projections());

            // An input keeps what is known about the place that it lends, also when the body has moved it.
            let is_lent = matches!(borrow.origin(), LoanOrigin::Lent(_));

            if is_lent || borrow.is_made_by_body() && is_behind_reference(&projections) {
                through.entry(named).or_default().push(Through::Loan(loan));
            }
        }

        for operation in unit.operations() {
            let (MirOperationKind::Borrow { place, .. }, Some(result)) = (operation.kind(), operation.result()) else {
                continue;
            };

            let (named, projections) = paths.named(place.storage(), place.projections());

            if !is_behind_reference(&projections) || loans.created_by(result).is_some() {
                continue;
            }

            let mut holders = vec![Holder::Value(result)];

            holders.extend(stored.get(&result).into_iter().flatten().copied());
            through.entry(named).or_default().push(Through::Lowered(holders));
        }

        body.held.replay(&analysis, unit, block, |location, state| {
            let live = &live[&location];

            let mut used = unit
                .storages_with_ids()
                .map(|(id, _)| id)
                .filter(|id| live.is_storage_live(*id))
                .collect::<HashSet<_>>();

            // A borrow in a reference that is in use is in use too, so each new one can lead to more.
            loop {
                let is_used = |holder: &Holder| {
                    live.is_live(holder) || matches!(holder, Holder::Storage(storage) if used.contains(storage))
                };

                let more = through
                    .iter()
                    .filter(|(id, _)| !used.contains(id))
                    .filter(|(_, through)| {
                        through.iter().any(|borrow| match borrow {
                            Through::Loan(loan) => state.holders(loans, *loan).iter().any(is_used),
                            Through::Lowered(holders) => holders.iter().any(is_used),
                        })
                    })
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>();

                if more.is_empty() {
                    break;
                }

                used.extend(more);
            }

            in_use.insert(location, used);
        });

        in_use
    }
}

impl TermsAt<'_> {
    /// Returns what a storage holds. A borrow in it stands for itself.
    pub(in crate::flow) fn held_in(&self, storage: MirStorageId) -> &ExecutionCondition {
        let root = self.analysis.facts.move_paths().root(storage);

        self.state.storages[root.index()]
            .as_ref()
            .unwrap_or_else(|| panic!("read of {storage:?} happens where the body reaches"))
    }

    /// Returns the places that a location writes to, without those that it only moves a value out of or ends, and
    /// without those that a raw pointer addresses, which terms don't name.
    pub(in crate::flow) fn written_places(&self, location: BodyLocation) -> Vec<WrittenPlace> {
        let analysis = self.analysis;
        let paths = analysis.facts.move_paths();
        let mut written = Vec::new();

        let mut add = |storage, projections: &[MirProjection], stored, route| {
            let (storage, projections) = paths.named(storage, projections);

            if analysis.behind_raw_pointer(&projections) {
                return;
            }

            written.push(WrittenPlace {
                storage,
                projections: projections.into(),
                stored,
                route,
            });
        };

        let contents = |term| analysis.contents(term);

        let others_write = match location {
            BodyLocation::Operation(id) => {
                let operation = analysis.unit.operation(id).expect("a location lies in its body").kind();

                operation.for_each_place_effect(|storage, projections, effect| {
                    let stored = match operation {
                        MirOperationKind::Store { value, .. } => contents(analysis.operand(self.state, value)),
                        _ => None,
                    };

                    if writes(effect) {
                        add(storage, projections, stored, Route::Direct);
                    }
                });

                match analysis.raw_write(self.state, operation) {
                    Some((place, stored)) => {
                        add(place.storage(), place.projections(), contents(stored), Route::Direct);
                    }
                    None => {
                        for place in analysis.reach().addressed(id) {
                            add(place.storage(), place.projections(), None, Route::Borrowed);
                        }
                    }
                }

                analysis.reach().changes_exposed(id)
            }
            BodyLocation::Terminator(block) => {
                let terminator: &MirTerminatorKind = analysis
                    .unit
                    .block(block)
                    .expect("a location lies in its body")
                    .terminator()
                    .kind();

                terminator.for_each_place_effect(|storage, projections, effect| {
                    if writes(effect) {
                        add(storage, projections, None, Route::Direct);
                    }
                });

                stops_the_body(terminator)
            }
        };

        for written in analysis.reach().written(location) {
            if !written.is_settled {
                let place = written.place(&analysis.body.loans);

                add(place.storage(), place.projections(), None, written.route);
            }
        }

        if others_write {
            for place in analysis.reach().exposed(location) {
                add(place.storage(), place.projections(), None, Route::Borrowed);
            }
        }

        written
    }

    /// Returns how many of the projections of a written place terms follow. The rest of the way changes something that
    /// only the whole before it names.
    pub(in crate::flow) fn followed(&self, written: &WrittenPlace) -> usize {
        self.analysis
            .followed(self.state, written.storage, &written.projections, written.route)
    }

    /// Returns what a value holds after a write to a part of it, where `before` is the number of projections that lead
    /// to the value.
    pub(in crate::flow) fn with_written(&self, written: &WrittenPlace, before: usize) -> ExecutionCondition {
        let projections = &written.projections[before..];

        let (steps, covered) = self.analysis.steps(self.state, projections, written.route.outdated());

        let stored = written
            .stored
            .clone()
            .filter(|_| covered == projections.len())
            .unwrap_or_else(ExecutionCondition::unknown);

        with_step(&self.place(&written.before(self, before)), &steps, stored)
    }
}

/// Whether an effect leaves another value in a place.
fn writes(effect: MirPlaceEffect) -> bool {
    changes(effect) && !matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End)
}
