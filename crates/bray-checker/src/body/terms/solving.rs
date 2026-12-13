use std::collections::{BTreeMap, BTreeSet};

use bray_ir::MirBlockId;
use bray_symbols::TypeData;

use super::analysis::{TermAnalysis, TermState};
use super::names::{BodyValueName, slot, value_id};
use crate::ExecutionCondition;
use crate::body::dataflow::{ForwardAnalysis, ForwardResults, leave_block};
use crate::body::dense::DenseIndex;
use crate::body::facts::block_index;
use crate::body::parts::{overlay, part_of, step_component, with_elements};
use crate::body::paths::MovePathId;

/// What a loop changes between its start and the paths back to it.
#[derive(Default)]
struct Changes {
    paths: BTreeMap<MovePathId, Changed>,
    /// The positions of the changed parameters of the loop's start.
    parameters: BTreeSet<usize>,
}

/// What a loop changes about a path.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Changed {
    /// The elements of a slice, which stays the same slice.
    Elements,
    Whole,
}

impl TermAnalysis<'_> {
    /// Finds the terms at the start of every block.
    ///
    /// Each pass goes through the blocks in order and assumes that a loop leaves everything as it was, except for what
    /// the passes before it saw the loop change. That gets a new name at the loop's start. So a variable keeps its term
    /// through every loop that doesn't change it. Most bodies need one pass, and most loops a second one.
    pub(super) fn solve(&self) -> ForwardResults<TermState> {
        let order = self.facts.order();
        let mut changes = BTreeMap::<usize, Changes>::new();

        loop {
            let mut entries = vec![None; self.unit.blocks().len()];
            let mut grown = false;

            entries[block_index(self.unit.entry())] = Some(self.entry());

            for (position, block) in order.iter().enumerate() {
                let entry = entries[block_index(*block)]
                    .as_mut()
                    .unwrap_or_else(|| panic!("{block:?} comes after a block that leads to it"));

                if let Some(changes) = changes.get(&block_index(*block)) {
                    self.rename_changes(entry, *block, changes);
                }

                let state = entry.clone();

                leave_block(self.unit, self.facts, self, *block, state, |target, incoming| {
                    let target_position = self.facts.position(target).expect("an edge leads to a reachable block");

                    match &mut entries[block_index(target)] {
                        Some(entry) if target_position <= position => {
                            let changes = changes.entry(block_index(target)).or_default();

                            grown |= self.add_changes(changes, target, entry, incoming);
                        }
                        Some(entry) => {
                            self.join(entry, target, incoming);
                        }
                        entry @ None => *entry = Some(incoming.clone()),
                    }
                });
            }

            if !grown {
                return ForwardResults::new(
                    entries
                        .into_iter()
                        .map(|entry| entry.unwrap_or_else(|| self.unreached()))
                        .collect(),
                );
            }
        }
    }

    /// Adds what differs between a loop's start and the end of a path back to it. Returns whether that is something new.
    fn add_changes(&self, changes: &mut Changes, start: MirBlockId, entry: &TermState, incoming: &TermState) -> bool {
        let mut found = Vec::new();

        for (index, (term, incoming)) in entry.storages.iter().zip(&incoming.storages).enumerate() {
            if let (Some(term), Some(incoming)) = (term, incoming) {
                self.find_changes(MovePathId::from_index(index), term, incoming, &mut found);
            }
        }

        let mut grown = false;

        for (path, changed) in found {
            let known = changes.paths.get(&path).copied();

            if known < Some(changed) {
                changes.paths.insert(path, changed);
                grown = true;
            }
        }

        let parameters = self.unit.block(start).expect("a loop's start belongs to its body").parameters();

        for parameter in parameters.iter().map(|parameter| slot(parameter.slot())) {
            if entry.values[parameter] != incoming.values[parameter] {
                grown |= changes.parameters.insert(parameter);
            }
        }

        grown
    }

    /// Finds the paths from `path` on that differ between two terms of it.
    fn find_changes(
        &self,
        path: MovePathId,
        term: &ExecutionCondition,
        incoming: &ExecutionCondition,
        found: &mut Vec<(MovePathId, Changed)>,
    ) {
        if term == incoming {
            return;
        }

        let (base, parts) = overlay(term);

        let (incoming_base, incoming_parts) = overlay(incoming);

        if base != incoming_base {
            found.push((path, Changed::Whole));

            return;
        }

        if self.reaches_slice(path) {
            found.push((path, Changed::Elements));

            return;
        }

        let paths = self.facts.move_paths();

        let children = paths
            .children(path)
            .iter()
            .filter_map(|child| Some((step_component(paths.step(*child)?)?, *child)))
            .collect::<BTreeMap<_, _>>();

        let mut changed = Vec::new();

        for part in parts
            .iter()
            .chain(incoming_parts)
            .map(|(part, _)| *part)
            .collect::<BTreeSet<_>>()
        {
            let (term, incoming) = (part_of(term, part), part_of(incoming, part));

            if term == incoming {
                continue;
            }

            // Only a part that the body names can have a name of its own.
            let Some(child) = children.get(&part) else {
                found.push((path, Changed::Whole));

                return;
            };

            self.find_changes(*child, &term, &incoming, &mut changed);
        }

        found.extend(changed);
    }

    /// Gives what a loop changes the names that it has at the loop's start.
    fn rename_changes(&self, state: &mut TermState, start: MirBlockId, changes: &Changes) {
        let paths = self.facts.move_paths();

        for (path, changed) in &changes.paths {
            let mut around = std::iter::successors(paths.parent(*path), |path| paths.parent(*path));

            // The new name of the whole already says what the part is.
            if around.any(|whole| changes.paths.get(&whole) == Some(&Changed::Whole)) {
                continue;
            }

            let (root, _, parts) = self.parts(*path);

            let name = self.path_value(BodyValueName::Joined(start, *path), *path);

            let term = match changed {
                Changed::Whole => name,
                Changed::Elements => with_elements(&self.part(state, root, &parts), name),
            };

            self.replace(state, root, &parts, term);
        }

        for parameter in &changes.parameters {
            state.values[*parameter] = Some(self.opaque_value(value_id(start.unit(), *parameter)));
        }
    }

    /// Whether a path holds a reference to a slice.
    pub(super) fn reaches_slice(&self, path: MovePathId) -> bool {
        let reached = self.constants.unborrowed_type(self.facts.move_paths().ty(path));

        matches!(self.constants.type_data(reached), TypeData::Slice(_))
    }
}
