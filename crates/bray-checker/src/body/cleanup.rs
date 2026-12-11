use super::facts::{MovePathId, MovePaths};
use super::initialization::InitializationState;

/// Whether a value ends when its owner's scope ends.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ValueEnd {
    /// The value is gone on every path, so nothing runs.
    Never,
    /// The value is there on every path and ends.
    Always,
    /// The value is there on some paths only. The path's drop flag decides at run time.
    Flagged,
}

/// The cleanup of one move path where its owner's scope ends.
///
/// Cleanup elaboration turns this into MIR. It runs whole-value lifecycle behavior only for `Whole`. The language
/// rejects a partial move out of a value with whole-value lifecycle behavior unless every path reinitializes the part
/// before the scope ends, so a value that ends by its parts has none.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathCleanup {
    /// Every part shares the path's state, so the value ends as a whole.
    Whole(ValueEnd),
    /// Parts the body names separately end by themselves. The rest of the value follows the path's own state.
    Parts {
        /// The end of the parts the body never names separately.
        rest: ValueEnd,
        /// The parts the body names separately, in the order the body first names them.
        parts: Box<[(MovePathId, PathCleanup)]>,
    },
}

impl PathCleanup {
    /// Decides the cleanup of a path from the initialization state where its scope ends.
    pub fn decide(paths: &MovePaths, state: &InitializationState, path: MovePathId) -> Self {
        let own = state.own_state(path);
        let mut uniform = true;

        paths.for_each_in(path, |part| uniform &= state.own_state(part) == own);

        if uniform {
            return Self::Whole(value_end(own, path));
        }

        let parts = paths
            .children(path)
            .iter()
            .map(|part| (*part, Self::decide(paths, state, *part)))
            .collect();

        Self::Parts { rest: value_end(own, path), parts }
    }

    /// Visits every path whose cleanup needs a drop flag.
    pub fn for_each_flag(&self, path: MovePathId, mut visit: impl FnMut(MovePathId)) {
        self.visit_flags(path, &mut visit);
    }

    fn visit_flags(&self, path: MovePathId, visit: &mut impl FnMut(MovePathId)) {
        match self {
            Self::Whole(end) => {
                if *end == ValueEnd::Flagged {
                    visit(path);
                }
            }
            Self::Parts { rest, parts } => {
                if *rest == ValueEnd::Flagged {
                    visit(path);
                }

                for (part, cleanup) in parts {
                    cleanup.visit_flags(*part, visit);
                }
            }
        }
    }
}

fn value_end((initialized, uninitialized): (bool, bool), path: MovePathId) -> ValueEnd {
    match (initialized, uninitialized) {
        (true, false) => ValueEnd::Always,
        (false, true) => ValueEnd::Never,
        (true, true) => ValueEnd::Flagged,
        (false, false) => panic!("the cleanup of {path:?} is decided at a point no path reaches"),
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirBlockId, MirEdge, MirOperand, MirPlace, MirStorageKind, MirUnit};

    use super::{PathCleanup, ValueEnd};
    use crate::body::facts::MovePathId;
    use crate::body::test_support::{Body, RETURN, branch, exact_path, goto, initialization_before_terminator};

    fn cleanup(unit: &MirUnit, block: MirBlockId, owner: &MirPlace) -> (PathCleanup, Vec<MovePathId>) {
        initialization_before_terminator(unit, block, |paths, state| {
            let path = exact_path(paths, owner);
            let cleanup = PathCleanup::decide(paths, state, path);
            let mut flags = Vec::new();

            cleanup.for_each_flag(path, |flagged| flags.push(flagged));

            (cleanup, flags)
        })
    }

    fn path(unit: &MirUnit, block: MirBlockId, place: &MirPlace) -> MovePathId {
        initialization_before_terminator(unit, block, |paths, _| exact_path(paths, place))
    }

    #[test]
    fn a_value_that_is_there_or_gone_on_every_path_ends_whole_without_a_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [kept, moved, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let entry = body.block();

        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));
        body.store(entry, &moved, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.end(entry, RETURN);

        let unit = body.finish(entry);

        assert_eq!(cleanup(&unit, entry, &kept), (PathCleanup::Whole(ValueEnd::Always), Vec::new()));

        assert_eq!(cleanup(&unit, entry, &moved), (PathCleanup::Whole(ValueEnd::Never), Vec::new()));
    }

    #[test]
    fn a_value_moved_on_one_path_ends_whole_behind_its_drop_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, moving, join] = [body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Copy(part));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(join, [])));
        body.store(moving, &sink, MirOperand::Move(owner.clone()));
        body.end(moving, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);
        let root = path(&unit, join, &owner);

        assert_eq!(
            cleanup(&unit, join, &owner),
            (PathCleanup::Whole(ValueEnd::Flagged), vec![root])
        );
    }

    #[test]
    fn a_value_with_a_moved_part_ends_by_its_remaining_parts() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let (always_moved, sometimes_moved) = (body.part(&owner, 0), body.part(&owner, 1));

        let [entry, moving, join] = [body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Move(always_moved.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(join, [])));
        body.store(moving, &sink, MirOperand::Move(sometimes_moved.clone()));
        body.end(moving, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        let (always, sometimes) = (path(&unit, join, &always_moved), path(&unit, join, &sometimes_moved));

        assert_eq!(
            cleanup(&unit, join, &owner),
            (
                PathCleanup::Parts {
                    rest: ValueEnd::Always,
                    parts: Box::new([
                        (always, PathCleanup::Whole(ValueEnd::Never)),
                        (sometimes, PathCleanup::Whole(ValueEnd::Flagged)),
                    ]),
                },
                vec![sometimes],
            )
        );
    }

    #[test]
    fn a_value_moved_whole_on_one_path_and_by_a_part_on_another_flags_its_rest() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, whole, partly, join] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(whole, []), MirEdge::new(partly, [])));
        body.store(whole, &sink, MirOperand::Move(owner.clone()));
        body.end(whole, goto(join));
        body.store(partly, &sink, MirOperand::Move(part.clone()));
        body.end(partly, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        let (root, moved) = (path(&unit, join, &owner), path(&unit, join, &part));

        assert_eq!(
            cleanup(&unit, join, &owner),
            (
                PathCleanup::Parts {
                    rest: ValueEnd::Flagged,
                    parts: Box::new([(moved, PathCleanup::Whole(ValueEnd::Never))]),
                },
                vec![root],
            )
        );
    }
}
