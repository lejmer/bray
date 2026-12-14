use std::collections::BTreeMap;

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_symbols::BorrowKind;

use crate::{
    MirBlockId, MirBlockKind, MirCleanupCollection, MirCleanupPhase, MirEdge, MirMemoryOperation, MirOperand,
    MirOperationId, MirOperationKind, MirPlace, MirProjectionKind, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};

use super::super::{MirCapacityError, MirReverseLoop};
use super::apply::{BlockPoint, Elaboration};
use super::flags::{FlagMatch, FlagStore, match_flag};
use super::plan::{MirElementEnds, MirEndAction, MirExitCleanup, MirMatchedEnds, MirValueEnd};

/// What the ends of one owner at an exit share.
#[derive(Clone, Copy)]
struct EndContext<'exit> {
    phase: MirCleanupPhase,
    collection: &'exit Option<Box<MirCleanupCollection>>,
    kind: MirBlockKind,
    source: &'exit MirSourceAnchor,
}

/// A value whose place in the body is built at its exit: an element in a loop, or the target of an owned indirection.
/// The places of the ends inside it start there.
struct EndBase {
    /// The place that reaches the value.
    place: MirPlace,
    /// The place that drop flags know the value by.
    named: MirPlace,
}

impl EndBase {
    /// Returns `place`, which starts at the value, as it continues from `base`.
    fn continue_from(base: &MirPlace, place: &MirPlace) -> MirPlace {
        MirPlace::new(
            base.storage(),
            base.projections().iter().chain(place.projections()).cloned(),
            place.ty(),
        )
    }
}

impl Elaboration<'_> {
    /// Returns the stores that clear the flags of a place that ends and of the places inside it.
    fn clears(&self, source: &MirSourceAnchor, place: &MirPlace) -> Vec<FlagStore> {
        self.plan
            .flags()
            .iter()
            .zip(self.flags)
            .filter_map(|(flag, storage)| {
                match match_flag(flag, *storage, self.scalars.flag, (place.storage(), place.projections())) {
                    Some(FlagMatch::Covers { entries, below }) => Some(FlagStore {
                        source: source.clone(),
                        entries,
                        below,
                        set: false,
                        initialize: false,
                    }),
                    Some(FlagMatch::Inside { .. }) | None => None,
                }
            })
            .collect()
    }

    /// Returns the flag entry that decides the end of `place`: the flag of the place itself, or of a place around it.
    fn entry(&self, flag: usize, place: &MirPlace) -> MirPlace {
        let steps = self.plan.flags()[flag].steps().len();

        match match_flag(
            &self.plan.flags()[flag],
            self.flags[flag],
            self.scalars.flag,
            (place.storage(), place.projections()),
        ) {
            Some(FlagMatch::Covers { entries, below }) if below.is_empty() && place.projections().len() == steps => {
                entries
            }
            Some(FlagMatch::Inside { entry }) => entry,
            _ => panic!("drop flag {flag} decides the end of {place:?}, so it follows that place or a place around it"),
        }
    }

    /// Replaces an exit's candidates with its value ends, each the last effect of its own block. Returns for each
    /// candidate the point where its owner and those of the candidates before it are done.
    pub(super) fn exit(
        &self,
        builder: &mut MirUnitBuilder,
        exit: &MirExitCleanup,
    ) -> Result<Vec<(MirOperationId, BlockPoint)>, MirCapacityError> {
        let unit = self.unit;
        let candidates = exit.candidates();

        let (block, data) = unit
            .blocks_with_ids()
            .find(|(_, data)| data.operations().contains(&candidates[0]))
            .unwrap_or_else(|| panic!("cleanup candidate {:?} belongs to a block of {:?}", candidates[0], unit.key()));

        assert!(
            data.operations().ends_with(candidates),
            "the cleanup candidates {candidates:?} of {:?} end the effects of {block:?}",
            unit.key()
        );

        let mut shared = None;
        let mut owners = BTreeMap::new();
        let mut ended = Vec::new();

        for candidate in candidates {
            let operation = unit.operation(*candidate).expect("a candidate belongs to its body");

            let MirOperationKind::Cleanup { phase, place, collection } = operation.kind() else {
                panic!("cleanup candidate {candidate:?} of {:?} is a cleanup", unit.key());
            };

            assert!(
                shared.is_none_or(|shared| shared == (phase, collection)),
                "the candidates of one exit share their phase and collection"
            );

            shared = Some((phase, collection));

            assert!(
                owners.insert(place.storage(), (place, operation.source())).is_none(),
                "the candidates of one exit end different storages"
            );

            ended.push((*candidate, place.storage()));
            builder.remove_operation(*candidate);
        }

        let (phase, collection) = shared.expect("an exit has a candidate");

        let mut operations = builder.block_operations(block).to_vec();

        assert!(
            operations.ends_with(candidates),
            "the flag stores of {block:?} come before its candidates"
        );

        operations.truncate(operations.len() - candidates.len());
        builder.set_block_operations(block, operations);

        let terminator = builder.take_terminator(block);

        assert!(
            !reads_values(terminator.kind()),
            "the exit in {block:?} of {:?} continues in a new block, so its terminator reads no SSA value",
            unit.key()
        );

        let kind = builder.block_kind(block);
        let start = (block, builder.operation_count(block));
        let mut current = block;
        let mut done = BTreeMap::new();

        for (step, end) in exit.ends().iter().enumerate() {
            let owner = end.place().storage();

            let (_, source) = owners
                .get(&owner)
                .unwrap_or_else(|| panic!("value end {end:?} belongs to an owner of its exit"));

            let context = EndContext { phase: *phase, collection, kind, source };

            current = self.end(builder, current, context, None, end)?;
            done.insert(owner, (step + 1, (current, builder.operation_count(current))));
        }

        let mut latest = (0, start);

        let ended = ended
            .into_iter()
            .map(|(candidate, owner)| {
                latest = done.get(&owner).map_or(latest, |done| latest.max(*done));

                (candidate, latest.1)
            })
            .collect();

        if *phase == MirCleanupPhase::LifecycleResolution {
            for (storage, (place, source)) in owners {
                let mut ends = exit.ends().iter().filter(|end| end.place().storage() == storage).peekable();

                // An owner that ends whole clears its flags itself. The ends of an owner's parts leave the flags of the
                // rest of the value, of parts whose pattern didn't match and of elements that didn't end.
                if ends.peek().is_none() || ends.any(|end| end.place() == place && !end.action().ends_parts()) {
                    continue;
                }

                for store in self.clears(source, &self.named(place)) {
                    store.push(builder, current, self.scalars.flag)?;
                }
            }
        }

        builder.set_terminator(current, terminator.source().clone(), terminator.kind);

        Ok(ended)
    }

    /// Adds one value end at the end of `current` and returns the block that follows it. The end's place starts at `base`,
    /// if there is one.
    fn end(
        &self,
        builder: &mut MirUnitBuilder,
        current: MirBlockId,
        context: EndContext<'_>,
        base: Option<&EndBase>,
        end: &MirValueEnd,
    ) -> Result<MirBlockId, MirCapacityError> {
        let (place, named) = match base {
            Some(base) => (
                EndBase::continue_from(&base.place, end.place()),
                EndBase::continue_from(&base.named, end.place()),
            ),
            None => (end.place().clone(), self.named(end.place())),
        };

        let next = builder.push_block(context.source.clone(), context.kind)?;

        let action = match end.flag() {
            Some(flag) => {
                let action = builder.push_block(context.source.clone(), context.kind)?;

                builder.set_terminator(
                    current,
                    context.source.clone(),
                    MirTerminatorKind::Branch {
                        condition: MirOperand::Copy(self.entry(flag, &named)),
                        then_edge: MirEdge::new(action, []),
                        else_edge: MirEdge::new(next, []),
                    },
                );

                action
            }
            None => current,
        };

        let EndContext { phase, collection, source, .. } = context;
        let lifecycle = phase == MirCleanupPhase::LifecycleResolution;

        let after = match end.action() {
            MirEndAction::Elements(elements) => self.elements(builder, action, context, (&place, &named), elements)?,
            MirEndAction::OwnedTarget(ends) => self.owned_target(builder, action, context, (&place, &named), ends)?,
            MirEndAction::Matched(matched) => self.matched(builder, action, context, base, &place, matched)?,
            single => {
                assert!(
                    lifecycle || *single == MirEndAction::Cleanup,
                    "only a lifecycle resolution can skip a finalizer step or release storage alone"
                );

                let action = match self.end_calls {
                    Some(end_calls) if lifecycle && *single != MirEndAction::ReleaseStorage => {
                        end_calls(builder, action, source, &place, *single == MirEndAction::Cleanup)?
                    }
                    _ => action,
                };

                let collection = collection.clone();

                let operation = match single {
                    MirEndAction::Cleanup => MirOperationKind::Cleanup { phase, place: place.clone(), collection },
                    MirEndAction::Destroy => {
                        MirOperationKind::Destroy { collection, place: place.clone(), abandoned: None }
                    }
                    MirEndAction::ReleaseStorage => {
                        MirOperationKind::ReleaseOwnedStorage { place: place.clone(), collection }
                    }
                    MirEndAction::Elements(_) | MirEndAction::Matched(_) | MirEndAction::OwnedTarget(_) => {
                        unreachable!("a value that ends by its parts has no end of its own")
                    }
                };

                // A lifecycle resolution ends the value, so the flags of its place and the places inside it clear first.
                // Task cancellation only reaches into the value, which its lifecycle resolution ends later.
                if lifecycle {
                    for store in self.clears(source, &named) {
                        store.push(builder, action, self.scalars.flag)?;
                    }
                }

                builder.push_operation(action, source.clone(), operation, None)?;

                action
            }
        };

        builder.set_terminator(after, source.clone(), MirTerminatorKind::Goto(MirEdge::new(next, [])));

        Ok(next)
    }

    /// Runs the ends of each element of `array`, from the last element to the first, and returns the block after the
    /// loop.
    fn elements(
        &self,
        builder: &mut MirUnitBuilder,
        start: MirBlockId,
        context: EndContext<'_>,
        (array, named): (&MirPlace, &MirPlace),
        elements: &MirElementEnds,
    ) -> Result<MirBlockId, MirCapacityError> {
        let source = context.source;
        let length_type = builder.operand_type(&self.scalars.zero);

        let borrowed = builder.push_operation(
            start,
            source.clone(),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place: array.clone() },
            Some(elements.borrow()),
        )?;

        let length = builder.push_operation(
            start,
            source.clone(),
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::SequenceLength,
                [MirOperand::Value(
                    borrowed.result().expect("a borrow publishes its value"),
                )],
                [elements.borrow()],
                Some(length_type),
            ))),
            Some(length_type),
        )?;

        let length = MirOperand::Value(length.result().expect("a sequence length publishes its value"));

        let elements_loop = MirReverseLoop::new(
            builder,
            start,
            source,
            length,
            self.scalars.flag,
            [self.scalars.zero.clone(), self.scalars.one.clone()],
            None,
        )?;

        let index = MirProjectionKind::Index(MirOperand::Copy(elements_loop.counter.clone()));

        let element = EndBase {
            place: array.project(index.clone(), elements.element()),
            named: named.project(index, elements.element()),
        };

        let mut current = elements_loop.body;

        for end in elements.ends() {
            current = self.end(builder, current, context, Some(&element), end)?;
        }

        elements_loop.close(builder, current, source, None);

        Ok(elements_loop.continuation)
    }

    /// Runs the ends of what is left of the target that `owner` owns, and returns the block after them.
    fn owned_target(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        context: EndContext<'_>,
        (owner, named): (&MirPlace, &MirPlace),
        ends: &[MirValueEnd],
    ) -> Result<MirBlockId, MirCapacityError> {
        let place = (self.reach_target)(builder, block, context.source, owner)?;

        let target = EndBase {
            named: named.project(MirProjectionKind::OwnedTarget, place.ty()),
            place,
        };

        let mut current = block;

        for end in ends {
            current = self.end(builder, current, context, Some(&target), end)?;
        }

        Ok(current)
    }

    /// Runs the ends of the parts that `value` holds only where it matches a pattern, and returns the block after them.
    fn matched(
        &self,
        builder: &mut MirUnitBuilder,
        start: MirBlockId,
        context: EndContext<'_>,
        base: Option<&EndBase>,
        value: &MirPlace,
        matched: &MirMatchedEnds,
    ) -> Result<MirBlockId, MirCapacityError> {
        let inside = builder.push_block(context.source.clone(), context.kind)?;
        let after = builder.push_block(context.source.clone(), context.kind)?;

        builder.set_terminator(
            start,
            context.source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(value.clone()),
                predicate: matched.predicate(),
                matched: MirEdge::new(inside, []),
                unmatched: MirEdge::new(after, []),
            },
        );

        let mut current = inside;

        for end in matched.ends() {
            current = self.end(builder, current, context, base, end)?;
        }

        builder.set_terminator(
            current,
            context.source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(after, [])),
        );

        Ok(after)
    }
}

fn reads_values(terminator: &MirTerminatorKind) -> bool {
    let mut reads = false;

    let mut check = |operand: &MirOperand| {
        operand.for_each_operand(|operand| reads |= matches!(operand, MirOperand::Value(_)));
    };

    terminator.for_each_input(&mut check);
    terminator.for_each_successor_edge(|successor| successor.arguments().iter().for_each(&mut check));

    reads
}
