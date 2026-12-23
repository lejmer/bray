use bray_bound_tree::ConstructionTarget;
use bray_compiler_known::ImplementationHook;
use bray_ir::{
    MirBlockId, MirBlockKind, MirConstruction, MirEdge, MirOperand, MirOperationKind, MirPatternPredicate, MirPlace,
    MirProjectionKind, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};
use bray_symbols::{AvailableCompilerKnownSymbols, SemanticValueStore, TypeId, UnionVariantSymbolId};

use crate::SyntheticLoweringError;

/// Builds the body of `Ordering.reverse` or `Ordering.then`. `then` returns its argument when the receiver is `Equal`.
/// Otherwise both return the receiver, which `reverse` first exchanges when it is `Less` or `Greater`.
#[expect(
    clippy::too_many_arguments,
    reason = "the body joins the semantic stores, its place in the unit, the method and its checked types"
)]
pub(super) fn lower(
    builder: &mut MirUnitBuilder,
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    source: &MirSourceAnchor,
    entry: MirBlockId,
    hook: ImplementationHook,
    parameters: &[MirPlace],
    ordering: TypeId,
) -> Result<(), SyntheticLoweringError> {
    let representation = symbols
        .ordering_representation()
        .expect("a method of `Ordering` has the built-in `Ordering`");

    let receiver = |place: &MirPlace| {
        assert_eq!(
            values.unborrowed_type(place.ty()),
            ordering,
            "a method of `Ordering` borrows its receiver"
        );

        place.project(MirProjectionKind::Dereference, ordering)
    };

    let mut block = entry;

    let receiver = match (hook, parameters) {
        (ImplementationHook::OrderingReverse, [place]) => {
            let receiver = receiver(place);

            for (variant, reversed) in [
                (representation.less_variant(), representation.greater_variant()),
                (representation.greater_variant(), representation.less_variant()),
            ] {
                let [matched, unmatched] = branch(builder, source, block, &receiver, variant)?;

                let value = builder
                    .push_operation(
                        matched,
                        source.clone(),
                        MirOperationKind::Construct(MirConstruction::new(
                            ConstructionTarget::UnionVariant(reversed),
                            [],
                        )),
                        Some(ordering),
                    )
                    .map_err(SyntheticLoweringError::Capacity)?
                    .result()
                    .expect("a union construction has its value");

                ret(builder, source, matched, MirOperand::Value(value));

                block = unmatched;
            }

            receiver
        }
        (ImplementationHook::OrderingThen, [place, next]) => {
            let receiver = receiver(place);

            let [equal, decided] = branch(builder, source, block, &receiver, representation.equal_variant())?;

            ret(builder, source, equal, MirOperand::Copy(next.clone()));

            block = decided;

            receiver
        }
        _ => panic!("{hook:?} with {} inputs isn't a method of `Ordering`", parameters.len()),
    };

    ret(builder, source, block, MirOperand::Copy(receiver));

    Ok(())
}

/// Ends `block` with a branch on whether `subject` is `variant`, and returns the blocks for a match and for no match.
fn branch(
    builder: &mut MirUnitBuilder,
    source: &MirSourceAnchor,
    block: MirBlockId,
    subject: &MirPlace,
    variant: UnionVariantSymbolId,
) -> Result<[MirBlockId; 2], SyntheticLoweringError> {
    let mut push = || {
        builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)
    };

    let [matched, unmatched] = [push()?, push()?];

    builder.set_terminator(
        block,
        source.clone(),
        MirTerminatorKind::PatternBranch {
            subject: MirOperand::Copy(subject.clone()),
            predicate: MirPatternPredicate::ActiveUnionVariant(variant),
            matched: MirEdge::new(matched, []),
            unmatched: MirEdge::new(unmatched, []),
        },
    );

    Ok([matched, unmatched])
}

fn ret(builder: &mut MirUnitBuilder, source: &MirSourceAnchor, block: MirBlockId, value: MirOperand) {
    builder.set_terminator(block, source.clone(), MirTerminatorKind::Return { value: Some(value) });
}
