use std::collections::{BTreeSet, HashMap};

use bray_ir::{MirOperand, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit};

use super::solved::BodyTerms;
use crate::ExecutionCondition;
use crate::body::dataflow::BodyLocation;
use crate::body::facts::BodyFacts;

impl BodyTerms<'_> {
    /// Returns what each index of a sequence contains, without those that contain something else at another place of the
    /// body.
    pub(super) fn indices(&self) -> HashMap<MirOperand, ExecutionCondition> {
        let facts = self.analysis.facts;
        let used = indices_by_location(self.analysis.unit, facts);
        let blocks = used.keys().map(|location| facts.block(*location)).collect::<BTreeSet<_>>();

        let mut indices = HashMap::<MirOperand, ExecutionCondition>::new();

        for block in blocks {
            self.visit_block(block, |location, terms| {
                for index in used.get(&location).into_iter().flatten() {
                    let contained = terms.operand(index);

                    let known = indices.entry(index.clone()).or_insert_with(|| contained.clone());

                    if *known != contained {
                        *known = ExecutionCondition::unknown();
                    }
                }
            });
        }

        indices
    }
}

/// Returns the indices that lead to the places which each location of a body reads or writes.
pub(in crate::body) fn indices_by_location(
    unit: &MirUnit,
    facts: &BodyFacts,
) -> HashMap<BodyLocation, Vec<MirOperand>> {
    let mut found = HashMap::<BodyLocation, Vec<MirOperand>>::new();

    let mut add = |location, projections: &[MirProjection]| {
        for projection in projections {
            if let MirProjectionKind::Index(index) = projection.kind() {
                found.entry(location).or_default().push(index.clone());
            }
        }
    };

    for block in facts.order() {
        let data = unit.block(*block).expect("a reachable block belongs to its body");

        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block has the operations of its body");

            operation
                .kind()
                .for_each_place_effect(|_, projections, _| add(BodyLocation::Operation(*id), projections));
        }

        let mut leave = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
            add(BodyLocation::Terminator(*block), projections);
        };

        let terminator = data.terminator().kind();

        terminator.for_each_place_effect(&mut leave);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut leave));
    }

    found
}
