use std::collections::BTreeSet;

use crate::walk::for_each_operation_storage;
use crate::{
    MirBinaryOperator, MirCall, MirCallTarget, MirOperand, MirOperationId, MirOperationKind, MirStorageKind, MirUnit,
    MirValueId, MirValueOrigin,
};

/// Returns the borrows that nothing but predicate calls read. They end with the call, because a predicate only observes.
pub fn predicate_borrows(unit: &MirUnit) -> BTreeSet<MirOperationId> {
    let predicates = Predicates::new(unit);

    predicates
        .calls
        .iter()
        .flat_map(|(_, call, _)| borrows(unit, call))
        .filter(|(value, _)| !predicates.read.contains(value))
        .map(|(_, borrow)| borrow)
        .collect()
}

/// Returns the predicate calls whose result nothing reads, as a decided check leaves them, with the borrows made for
/// them. A predicate always completes, so such a call does nothing. What reaches a static stays.
pub(super) fn unread_predicates(unit: &MirUnit) -> BTreeSet<MirOperationId> {
    let Predicates { calls, mut read } = Predicates::new(unit);

    let (kept, unread): (Vec<_>, Vec<_>) = calls
        .into_iter()
        .partition(|(id, _, result)| read.contains(result) || reaches_static(unit, *id));

    for (_, call, _) in kept {
        for argument in call.arguments() {
            argument.value().for_each_operand(|operand| read_value(operand, &mut read));
        }
    }

    let mut omitted = BTreeSet::new();

    for (id, call, _) in unread {
        omitted.insert(id);

        omitted.extend(
            borrows(unit, call)
                .filter(|(value, borrow)| !read.contains(value) && !reaches_static(unit, *borrow))
                .map(|(_, borrow)| borrow),
        );
    }

    omitted
}

/// The predicate calls of a body.
struct Predicates<'unit> {
    /// Each call with its operation and its result.
    calls: Vec<(MirOperationId, &'unit MirCall, MirValueId)>,
    /// The values that anything else in the body reads. Empty for a body without predicate calls.
    read: BTreeSet<MirValueId>,
}

impl<'unit> Predicates<'unit> {
    fn new(unit: &'unit MirUnit) -> Self {
        let calls = unit
            .operations_with_ids()
            .filter_map(|(id, operation)| Some((id, predicate_call(operation.kind())?, operation.result()?)))
            .collect::<Vec<_>>();

        let read = if calls.is_empty() {
            BTreeSet::new()
        } else {
            read_values(unit, |_, kind| predicate_call(kind).is_none())
        };

        Self { calls, read }
    }
}

/// Returns the comparisons whose result nothing reads, as a decided check leaves them, with the slice lengths that only
/// they read. None of them does anything else, unless it reaches a static.
pub(super) fn unread_comparisons(unit: &MirUnit) -> BTreeSet<MirOperationId> {
    let mut omitted = BTreeSet::new();

    for has_no_effect in [is_comparison, is_slice_length] {
        let candidates = unit
            .operations_with_ids()
            .filter(|(id, operation)| has_no_effect(operation.kind()) && !reaches_static(unit, *id))
            .filter_map(|(id, operation)| Some((id, operation.result()?)))
            .collect::<Vec<_>>();

        if candidates.is_empty() {
            continue;
        }

        let read = read_values(unit, |id, _| !omitted.contains(&id));

        omitted.extend(
            candidates
                .into_iter()
                .filter(|(_, result)| !read.contains(result))
                .map(|(id, _)| id),
        );
    }

    omitted
}

/// Whether an operation names a static. The first use on a thread creates its instance there, whose cleanup is visible.
fn reaches_static(unit: &MirUnit, id: MirOperationId) -> bool {
    let mut found = false;

    for_each_operation_storage(unit.operation(id).expect("an operation of its body").kind(), |storage| {
        found |= matches!(
            unit.storage(storage).expect("a storage of its body").kind(),
            MirStorageKind::Static(_)
        );
    });

    found
}

const fn is_comparison(operation: &MirOperationKind) -> bool {
    matches!(
        operation,
        MirOperationKind::Binary {
            operator: MirBinaryOperator::Equal
                | MirBinaryOperator::NotEqual
                | MirBinaryOperator::LessThan
                | MirBinaryOperator::LessThanOrEqual
                | MirBinaryOperator::GreaterThan
                | MirBinaryOperator::GreaterThanOrEqual,
            ..
        }
    )
}

const fn is_slice_length(operation: &MirOperationKind) -> bool {
    matches!(operation, MirOperationKind::SliceLength(_))
}

/// Returns the values that the terminators and the chosen operations of a body read.
fn read_values(unit: &MirUnit, counts: impl Fn(MirOperationId, &MirOperationKind) -> bool) -> BTreeSet<MirValueId> {
    let mut read = BTreeSet::new();

    for (id, operation) in unit.operations_with_ids() {
        if counts(id, operation.kind()) {
            operation.kind().for_each_operand(|operand| read_value(operand, &mut read));
        }
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_input(|operand| read_value(operand, &mut read));

        terminator.for_each_successor_edge(|successor| {
            for argument in successor.arguments() {
                argument.for_each_operand(|operand| read_value(operand, &mut read));
            }
        });
    }

    read
}

/// Returns the borrows that a call takes, each with its value.
fn borrows<'unit>(
    unit: &'unit MirUnit,
    call: &'unit MirCall,
) -> impl Iterator<Item = (MirValueId, MirOperationId)> + 'unit {
    call.arguments().iter().filter_map(|argument| {
        let MirOperand::Value(value) = argument.value() else {
            return None;
        };

        let MirValueOrigin::Operation(origin) = unit.value(*value)?.origin() else {
            return None;
        };

        matches!(unit.operation(origin)?.kind(), MirOperationKind::Borrow { .. }).then_some((*value, origin))
    })
}

/// Returns the call of an operation that evaluates a predicate.
fn predicate_call(operation: &MirOperationKind) -> Option<&MirCall> {
    match operation {
        MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_)) => Some(call),
        _ => None,
    }
}

fn read_value(operand: &MirOperand, read: &mut BTreeSet<MirValueId>) {
    if let MirOperand::Value(value) = operand {
        read.insert(*value);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bray_bound_tree::BoundCallResult;
    use bray_mir_construction::MirConstructionCapability;
    use bray_symbols::BorrowKind;

    use crate::test_support::{test_constant_term, test_target, test_type};
    use crate::unit::elaboration::prune::prune_cleanup;
    use crate::{
        MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirEdge, MirOperand, MirOperationKind, MirPlace,
        MirPredicateReference, MirSourceAnchor, MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
        MirUnitKind, enter_directly,
    };

    /// Builds a body that returns where a predicate of its parameter holds, and marks that check.
    fn checked_unit(mark: impl FnOnce(&mut MirUnitBuilder, MirBlockId)) -> (MirUnit, MirBlockId) {
        let bound = bray_testing::test_bound_unit(53);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = test_type();

        let mut builder = MirUnitBuilder::for_bound(
            MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            test_target(),
        );

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Parameter(0), ty)
            .expect("storage fits");

        let [entry, done, last, failed] =
            std::array::from_fn(|_| builder.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits"));

        let place = MirPlace::new(storage, [], ty);
        let borrow = MirOperationKind::Borrow { kind: BorrowKind::Shared, place };

        let mut push = |kind| {
            let operation = builder
                .push_operation(entry, source.clone(), kind, Some(ty))
                .expect("operation fits");

            MirOperand::Value(operation.result().expect("the operation has a result"))
        };

        let observed = push(borrow);
        let predicate = MirPredicateReference::condition(test_constant_term(), [ty]);

        let call = MirCall::protocol(
            MirCallTarget::Predicate(predicate),
            BoundCallResult::Immediate(ty),
            [observed],
            [],
        );

        let condition = push(MirOperationKind::Call(Box::new(call)));

        let check = MirTerminatorKind::Branch {
            condition,
            then_edge: MirEdge::new(done, []),
            else_edge: MirEdge::new(failed, []),
        };

        builder.set_terminator(entry, source.clone(), check);
        mark(&mut builder, entry);

        builder.set_terminator(done, source.clone(), MirTerminatorKind::Goto(MirEdge::new(last, [])));
        builder.set_terminator(last, source.clone(), MirTerminatorKind::Return { value: None });

        builder.set_terminator(failed, source, MirTerminatorKind::Unreachable);

        (builder.finish(entry), entry)
    }

    #[test]
    fn a_proven_check_goes_with_its_borrow_and_its_failure_code() {
        for proven in [true, false] {
            let (unit, entry) = checked_unit(MirUnitBuilder::mark_asserted_check);

            assert_eq!(unit.asserted_checks(), [entry]);

            let results = proven.then_some((entry, true)).into_iter().collect::<BTreeMap<_, _>>();
            let capability = MirConstructionCapability::obtain();
            let decided = unit.with_decided_checks(capability, &results);

            assert!(decided.asserted_checks().is_empty());

            let pruned = prune_cleanup(MirConstructionCapability::obtain(), decided, None).expect("the body fits");
            let sizes = (pruned.operations().len(), pruned.blocks().len());

            assert_eq!(
                sizes,
                if proven {
                    (0, 1)
                } else {
                    (2, 3)
                }
            );
        }
    }

    #[test]
    fn only_a_call_through_a_trait_enters_with_the_entry_checks() {
        let (unit, entry) = checked_unit(MirUnitBuilder::mark_entry_check);

        assert_eq!(unit.entry_checks(), [entry]);

        // Nothing decides an entry check, so it stays for the calls that need it.
        let decided = unit.with_decided_checks(MirConstructionCapability::obtain(), &BTreeMap::new());

        assert_eq!(decided.entry_checks(), [entry]);

        // Joining other blocks keeps the mark.
        let pruned = prune_cleanup(MirConstructionCapability::obtain(), decided, None).expect("the body fits");

        assert_eq!((pruned.blocks().len(), pruned.entry_checks()), (3, &[entry][..]));

        let direct = enter_directly(MirConstructionCapability::obtain(), pruned).expect("the body fits");

        assert_eq!(
            (direct.operations().len(), direct.blocks().len(), direct.entry_checks()),
            (0, 1, &[][..])
        );
    }
}
