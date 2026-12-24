use bray_bound_tree::PatternOperation;
use bray_ir::{MirAggregateKind, MirOperand, MirOperationKind, MirPlace, MirTerminatorKind, MirUnit};
use bray_symbols::{PredicateDomain, PredicateSemanticSummary};

use super::callees::KnownCallees;
use super::known::ContractCall;

/// Whether a body must prove something before one of its calls.
pub fn calls_with_requirements(unit: &MirUnit, compile_time: bool) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .invocation()
            .predicate_requirements()
            .iter()
            .any(|requirement| needs_proof(requirement, compile_time))
    })
}

/// Whether what values contain never proves a condition. It takes trusted evidence, or knowing which storage places name.
pub(super) const fn takes_evidence(domain: PredicateDomain) -> bool {
    matches!(domain, PredicateDomain::Storage | PredicateDomain::Trusted)
}

/// Whether a body needs evidence for a trusted condition or for one about storage before one of its calls.
pub fn calls_with_evident_requirements(unit: &MirUnit) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .invocation()
            .predicate_requirements()
            .iter()
            .any(|requirement| takes_evidence(requirement.domain()))
    })
}

/// Whether a body copies a value, by naming its place or by repeating it into an array, or moves a part of a value.
pub fn transfers_values(unit: &MirUnit) -> bool {
    let hands_on = unit.blocks().iter().any(|block| {
        handed_on(block.terminator().kind()).any(|operand| match operand {
            MirOperand::Copy(_) => true,
            _ => moved_part(operand).is_some(),
        })
    });

    hands_on
        || unit.operations().iter().any(|operation| {
            let mut transfers = matches!(operation.kind(), MirOperationKind::Aggregate(aggregate)
            if aggregate.kind() == MirAggregateKind::RepeatedArray);

            operation
                .kind()
                .for_each_operand(|operand| transfers |= matches!(operand, MirOperand::Copy(_)));

            transfers || moves_a_part(operation.kind())
        })
}

/// Returns the values that a terminator hands on: the one that the body returns, and the results of inner blocks.
pub(super) fn handed_on(kind: &MirTerminatorKind) -> impl Iterator<Item = &MirOperand> {
    let returned = match kind {
        MirTerminatorKind::Return { value } => value.as_ref(),
        _ => None,
    };

    let mut results = Vec::new();

    kind.for_each_successor_edge(|successor| results.extend(successor.arguments()));

    returned.into_iter().chain(results)
}

/// Returns the place of the part of a value that an operand moves out of the value.
pub(super) fn moved_part(operand: &MirOperand) -> Option<&MirPlace> {
    match operand {
        MirOperand::Move(place) if !place.projections().is_empty() => Some(place),
        _ => None,
    }
}

/// Whether an operation moves a part out of a value, by naming its place, by taking it apart with a pattern or by
/// reading it out through a raw pointer.
pub(super) fn moves_a_part(kind: &MirOperationKind) -> bool {
    let mut moves = match kind {
        MirOperationKind::PatternProjection { operation: PatternOperation::Consume, .. } => true,
        MirOperationKind::Memory(memory) => memory.kind().moving_read_type().is_some(),
        _ => false,
    };

    kind.for_each_operand(|operand| {
        moves |= moved_part(operand).is_some();
    });

    moves
}

/// Whether a body works with raw memory or with pointers to it itself.
pub fn uses_raw_memory(unit: &MirUnit) -> bool {
    unit.operations()
        .iter()
        .any(|operation| matches!(operation.kind(), MirOperationKind::Memory(_)))
}

/// Whether a body calls a callable that promises a trusted condition.
pub fn calls_with_trusted_guarantees(unit: &MirUnit) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .body()
            .predicate_guarantees()
            .iter()
            .any(|guarantee| guarantee.domain() == PredicateDomain::Trusted)
    })
}

/// Whether a body gets values that trusted evidence can stand for: from calls that promise it, or from default values.
pub fn gets_trusted_evidence(unit: &MirUnit, callees: &KnownCallees) -> bool {
    calls_with_trusted_guarantees(unit) || callees.all_facts().any(|facts| !facts.evidence().is_empty())
}

/// Whether the body of a caller must prove what a callee requires.
pub(super) fn needs_proof(requirement: &PredicateSemanticSummary, compile_time: bool) -> bool {
    match requirement.domain() {
        PredicateDomain::Value => compile_time || requirement.assertion().is_none(),
        PredicateDomain::Execution => true,
        PredicateDomain::Storage | PredicateDomain::Trusted => false,
    }
}
