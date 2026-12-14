use std::cmp::Reverse;

use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirStorageId, MirUnit};

use super::facts::BodyFacts;
use super::obligations::UnprovenRequirement;

/// Keeps one of the unproven requirements that the cleanup of one value has on several exits of a body: the one whose source
/// starts first. That is the block that ends the value, when control reaches the end of it.
pub(super) fn without_repeated_cleanups(
    unit: &MirUnit,
    facts: &BodyFacts,
    mut requirements: Vec<UnprovenRequirement>,
) -> Vec<UnprovenRequirement> {
    requirements.sort_by_key(|requirement| {
        let range = requirement.source.map(|source| source.syntax().range());

        range.map(|range| (range.start(), Reverse(range.end())))
    });

    let mut kept = Vec::<(UnprovenRequirement, Vec<MirPlace>)>::new();

    for requirement in requirements {
        let places = if requirement.cleanup {
            given_places(unit, facts, &requirement)
        } else {
            Vec::new()
        };

        let repeated = kept.iter_mut().find(|(other, given)| {
            requirement.cleanup
                && other.cleanup
                && other.callable == requirement.callable
                && other.condition == requirement.condition
                && *given == places
        });

        match repeated {
            Some((first, _)) => {
                for end in requirement.evidence_ends {
                    if !first.evidence_ends.contains(&end) {
                        first.evidence_ends.push(end);
                    }
                }
            }
            None => kept.push((requirement, places)),
        }
    }

    kept.into_iter().map(|(requirement, _)| requirement).collect()
}

/// Returns the places that the call of a requirement gets or borrows.
fn given_places(unit: &MirUnit, facts: &BodyFacts, requirement: &UnprovenRequirement) -> Vec<MirPlace> {
    let operation = unit
        .operation(requirement.operation)
        .expect("a requirement's call belongs to its body");

    let MirOperationKind::Call(call) = operation.kind() else {
        return Vec::new();
    };

    let named = |place: &MirPlace| {
        let (storage, inside): (MirStorageId, _) = facts.move_paths().named(place.storage(), place.projections());

        MirPlace::new(storage, inside.iter().cloned(), place.ty())
    };

    let borrowed = |value| {
        unit.operations()
            .iter()
            .find(|operation| operation.result() == Some(value))
            .and_then(|operation| match operation.kind() {
                MirOperationKind::Borrow { place, .. } => Some(named(place)),
                _ => None,
            })
    };

    call.arguments()
        .iter()
        .filter_map(|argument| match argument.value() {
            MirOperand::Value(value) => borrowed(*value),
            MirOperand::Copy(place) | MirOperand::Move(place) => Some(named(place)),
            _ => None,
        })
        .collect()
}
