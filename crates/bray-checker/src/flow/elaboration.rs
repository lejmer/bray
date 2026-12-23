use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirCleanupExit, MirCleanupPhase, MirCleanupPlan, MirDropFlag, MirDropFlagStep, MirElementEnds, MirEndAction,
    MirExitCleanup, MirMatchedEnds, MirOperationId, MirOperationKind, MirPatternPredicate, MirPlace, MirProjection,
    MirProjectionKind, MirStorageId, MirUnit, MirValueEnd, MirValueId,
};
use bray_symbols::{PredicateDefinitionSymbolId, SemanticValueStoreError, TypeId, UnionVariantSymbolId};

use super::accesses::BodyOwnership;
use super::cleanup::{CleanupReceiver, PathCleanup, ValueEnd, cleanup_order, is_destructor_receiver, mutual_borrows};
use super::dataflow::BodyLocation;
use super::domains::Settled;
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, initialized_before};
use super::loans::{BodyLoans, LoanAnalysis};
use super::obligations::{FinalizerPromise, Obligations};
use super::paths::{MovePathId, PathStep};

/// What cleanup elaboration needs to know about the types whose values end.
pub struct CleanupTypes<'body> {
    /// What a type's finalizer promises. `None` means that the type has no finalizer, or one that always has to run.
    pub finalizer: &'body dyn Fn(TypeId) -> Option<FinalizerPromise>,
    /// The parts of a value of a type that end by themselves when the value ends by its parts, in declaration order.
    pub parts: &'body dyn Fn(TypeId) -> Vec<MirProjection>,
    /// Whether the end of a value of a type may do anything.
    pub needs_cleanup: &'body dyn Fn(TypeId) -> bool,
    /// The paths to the parts of a value of a type that can't end on a successful exit, because their end can return an
    /// error that no code receives or, in a synchronous body, has to wait. An empty path stands for the value itself.
    /// With `false`, only the parts count, because the value's own finalizer step is complete.
    pub unfinished_parts: &'body dyn Fn(TypeId, bool) -> Vec<Vec<MirProjection>>,
    /// Whether the end of such a value or part can have to wait although the body can't.
    pub waits: &'body dyn Fn(TypeId) -> bool,
    /// The results of the operations that create an inactive future whose captured values end without waiting. Such a
    /// future can end in a synchronous body, although another one can't.
    pub waitless_futures: &'body [MirValueId],
    /// The error variant of a `Result` type.
    pub error_variant: &'body dyn Fn(TypeId) -> Option<UnionVariantSymbolId>,
    /// The boolean type of a drop flag entry.
    pub flag: TypeId,
    /// The type of an array of drop flag entries of a type, with one entry for each element of an array type.
    pub flags: &'body dyn Fn(TypeId, TypeId) -> Result<TypeId, SemanticValueStoreError>,
    /// The type of a shared borrow of a type.
    pub borrow: &'body dyn Fn(TypeId) -> Result<TypeId, SemanticValueStoreError>,
    /// The trusted predicate `finished`, which says that the end of a value can't return an error.
    pub finished: Option<PredicateDefinitionSymbolId>,
}

/// A value that ends on a successful exit although its end can return an error that no code receives or, in a
/// synchronous body, has to wait.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnfinishedEnd {
    /// The first cleanup candidate of the exit.
    pub exit: MirOperationId,
    /// The value that ends.
    pub place: MirPlace,
    /// The type of the first part of the value that can't end there.
    pub part: TypeId,
    /// Whether that part is known to end without an error, so that only its wait keeps the value from ending there.
    pub waits: bool,
}

/// Two owners that end at one scope exit while each may hold a borrow of the other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MutualBorrow {
    /// The first cleanup candidate of the exit.
    pub exit: MirOperationId,
    /// The two owners, in declaration order.
    pub owners: [MirStorageId; 2],
}

/// Finds the owners that end at one scope exit while they may hold borrows of each other, where the end of either may
/// run cleanup code. `needs_cleanup` says whether the end of a value of a type may do anything.
pub fn mutually_borrowing_owners(
    ownership: &BodyOwnership<'_>,
    needs_cleanup: &dyn Fn(TypeId) -> bool,
) -> Vec<MutualBorrow> {
    let BodyOwnership {
        unit, facts, loans: BodyLoans { loans, held, .. }, ..
    } = ownership;

    let loan_analysis = LoanAnalysis::new(unit, facts, loans);
    let mut found = Vec::new();

    for block in facts.order() {
        for (_, run) in candidate_runs(unit, *block) {
            let exit = run[0].0;
            let at = BodyLocation::Operation(exit);

            held.replay(&loan_analysis, unit, *block, |location, state| {
                if location == at {
                    let mut owners = run.iter().map(|(_, owner)| owner.storage()).collect::<Vec<_>>();

                    owners.sort();
                    owners.dedup();

                    let ends_with_code = |owner: &MirStorageId| {
                        needs_cleanup(unit.storage(*owner).expect("an owner belongs to its body").ty())
                    };

                    found.extend(
                        mutual_borrows(loans, state, &owners)
                            .into_iter()
                            .filter(|pair| pair.iter().any(ends_with_code))
                            .map(|owners| MutualBorrow { exit, owners }),
                    );
                }
            });
        }
    }

    found
}

/// Decides the cleanup of every scope exit of a checked body.
///
/// Lowering places a cleanup candidate, a task cancellation or lifecycle resolution, for every owner whose scope ends at
/// an exit and for the value an assignment replaces. Consecutive candidates of one phase in a block belong to one exit.
/// The plan says from the flow checker's results which values may end there, in which order, behind which drop flag,
/// and whether a value's finalizer step is already complete. A value that holds nothing on any path has no end, so
/// elaboration only removes its candidate. A value behind a dereference, an index or a slice always holds one.
///
/// It also returns the values that end on a successful exit although their end can return an error or, in a
/// synchronous body, has to wait. A return is a
/// failing exit when its result is known to be an error. In a finalizer or a destructor, a part of the `receiver` ends
/// with it and is none of those.
pub fn cleanup_plan(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
    types: &CleanupTypes<'_>,
    receiver: Option<CleanupReceiver>,
) -> Result<(MirCleanupPlan, Vec<UnfinishedEnd>), SemanticValueStoreError> {
    let BodyOwnership {
        unit,
        facts,
        loans: BodyLoans { loans, held, initialized },
        ..
    } = ownership;

    let initialization = InitializationAnalysis::new(unit, facts);
    let loan_analysis = LoanAnalysis::new(unit, facts, loans);
    let held_before = |at, path| initialized_before(unit, facts, &initialization, initialized, at, path);

    let mut ends = ValueEnds {
        unit,
        facts,
        held: &held_before,
        obligations,
        types,
        flags: HashMap::new(),
        drop_flags: Vec::new(),
        depth: 0,
        exit: None,
        unfinished: Vec::new(),
        receiver: receiver.map(|receiver| {
            let ty = unit.storage(receiver.storage).expect("a receiver belongs to its body").ty();
            let parts = receiver.moved_parts(unit);

            (MirPlace::new(receiver.storage, [], ty), parts, receiver)
        }),
    };

    let mut exits = Vec::new();

    for block in facts.order() {
        for (phase, run) in candidate_runs(unit, *block) {
            let first = run[0].0;
            let at = BodyLocation::Operation(first);
            let mut decided = Vec::new();
            let mut order = Vec::new();

            ends.exit = Some(ScopeExit { first, succeeds: OnceCell::new() });

            initialized.replay(&initialization, unit, *block, |location, state| {
                if location == at {
                    let paths = facts.move_paths();

                    decided = run
                        .iter()
                        .map(|(_, place)| {
                            paths.holding(place.storage(), place.projections()).map(|path| {
                                let cleanup = PathCleanup::decide(paths, state, path);

                                // The destructor of the receiver is this body. A part of it that the body replaces
                                // ends as any other value.
                                if is_destructor_receiver(unit, place) {
                                    (path, cleanup.by_parts())
                                } else {
                                    (path, cleanup)
                                }
                            })
                        })
                        .collect();
                }
            });

            held.replay(&loan_analysis, unit, *block, |location, state| {
                if location == at {
                    let mut owners = run.iter().map(|(_, owner)| owner.storage()).collect::<Vec<_>>();

                    owners.sort();
                    order = cleanup_order(loans, state, &owners);
                }
            });

            let mut exit = Vec::new();

            for owner in order {
                let index = run
                    .iter()
                    .position(|(_, candidate)| candidate.storage() == owner)
                    .expect("the order lists the exit's owners");

                let place = &run[index].1;

                match &decided[index] {
                    Some((path, cleanup)) => ends.resolve(at, phase, place, *path, cleanup, &mut exit)?,
                    None => ends.push(at, phase, place, None, &mut exit)?,
                }
            }

            exits.push(MirExitCleanup::new(run.iter().map(|(candidate, _)| *candidate), exit));
        }
    }

    // Nothing is left to end in code that never runs, such as the rest of a block after a panic.
    for (block, _) in unit.blocks_with_ids().filter(|(block, _)| facts.position(*block).is_none()) {
        exits.extend(
            candidate_runs(unit, block)
                .into_iter()
                .map(|(_, run)| MirExitCleanup::new(run.into_iter().map(|(candidate, _)| candidate), [])),
        );
    }

    Ok((MirCleanupPlan::new(exits, ends.drop_flags), ends.unfinished))
}

/// An exit from one or more scopes.
struct ScopeExit {
    /// The first cleanup candidate of the exit.
    first: MirOperationId,
    /// Whether the code goes on normally from the exit. Decided for the first value whose end can fail, because the
    /// answer can take a proof and most values end without failing.
    succeeds: OnceCell<bool>,
}

/// Turns the cleanup of move paths into the ends of places.
struct ValueEnds<'plan> {
    unit: &'plan MirUnit,
    facts: &'plan BodyFacts,
    /// The latest points before an end where a path holds a value on every way through them.
    held: &'plan dyn Fn(BodyLocation, MovePathId) -> Vec<BodyLocation>,
    obligations: &'plan Obligations<'plan>,
    types: &'plan CleanupTypes<'plan>,
    /// The index of the drop flag of each path for every element, or of a path outside any array.
    flags: HashMap<MovePathId, usize>,
    drop_flags: Vec<MirDropFlag>,
    /// How many element loops and owned targets the ends being added run in.
    depth: usize,
    /// The exit whose ends are being added.
    exit: Option<ScopeExit>,
    unfinished: Vec<UnfinishedEnd>,
    /// The value that a finalizer or a destructor ends, with the storages that hold the parts it moved out of it.
    receiver: Option<(MirPlace, HashSet<MirStorageId>, CleanupReceiver)>,
}

impl ValueEnds<'_> {
    /// Returns the first candidate of the exit whose ends are being added, when it is a successful exit.
    fn successful_exit(&self) -> Result<Option<MirOperationId>, SemanticValueStoreError> {
        let exit = self.exit.as_ref().expect("a value ends at an exit");

        if let Some(succeeds) = exit.succeeds.get() {
            return Ok(succeeds.then_some(exit.first));
        }

        let succeeds = match self.unit.cleanup_exit(exit.first) {
            MirCleanupExit::Successful => true,
            MirCleanupExit::Failing | MirCleanupExit::Enclosing => false,
            MirCleanupExit::Returning(storage) => {
                let ty = self.unit.storage(storage).expect("a returned value belongs to its body").ty();
                let at = BodyLocation::Operation(exit.first);

                match (self.types.error_variant)(ty).map(MirPatternPredicate::ActiveUnionVariant) {
                    Some(error) => !self.obligations.matches_pattern(at, MirPlace::new(storage, [], ty), error)?,
                    None => true,
                }
            }
        };

        Ok(exit.succeeds.get_or_init(|| succeeds).then_some(exit.first))
    }

    /// Whether a part of a value holds nothing that ends where the value ends at `at`. A value behind a drop flag is
    /// there only on some ways to `at`, so the part must hold nothing on each of them.
    fn holds_nothing(
        &self,
        at: BodyLocation,
        flag: Option<usize>,
        part: &MirPlace,
    ) -> Result<bool, SemanticValueStoreError> {
        // The path whose drop flag decides the end.
        let path = flag.and_then(|flag| self.flags.iter().find(|(_, index)| **index == flag).map(|(path, _)| *path));

        let Some(path) = path else {
            return self.obligations.holds_nothing(at, part);
        };

        for location in (self.held)(at, path) {
            if !self.obligations.holds_nothing(location, part)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether a value is a part of the value that a finalizer or a destructor ends.
    fn is_part(&self, at: BodyLocation, place: &MirPlace) -> Result<bool, SemanticValueStoreError> {
        let Some((owner, parts, receiver)) = &self.receiver else {
            return Ok(false);
        };

        if parts.contains(&place.storage()) {
            return Ok(true);
        }

        let Some(part_of) = receiver.part_of else {
            return Ok(false);
        };

        self.obligations.vouches(at, part_of, &[place, owner])
    }

    /// Whether the finalizer of a value is known to complete where it ends.
    fn completes(&self, at: BodyLocation, place: &MirPlace) -> Result<bool, SemanticValueStoreError> {
        match (self.types.finalizer)(place.ty()) {
            // A body that can't wait can't run the finalizer, so there it takes everything that is known.
            Some(promise) => Ok(self.obligations.finalizer_completes(at, place, &promise)?
                || promise.waits
                    && self.obligations.finalizer_settles(at, place, &promise)? == Some(Settled::Complete)),
            None => Ok(false),
        }
    }

    /// Returns what is known about the finalizer of a value that can't return an error where the value ends.
    fn settles(&self, at: BodyLocation, place: &MirPlace) -> Result<Option<Settled>, SemanticValueStoreError> {
        match (self.types.finalizer)(place.ty()) {
            Some(promise) => self.obligations.finalizer_settles(at, place, &promise),
            None => Ok(None),
        }
    }

    /// Whether trusted evidence says that the end of a value can't return an error.
    fn is_finished(&self, at: BodyLocation, place: &MirPlace) -> Result<bool, SemanticValueStoreError> {
        match self.types.finished {
            Some(finished) => self.obligations.vouches(at, finished, &[place]),
            None => Ok(false),
        }
    }

    /// Adds the ends of the value in `place`, whose move path is `path`, in the order they run.
    fn resolve(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        cleanup: &PathCleanup,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        match cleanup {
            PathCleanup::Whole(end) => self.whole(at, phase, place, path, *end, ends),
            PathCleanup::Parts { rest, parts } => {
                let paths = self.facts.move_paths();

                if let Some(elements) = paths.elements(path) {
                    return self.elements(at, phase, place, elements, parts, ends);
                }

                if paths.child(path, &MirProjectionKind::OwnedTarget).is_some() {
                    return self.owned_target_moved(at, phase, place, path, *rest, parts, ends);
                }

                // The last declared part ends first, as when the whole value is destroyed.
                let mut projections = (self.types.parts)(place.ty());

                projections.reverse();

                for (named, _) in parts {
                    assert!(
                        projections
                            .iter()
                            .any(|projection| paths.child(path, projection.kind()) == Some(*named)),
                        "{place:?} ends by its parts, but its type lists no part for {named:?} ({:?}) among {projections:?}",
                        paths.step(*named)
                    );
                }

                // A part that exists only where the value matches a pattern, such as the payload of one union variant,
                // ends behind a test of that pattern.
                for group in projections
                    .chunk_by(|left, right| left.kind().required_pattern() == right.kind().required_pattern())
                {
                    let Some(predicate) = group[0].kind().required_pattern() else {
                        for projection in group {
                            self.part(at, phase, place, path, *rest, parts, projection, ends)?;
                        }

                        continue;
                    };

                    // A value that is gone has no variant or presence to test, so the test waits for the value's own
                    // flag. Behind it, the rest of the value is there.
                    let Some(flag) = self.flag(path, *rest)? else {
                        continue;
                    };

                    let mut matched = Vec::new();

                    for projection in group {
                        self.part(at, phase, place, path, ValueEnd::Always, parts, projection, &mut matched)?;
                    }

                    if !matched.is_empty() {
                        ends.push(MirValueEnd::new(
                            place.clone(),
                            flag,
                            MirEndAction::Matched(MirMatchedEnds::new(predicate, matched)),
                        ));
                    }
                }

                Ok(())
            }
        }
    }

    /// Adds the ends of the part of `place` that `projection` reaches, by its own cleanup when the body names it and
    /// otherwise with the rest of the value.
    #[expect(clippy::too_many_arguments, reason = "a part ends in the context of its value")]
    fn part(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        rest: ValueEnd,
        parts: &[(MovePathId, PathCleanup)],
        projection: &MirProjection,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        if !(self.types.needs_cleanup)(projection.result_type()) {
            return Ok(());
        }

        let part = MirPlace::new(
            place.storage(),
            place.projections().iter().cloned().chain([projection.clone()]),
            projection.result_type(),
        );

        let named = self
            .facts
            .move_paths()
            .child(path, projection.kind())
            .and_then(|child| parts.iter().find(|(named, _)| *named == child));

        match named {
            Some((child, cleanup)) => self.resolve(at, phase, &part, *child, cleanup, ends),
            None => self.whole(at, phase, &part, path, rest, ends),
        }
    }

    /// Adds the end of an array whose elements end one at a time. Each element ends by the cleanup of the path for any
    /// element, behind drop flags with one entry for each element. Every part the array names is an element, and the path
    /// for any element holds what each of them may hold.
    fn elements(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        elements: MovePathId,
        parts: &[(MovePathId, PathCleanup)],
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        let paths = self.facts.move_paths();

        assert!(
            parts
                .iter()
                .all(|(named, _)| paths.step(*named).is_some_and(PathStep::is_element)),
            "{place:?} ends by its elements, so every part it names is an element"
        );

        let cleanup = parts
            .iter()
            .find(|(named, _)| *named == elements)
            .map(|(_, cleanup)| cleanup)
            .expect("the path for any element is a part of its array");

        let element = paths.ty(elements);
        let element_ends = self.inside(at, phase, &MirPlace::new(place.storage(), [], element), elements, cleanup)?;

        if !element_ends.is_empty() {
            let elements = MirElementEnds::new(element, (self.types.borrow)(place.ty())?, element_ends);

            ends.push(MirValueEnd::new(place.clone(), None, MirEndAction::Elements(elements)));
        }

        Ok(())
    }

    /// Returns the ends of a value that its owner's end reaches by a place of its own, an element in a loop or the target
    /// of an owned indirection. `place` stands for that place.
    fn inside(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        cleanup: &PathCleanup,
    ) -> Result<Vec<MirValueEnd>, SemanticValueStoreError> {
        let mut ends = Vec::new();

        self.depth += 1;

        let resolved = self.resolve(at, phase, place, path, cleanup, &mut ends);

        self.depth -= 1;

        resolved.map(|()| ends)
    }

    /// Adds the end of an owned indirection whose target the body moves out, all of it or a part. What is left of the
    /// target ends first. Its storage policy value then ends by a release alone, by its own state when the body names it
    /// and otherwise with the rest of the value. Task cancellation only reaches into the target.
    #[expect(clippy::too_many_arguments, reason = "a target ends in the context of its owner")]
    fn owned_target_moved(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        rest: ValueEnd,
        parts: &[(MovePathId, PathCleanup)],
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        let paths = self.facts.move_paths();
        let target = paths.child(path, &MirProjectionKind::OwnedTarget);
        let storage = paths.child(path, &MirProjectionKind::OwnedStorage);

        let mut released = rest;
        let mut left = Vec::new();

        for (named, cleanup) in parts {
            if Some(*named) == target {
                let target = paths.ty(*named);

                if (self.types.needs_cleanup)(target) {
                    left = self.inside(at, phase, &MirPlace::new(place.storage(), [], target), *named, cleanup)?;
                }
            } else {
                assert_eq!(
                    Some(*named),
                    storage,
                    "{place:?} owns a target and its storage, and no part for {named:?} ({:?})",
                    paths.step(*named)
                );

                let PathCleanup::Whole(end) = cleanup else {
                    panic!("the storage policy value of {place:?} ends whole: {cleanup:?}");
                };

                released = *end;
            }
        }

        if !left.is_empty()
            && let Some(flag) = self.flag(path, rest)?
        {
            ends.push(MirValueEnd::new(place.clone(), flag, MirEndAction::OwnedTarget(left.into())));
        }

        if phase == MirCleanupPhase::TaskCancellation {
            return Ok(());
        }

        if let Some(flag) = self.flag(path, released)? {
            ends.push(MirValueEnd::new(place.clone(), flag, MirEndAction::ReleaseStorage));
        }

        Ok(())
    }

    /// Adds the end of a value that ends whole. `flagged` is the path whose drop flag decides a flagged end: the value's
    /// own, or for a part that ends with the rest of its value, the value's.
    fn whole(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        flagged: MovePathId,
        end: ValueEnd,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        match self.flag(flagged, end)? {
            Some(flag) => self.push(at, phase, place, flag, ends),
            None => Ok(()),
        }
    }

    /// Returns the drop flag that decides an end, `Some(None)` for an end that always runs, or `None` when the value
    /// never ends here. Every element shares one flag, with an entry for each element, so a path's flag belongs to its
    /// path for every element.
    fn flag(&mut self, path: MovePathId, end: ValueEnd) -> Result<Option<Option<usize>>, SemanticValueStoreError> {
        match end {
            ValueEnd::Never => Ok(None),
            ValueEnd::Always => Ok(Some(None)),
            ValueEnd::Flagged => {
                let path = self.facts.move_paths().for_every_element(path);

                if let Some(flag) = self.flags.get(&path) {
                    return Ok(Some(Some(*flag)));
                }

                let flag = self.drop_flag(path)?;

                self.flags.insert(path, self.drop_flags.len());
                self.drop_flags.push(flag);

                Ok(Some(Some(self.drop_flags.len() - 1)))
            }
        }
    }

    /// Returns the drop flag of a path for every element. Each step to any element nests the entries in one
    /// more array, as long as that array.
    fn drop_flag(&self, path: MovePathId) -> Result<MirDropFlag, SemanticValueStoreError> {
        let paths = self.facts.move_paths();
        let mut entry = self.types.flag;
        let mut steps = Vec::new();
        let mut current = path;

        while let Some(parent) = paths.parent(current) {
            steps.push(match paths.step(current).expect("a path inside another has a step") {
                PathStep::Elements => {
                    entry = (self.types.flags)(paths.ty(parent), entry)?;

                    MirDropFlagStep::Element { flags: entry }
                }
                PathStep::Part(projection) => MirDropFlagStep::Part(projection.clone()),
            });

            current = parent;
        }

        steps.reverse();

        Ok(MirDropFlag::new(paths.place(self.unit.unit(), current).storage(), steps))
    }

    fn push(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        flag: Option<usize>,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        // Only a lifecycle resolution runs the finalizer step. Task cancellation reaches into the value either way. A
        // value in an element loop or an owned target has no name the obligations know, so its finalizer step always runs.
        let mut complete =
            phase == MirCleanupPhase::LifecycleResolution && self.depth == 0 && self.completes(at, place)?;

        // An unfinished value can't end where the code goes on normally. A finalizer step that is complete, or that is
        // known to return no error, leaves the parts. A part known to be `none`, or the payload of a variant that a union
        // doesn't hold, holds nothing that ends. A part whose own finalizer settles is finished.
        if phase == MirCleanupPhase::LifecycleResolution
            && !(self.types.unfinished_parts)(place.ty(), true).is_empty()
            && let Some(exit) = self.successful_exit()?
        {
            // Such a value returns no error here, or what ends the whole value accounts for the error. It still has to
            // wait when it can.
            if self.is_part(at, place)? || self.is_finished(at, place)? {
                if !complete && (self.types.waits)(place.ty()) {
                    self.unfinished.push(UnfinishedEnd {
                        exit,
                        place: place.clone(),
                        part: place.ty(),
                        waits: true,
                    });
                }
            } else {
                let settled = match complete || self.depth > 0 {
                    true => None,
                    false => self.settles(at, place)?,
                };

                complete |= settled == Some(Settled::Complete);

                let settled = complete || settled.is_some() && !(self.types.waits)(place.ty());

                for path in (self.types.unfinished_parts)(place.ty(), !settled) {
                    let part = MirPlace::new(
                        place.storage(),
                        place.projections().iter().chain(&path).cloned(),
                        path.last().map_or(place.ty(), MirProjection::result_type),
                    );

                    // A value in an element loop or an owned target has no name the obligations know.
                    let finished = self.depth == 0
                        && (self.settles(at, &part)?.is_some() || self.holds_nothing(at, flag, &part)?);

                    // The end of the whole value runs what can wait in the end of a part, whatever that finds there.
                    let waits = finished && (self.types.waits)(part.ty());

                    let ends = finished && !waits
                        || self.depth == 0 && self.obligations.holds_result_of(at, &part, self.types.waitless_futures);

                    if !ends {
                        self.unfinished
                            .push(UnfinishedEnd { exit, place: place.clone(), part: part.ty(), waits });

                        break;
                    }
                }
            }
        }

        let action = if complete {
            MirEndAction::Destroy
        } else {
            MirEndAction::Cleanup
        };

        ends.push(MirValueEnd::new(place.clone(), flag, action));

        Ok(())
    }
}

/// Returns the runs of consecutive cleanup candidates of one phase in a block, each with the place of the owner it
/// reaches.
pub(super) fn candidate_runs(
    unit: &MirUnit,
    block: bray_ir::MirBlockId,
) -> Vec<(MirCleanupPhase, Vec<(MirOperationId, MirPlace)>)> {
    let mut runs = Vec::new();
    let mut run = Vec::new();

    let block = unit.block(block).unwrap_or_else(|| panic!("{block:?} belongs to its body"));

    for operation in block.operations() {
        let data = unit
            .operation(*operation)
            .unwrap_or_else(|| panic!("{operation:?} belongs to its body"));

        let candidate = match data.kind() {
            MirOperationKind::Cleanup { phase, place, .. } if unit.is_cleanup_candidate(*operation) => {
                Some((*phase, place))
            }
            _ => None,
        };

        if let Some((phase, _)) = run.first()
            && candidate.is_none_or(|(next, _)| next != *phase)
        {
            runs.push((
                *phase,
                std::mem::take(&mut run).into_iter().map(|(_, candidate)| candidate).collect(),
            ));
        }

        if let Some((phase, place)) = candidate {
            run.push((phase, (*operation, place.clone())));
        }
    }

    if let Some((phase, _)) = run.first() {
        runs.push((*phase, run.into_iter().map(|(_, candidate)| candidate).collect()));
    }

    runs
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use bray_ir::{
        MirBlockId, MirCleanupContinuation, MirCleanupPhase, MirCleanupPlan, MirDropFlag, MirDropFlagStep, MirEdge,
        MirElementEnds, MirEndAction, MirMatchedEnds, MirOperand, MirPatternPredicate, MirPlace, MirProjection,
        MirProjectionKind, MirStorageKind, MirUnit, MirValueEnd,
    };
    use bray_symbols::{
        BorrowKind, CallableExecutionContract, CallableExecutionDomain, ExecutionProperty, SymbolOrdinal,
        UnionPayloadFieldSymbolId, UnionVariantSymbolId,
    };

    use super::{CleanupTypes, cleanup_plan};
    use crate::flow::accesses::BodyOwnership;
    use crate::flow::facts::BodyFacts;
    use crate::flow::loans::BodyLoans;
    use crate::flow::obligations::{FinalizerPromise, Obligations};
    use crate::flow::terms::BodyTerms;
    use crate::flow::test_support::{Body, NO_CALLEES, NO_CLAUSES, NO_CONDITIONS, RETURN, branch, goto, rules};
    use crate::flow::types::BodyTypes;

    fn plan(body: Body, entry: bray_ir::MirBlockId, types: &CleanupTypes<'_>) -> (MirUnit, MirCleanupPlan) {
        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let ownership = BodyOwnership::new(&unit, &facts, &loans);

        let (plan, _) = cleanup_plan(&ownership, &obligations, types, None).expect("test clauses decode");

        (unit, plan)
    }

    /// Types whose values need no lifecycle behavior and have no parts. Drop flags of any shape share one type.
    fn plain() -> CleanupTypes<'static> {
        let values = bray_symbols::SemanticValueStore::try_new().expect("test semantic value store is available");

        CleanupTypes {
            finalizer: &|_| None,
            parts: &|_| Vec::new(),
            needs_cleanup: &|_| true,
            unfinished_parts: &|_, _| Vec::new(),
            waits: &|_| false,
            waitless_futures: &[],
            error_variant: &|_| None,
            flag: values
                .intern_type(bray_symbols::TypeData::tuple([]))
                .expect("the unit type interns"),
            flags: &|_, entry| Ok(entry),
            borrow: &|ty| Ok(ty),
            finished: None,
        }
    }

    fn end(place: &MirPlace, flag: Option<usize>) -> MirValueEnd {
        MirValueEnd::new(place.clone(), flag, MirEndAction::Cleanup)
    }

    #[test]
    fn an_exit_ends_its_owners_by_their_borrows_and_skips_owners_without_a_value() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [lender, borrower, maybe, gone, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        body.store(entry, &lender, MirOperand::Copy(parameter.clone()));

        let loan = body.borrow(entry, BorrowKind::Shared, &lender);

        body.store(entry, &borrower, MirOperand::Value(loan));
        body.store(entry, &maybe, MirOperand::Copy(parameter.clone()));
        body.store(entry, &gone, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Move(gone.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(exit, [])));
        body.store(moving, &sink, MirOperand::Move(maybe.clone()));
        body.end(moving, goto(exit));

        for owner in [&lender, &borrower, &maybe, &gone] {
            body.cleanup(exit, owner);
        }

        body.end(exit, RETURN);

        let (unit, plan) = plan(body, entry, &plain());

        let candidates = unit.block(exit).expect("the exit block exists").operations();

        assert_eq!(plan.exits().len(), 1);
        assert_eq!(plan.exits()[0].candidates(), candidates);

        assert_eq!(
            plan.exits()[0].ends(),
            [
                end(&maybe, Some(0)),
                end(&borrower, None),
                end(&lender, None)
            ]
        );

        assert_eq!(plan.flags(), [MirDropFlag::new(maybe.storage(), [])]);
    }

    #[test]
    fn an_exit_in_code_that_never_runs_ends_nothing() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));

        let [entry, dead] = [body.block(), body.block()];

        body.end(entry, RETURN);
        body.cleanup(dead, &owner);
        body.end(dead, RETURN);

        let (unit, plan) = plan(body, entry, &plain());

        assert_eq!(plan.exits().len(), 1);
        assert_eq!(plan.exits()[0].candidates(), unit.cleanup_candidates());
        assert!(plan.exits()[0].ends().is_empty());
    }

    #[test]
    fn a_value_with_a_moved_part_ends_by_its_other_parts() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let (moved, kept) = (body.part(&owner, 0), body.part(&owner, 1));

        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let parts = [moved.clone(), kept.clone()].map(|part| part.projections()[0].clone());

        let types = CleanupTypes {
            finalizer: &|_| None,
            parts: &|_| parts.to_vec(),
            ..plain()
        };

        let (_, plan) = plan(body, entry, &types);

        assert_eq!(plan.exits()[0].ends(), [end(&kept, None)]);
    }

    #[test]
    fn the_remaining_parts_of_a_value_end_from_the_last_declared_to_the_first() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let (first, moved, last) = (body.part(&owner, 0), body.part(&owner, 1), body.part(&owner, 2));

        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let parts = [&first, &moved, &last].map(|part| part.projections()[0].clone());
        let types = CleanupTypes { parts: &|_| parts.to_vec(), ..plain() };

        let (_, plan) = plan(body, entry, &types);

        assert_eq!(plan.exits()[0].ends(), [end(&last, None), end(&first, None)]);
    }

    /// A destructor that moves the first part of its receiver out where `condition` holds.
    fn destructor(moves: bool) -> (Body, MirBlockId, [MirPlace; 3]) {
        let mut body = Body::new();
        let receiver = body.storage(MirStorageKind::BorrowedParameter(0));
        let condition = body.storage(MirStorageKind::Parameter(1));
        let sink = body.storage(MirStorageKind::Temporary);

        let parts = [0, 1, 2].map(|ordinal| body.part(&receiver, ordinal));

        let [entry, moved, last, tail] = std::array::from_fn(|_| body.block());

        body.end(entry, branch(&condition, MirEdge::new(moved, []), MirEdge::new(last, [])));

        if moves {
            body.store(moved, &sink, MirOperand::Move(parts[0].clone()));
        }

        body.end(moved, goto(last));
        body.end(last, RETURN);
        body.cleanup(tail, &receiver);
        body.end(tail, RETURN);

        body.builder
            .set_cleanup_continuation(Some(MirCleanupContinuation::new(receiver.storage(), tail)));

        (body, entry, parts)
    }

    #[test]
    fn a_destructor_ends_its_receiver_by_its_parts_and_never_runs_itself() {
        let (body, entry, places) = destructor(false);

        let parts = places.each_ref().map(|part| part.projections()[0].clone());
        let types = CleanupTypes { parts: &|_| parts.to_vec(), ..plain() };

        let (_, plan) = plan(body, entry, &types);

        let [first, second, third] = &places;

        assert_eq!(plan.exits()[0].ends(), [end(third, None), end(second, None), end(first, None)]);

        assert!(plan.flags().is_empty());
    }

    #[test]
    fn a_part_the_body_may_have_moved_out_of_its_receiver_ends_behind_a_flag_in_the_tail() {
        let (body, entry, places) = destructor(true);

        let parts = places.each_ref().map(|part| part.projections()[0].clone());
        let types = CleanupTypes { parts: &|_| parts.to_vec(), ..plain() };

        let (_, plan) = plan(body, entry, &types);

        let [first, second, third] = &places;

        assert_eq!(
            plan.exits()[0].ends(),
            [end(third, None), end(second, None), end(first, Some(0))]
        );

        assert_eq!(plan.flags().len(), 1);
    }

    #[test]
    fn parts_that_need_no_cleanup_are_not_ended() {
        let (body, entry, places) = destructor(true);

        let parts = places.each_ref().map(|part| part.projections()[0].clone());

        let types = CleanupTypes {
            parts: &|_| parts.to_vec(),
            needs_cleanup: &|_| false,
            ..plain()
        };

        let (_, plan) = plan(body, entry, &types);

        assert!(plan.exits()[0].ends().is_empty());
        assert!(plan.flags().is_empty());
    }

    #[test]
    fn a_union_with_a_moved_payload_member_ends_each_variant_payload_behind_a_test_of_that_variant() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let symbol = |raw| bray_symbols::SymbolId::new(raw);

        let (both, single) = (
            UnionVariantSymbolId::from_symbol_id(symbol(1)),
            UnionVariantSymbolId::from_symbol_id(symbol(2)),
        );

        let member = |variant, field| {
            owner.project(
                MirProjectionKind::ActiveUnionPayloadField {
                    variant,
                    field: UnionPayloadFieldSymbolId::from_symbol_id(symbol(field)),
                },
                body.ty,
            )
        };

        let (moved, kept, other) = (member(both, 3), member(both, 4), member(single, 5));

        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let parts = [&moved, &kept, &other].map(|part| part.projections()[0].clone());

        let types = CleanupTypes { parts: &|_| parts.to_vec(), ..plain() };

        let (_, plan) = plan(body, entry, &types);

        let matched = |variant, ends: &[MirValueEnd]| {
            MirValueEnd::new(
                owner.clone(),
                None,
                MirEndAction::Matched(MirMatchedEnds::new(
                    MirPatternPredicate::ActiveUnionVariant(variant),
                    ends.iter().cloned(),
                )),
            )
        };

        assert_eq!(
            plan.exits()[0].ends(),
            [
                matched(single, &[end(&other, None)]),
                matched(both, &[end(&kept, None)])
            ]
        );
    }

    #[test]
    fn a_nullable_that_may_be_gone_is_tested_only_while_its_own_flag_is_set() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let value = owner.project(MirProjectionKind::NullableValue, body.ty);

        let [entry, whole, other, partly, join] = [
            body.block(),
            body.block(),
            body.block(),
            body.block(),
            body.block(),
        ];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(whole, []), MirEdge::new(other, [])));
        body.store(whole, &sink, MirOperand::Move(owner.clone()));
        body.end(whole, goto(join));
        body.end(other, branch(&parameter, MirEdge::new(partly, []), MirEdge::new(join, [])));
        body.store(partly, &sink, MirOperand::Move(value.clone()));
        body.end(partly, goto(join));
        body.cleanup(join, &owner);
        body.end(join, RETURN);

        let part = value.projections()[0].clone();

        let types = CleanupTypes { parts: &|_| vec![part.clone()], ..plain() };

        let (_, plan) = plan(body, entry, &types);

        assert_eq!(
            plan.flags(),
            [
                MirDropFlag::new(owner.storage(), []),
                MirDropFlag::new(owner.storage(), [MirDropFlagStep::Part(MirProjectionKind::NullableValue)]),
            ]
        );

        assert_eq!(
            plan.exits()[0].ends(),
            [MirValueEnd::new(
                owner.clone(),
                Some(0),
                MirEndAction::Matched(MirMatchedEnds::new(
                    MirPatternPredicate::NullablePresent,
                    [end(&value, Some(1))],
                )),
            )]
        );
    }

    #[test]
    fn an_array_with_an_element_moved_at_a_run_time_index_ends_each_element_behind_its_flag_entry() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let index = body.storage(MirStorageKind::Parameter(1));
        let array = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let picked = body.index(&array, &index);
        let entry = body.block();

        body.store(entry, &array, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(picked));
        body.cleanup(entry, &array);
        body.end(entry, RETURN);

        let types = plain();

        let (_, plan) = plan(body, entry, &types);

        // Each element's end starts at the element and reads the flag entry of the element the loop visits.
        let element = MirPlace::new(array.storage(), [], array.ty());
        let elements = MirElementEnds::new(array.ty(), array.ty(), [end(&element, Some(0))]);

        assert_eq!(
            plan.exits()[0].ends(),
            [MirValueEnd::new(
                array.clone(),
                None,
                MirEndAction::Elements(elements)
            )]
        );

        assert_eq!(
            plan.flags(),
            [MirDropFlag::new(
                array.storage(),
                [MirDropFlagStep::Element { flags: types.flag }]
            )]
        );
    }

    #[test]
    fn an_owned_indirection_whose_target_moves_out_releases_only_its_storage() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));
        let pointer = body.owned_target_pointer(&owner);
        let sink = body.storage(MirStorageKind::Temporary);

        let entry = body.block();
        let behind = body.deref(&pointer);

        body.store(entry, &sink, MirOperand::Move(behind));
        body.cleanup_in(entry, MirCleanupPhase::TaskCancellation, &owner);
        body.end(entry, RETURN);

        let (_, cancelled) = plan(body, entry, &plain());

        assert!(cancelled.exits()[0].ends().is_empty());

        let mut resolution = Body::new();
        let owner = resolution.storage(MirStorageKind::Parameter(0));
        let pointer = resolution.owned_target_pointer(&owner);
        let sink = resolution.storage(MirStorageKind::Temporary);

        let entry = resolution.block();
        let behind = resolution.deref(&pointer);

        resolution.store(entry, &sink, MirOperand::Move(behind));
        resolution.cleanup(entry, &owner);
        resolution.end(entry, RETURN);

        let (_, resolved) = plan(resolution, entry, &plain());

        assert_eq!(
            resolved.exits()[0].ends(),
            [MirValueEnd::new(owner, None, MirEndAction::ReleaseStorage)]
        );
    }

    #[test]
    fn what_is_left_of_an_owned_target_ends_behind_flags_before_its_storage_is_released() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));
        let pointer = body.owned_target_pointer(&owner);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        let [first, second] = [
            MirProjectionKind::TupleField(0),
            MirProjectionKind::TupleField(1),
        ];

        let moved = body.deref(&pointer).project(first.clone(), owner.ty());

        body.end(entry, branch(&sink, MirEdge::new(moving, []), MirEdge::new(exit, [])));
        body.store(moving, &sink, MirOperand::Move(moved));
        body.end(moving, goto(exit));
        body.cleanup(exit, &owner);
        body.end(exit, RETURN);

        let target = MirPlace::new(owner.storage(), [], owner.ty());
        let parts = [first.clone(), second.clone()].map(|part| MirProjection::new(part, owner.ty(), owner.ty()));
        let types = CleanupTypes { parts: &|_| parts.to_vec(), ..plain() };

        let (_, plan) = plan(body, entry, &types);

        assert_eq!(
            plan.exits()[0].ends(),
            [
                MirValueEnd::new(
                    owner.clone(),
                    None,
                    MirEndAction::OwnedTarget(Box::new([
                        end(&target.project(second, owner.ty()), None),
                        end(&target.project(first.clone(), owner.ty()), Some(0)),
                    ])),
                ),
                MirValueEnd::new(owner.clone(), None, MirEndAction::ReleaseStorage),
            ]
        );

        assert_eq!(
            plan.flags(),
            [MirDropFlag::new(
                owner.storage(),
                [MirProjectionKind::OwnedTarget, first].map(MirDropFlagStep::Part),
            )]
        );
    }

    #[test]
    fn a_replaced_value_ends_by_its_own_initialization_and_always_ends_behind_a_reference() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [owner, target, reference, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let (maybe_moved, kept) = (body.part(&owner, 0), body.part(&owner, 1));

        let behind = body.deref(&reference);

        let [entry, moving, first, second, third] = [
            body.block(),
            body.block(),
            body.block(),
            body.block(),
            body.block(),
        ];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &target, MirOperand::Copy(parameter.clone()));

        let loan = body.borrow(entry, BorrowKind::Mutable, &target);

        body.store(entry, &reference, MirOperand::Value(loan));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(first, [])));
        body.store(moving, &sink, MirOperand::Move(maybe_moved.clone()));
        body.end(moving, goto(first));

        // Each replacement ends the old value and writes the new one in the next block.
        for (block, next, place) in [
            (first, second, &maybe_moved),
            (second, third, &kept),
            (third, third, &behind),
        ] {
            body.cleanup(block, place);

            if block == next {
                body.end(block, RETURN);
            } else {
                body.end(block, goto(next));
                body.store(next, place, MirOperand::Copy(parameter.clone()));
            }
        }

        let (_, plan) = plan(body, entry, &plain());

        let ends = plan.exits().iter().map(|exit| exit.ends().to_vec()).collect::<Vec<_>>();

        assert_eq!(
            ends,
            [
                vec![end(&maybe_moved, Some(0))],
                vec![end(&kept, None)],
                vec![end(&behind, None)]
            ]
        );

        assert_eq!(
            plan.flags(),
            [MirDropFlag::new(
                maybe_moved.storage(),
                [MirDropFlagStep::Part(
                    maybe_moved.projections()[0].kind().clone()
                )]
            )]
        );
    }

    #[test]
    fn a_suspended_frame_cancels_the_tasks_of_the_owners_that_hold_a_value_there() {
        let mut body = Body::frame();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let sink = body.storage(MirStorageKind::Temporary);

        let [held, moved, later] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let [entry, broadcast, resumed] = [body.block(), body.block(), body.block()];

        body.store(entry, &held, MirOperand::Copy(parameter.clone()));
        body.store(entry, &moved, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.suspend(entry, broadcast, resumed);

        for owner in [&held, &moved, &later] {
            body.cleanup_in(broadcast, MirCleanupPhase::TaskCancellation, owner);
        }

        body.end(broadcast, RETURN);
        body.store(resumed, &later, MirOperand::Copy(parameter));
        body.end(resumed, RETURN);

        let (_, plan) = plan(body, entry, &plain());

        assert_eq!(plan.exits()[0].ends(), [end(&held, None)]);
        assert_eq!(plan.flags(), []);
    }

    #[test]
    fn a_broadcast_during_an_exit_cancels_only_the_owners_the_exit_has_not_ended_yet() {
        let broadcast_ends = |owners: usize| {
            let mut body = Body::frame();
            let parameter = body.storage(MirStorageKind::Parameter(0));

            let owners = (0..owners).map(|_| body.storage(MirStorageKind::Local)).collect::<Vec<_>>();

            let [entry, broadcast] = [body.block(), body.block()];

            for owner in &owners {
                body.store(entry, owner, MirOperand::Copy(parameter.clone()));
            }

            for owner in &owners {
                body.suspending_cleanup(entry, owner, broadcast);
                body.cleanup_in(broadcast, MirCleanupPhase::TaskCancellation, owner);
            }

            body.end(entry, RETURN);
            body.end(broadcast, RETURN);

            let (unit, plan) = plan(body, entry, &plain());

            let candidates = unit.block(broadcast).expect("the broadcast block exists").operations();

            let ends = plan
                .exits()
                .iter()
                .find(|exit| exit.candidates() == candidates)
                .expect("the broadcast has a plan")
                .ends()
                .to_vec();

            (owners, ends)
        };

        let (_, ends) = broadcast_ends(1);

        assert_eq!(ends, [], "the only owner is ending when the frame suspends");

        let (owners, ends) = broadcast_ends(2);

        assert_eq!(
            ends,
            [end(&owners[1], Some(0)), end(&owners[0], Some(1))],
            "the exit's order is not decided here, so either owner may still wait for its turn"
        );
    }

    #[test]
    fn a_finalizer_whose_step_has_nothing_to_do_is_complete_only_where_lifecycle_resolution_runs_it() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.cleanup_in(entry, MirCleanupPhase::TaskCancellation, &owner);
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let contract = Arc::new(CallableExecutionContract {
            domains: Arc::new([CallableExecutionDomain {
                ordinal: SymbolOrdinal::new(0),
                entry: Arc::new([]),
                properties: Arc::new([ExecutionProperty::Pure, ExecutionProperty::Total]),
                postconditions: Arc::new([]),
                clauses: bray_symbols::AccessClauses::default(),
            }]),
            ..Default::default()
        });

        let types = CleanupTypes {
            finalizer: &|_| {
                Some(FinalizerPromise {
                    contract: Arc::clone(&contract),
                    success: None,
                    requires: BTreeSet::new(),
                    waits: false,
                })
            },
            ..plain()
        };

        let (_, plan) = plan(body, entry, &types);

        let [cancellation, resolution] = plan.exits() else {
            panic!("each phase is its own exit, found {:?}", plan.exits());
        };

        assert_eq!(cancellation.ends()[0].action(), &MirEndAction::Cleanup);
        assert_eq!(resolution.ends()[0].action(), &MirEndAction::Destroy);
    }
}
