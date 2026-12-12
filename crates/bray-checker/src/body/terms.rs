use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundOperator, CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirCallTarget, MirCleanupPhase, MirFieldReference, MirMemoryOperation, MirOperand,
    MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind,
    MirStorageId, MirStorageKind, MirSuccessor, MirTerminatorKind, MirUnaryOperator, MirUnit, MirUnitId, MirValueId,
};
use bray_symbols::{ConstantValueId, ConstantValueKind, SemanticValueStore, SymbolOrdinal, TypeData, TypeId};

use super::dataflow::{BodyLocation, ForwardAnalysis, ForwardResults, solve_forward};
use super::dense::DenseIndex;
use super::facts::BodyFacts;
use super::paths::{MovePathId, PathReach, PathStep};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Names a value of one MIR body that the proof rules treat as opaque.
///
/// Each name has one definition that dominates every use of it, so a fact about it holds wherever the place that
/// established the fact dominates. Body names never leave their body.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BodyValueName {
    /// A value an operation or a block parameter defines.
    Value(MirValueId),
    /// What a move path holds when the body starts.
    Entry(MovePathId),
    /// What a move path holds after a write whose value the check doesn't follow.
    Written(BodyLocation, MovePathId),
    /// What a move path holds where paths that hold different values meet.
    Joined(MirBlockId, MovePathId),
    /// A borrow of what a move path holds. It names the place and not its contents, which the path's own term says.
    Borrow(MovePathId),
    /// A raw pointer to a move path. It names the place and not its contents, as a borrow does.
    Address(MovePathId),
}

/// The term of each storage and value at one point of a body. `None` marks a point no path reached yet.
///
/// The term of a storage also says what its parts hold, so a fact about a whole value and a fact about one of its parts
/// speak of the same value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermState {
    storages: Box<[Option<ExecutionCondition>]>,
    values: Box<[Option<ExecutionCondition>]>,
}

/// Finds the term of each storage read and value, so facts about one read apply to every read of the same value.
///
/// A storage keeps the term of what was last stored in it, and a write to one part replaces only that part of the term.
/// A write the check doesn't follow gives the part a new opaque name, and so does a point where paths that hold
/// different terms meet. Storage that the body borrows, and statics, can change through references and in other code
/// that runs, so a write behind a reference or a call renames all of it. The same goes for a value that may hold a
/// reference, whose term stands for what the reference reaches too.
pub struct TermAnalysis<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    constants: &'body SemanticValueStore,
    escaped: Box<[MirStorageId]>,
    /// The storages and values that can hold a reference.
    referring_storages: Box<[MirStorageId]>,
    referring_values: Box<[MirValueId]>,
}

impl<'body> TermAnalysis<'body> {
    /// Prepares the analysis of one body. `carries_borrows` says whether a value of a type can contain a borrow.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        constants: &'body SemanticValueStore,
        carries_borrows: &dyn Fn(TypeId) -> bool,
    ) -> Self {
        let mut escaped = unit
            .storages_with_ids()
            .filter(|(_, storage)| {
                matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
            })
            .map(|(storage, _)| storage)
            .collect::<Vec<_>>();

        for (_, operation) in unit.operations_with_ids() {
            operation.kind().for_each_place_effect(|storage, _, effect| {
                if matches!(effect, MirPlaceEffect::Borrow(_)) {
                    escaped.push(storage);
                }
            });
        }

        escaped.sort_unstable();
        escaped.dedup();

        let referring_storages = unit
            .storages_with_ids()
            .filter(|(_, storage)| carries_borrows(storage.ty()))
            .map(|(id, _)| id)
            .collect();

        let referring_values = unit
            .values()
            .iter()
            .enumerate()
            .filter(|(_, value)| carries_borrows(value.ty()))
            .map(|(index, _)| value_id(unit.unit(), index))
            .collect();

        Self {
            unit,
            facts,
            constants,
            escaped: escaped.into_boxed_slice(),
            referring_storages,
            referring_values,
        }
    }

    /// Returns the term of an operand in a state.
    pub fn operand(&self, state: &TermState, operand: &MirOperand) -> ExecutionCondition {
        match operand {
            MirOperand::Value(value) => state.values[slot(value.slot())]
                .clone()
                .unwrap_or_else(|| self.opaque_value(*value)),
            MirOperand::Constant { value, .. } => constant_term(self.constants, *value),
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                match self.facts.move_paths().exact(place.storage(), place.projections()) {
                    Some(path) => self.read(state, path),
                    None => ExecutionCondition::new(ExecutionConditionKind::Unknown),
                }
            }
            MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {
                ExecutionCondition::new(ExecutionConditionKind::Unknown)
            }
        }
    }

    fn opaque_value(&self, value: MirValueId) -> ExecutionCondition {
        body_value(BodyValueName::Value(value), self.value_type(value))
    }

    fn value_type(&self, value: MirValueId) -> TypeId {
        self.unit
            .value(value)
            .unwrap_or_else(|| panic!("{value:?} belongs to its body"))
            .ty()
    }

    fn path_value(&self, name: BodyValueName, path: MovePathId) -> ExecutionCondition {
        body_value(name, self.facts.move_paths().ty(path))
    }

    fn result(&self, state: &TermState, operation: &MirOperation, result: MirValueId) -> ExecutionCondition {
        let term = match operation.kind() {
            MirOperationKind::Binary { operator, left, right } => binary(*operator).map(|operator| {
                ExecutionCondition::operation(operator, vec![self.operand(state, left), self.operand(state, right)])
            }),
            MirOperationKind::Unary { operator, operand } => Some(ExecutionCondition::operation(
                unary(*operator),
                vec![self.operand(state, operand)],
            )),
            MirOperationKind::Borrow { place, .. } => self.borrow(place, result),
            MirOperationKind::Memory(memory) => self.address(state, memory, result),
            _ => None,
        };

        term.unwrap_or_else(|| self.opaque_value(result))
    }

    /// Returns the term of a borrow of a place that terms can name. A raw pointer to the place isn't a borrow of it.
    fn borrow(&self, place: &MirPlace, result: MirValueId) -> Option<ExecutionCondition> {
        let path = self.facts.move_paths().exact(place.storage(), place.projections())?;
        let ty = self.value_type(result);

        matches!(self.constants.type_data(ty), TypeData::Borrow { .. })
            .then(|| body_value(BodyValueName::Borrow(path), ty))
    }

    /// Returns the term of a raw pointer made from a borrow of a place that terms can name.
    fn address(
        &self,
        state: &TermState,
        memory: &MirMemoryOperation,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let CheckedMemoryOperationKind::Address { .. } = memory.kind() else {
            return None;
        };

        let path = borrowed_path(&self.operand(state, &memory.operands()[0]))?;

        let ty = self.value_type(result);

        Some(body_value(BodyValueName::Address(path), ty))
    }

    /// Whether an operand may hold a reference.
    fn refers(&self, operand: &MirOperand) -> bool {
        match operand {
            MirOperand::Value(value) => self.referring_values.binary_search(value).is_ok(),
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                self.referring_storages.binary_search(&place.storage()).is_ok()
            }
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => false,
        }
    }

    /// Returns what a path holds: the part of its storage's term.
    fn read(&self, state: &TermState, path: MovePathId) -> ExecutionCondition {
        let (root, named, parts) = self.parts(path);

        if named != path {
            return ExecutionCondition::unknown();
        }

        let term = state.storages[root.index()]
            .as_ref()
            .unwrap_or_else(|| panic!("read of {path:?} happens where the body reaches"));

        parts.into_iter().fold(term.clone(), |term, part| part_of(&term, part))
    }

    /// Replaces what a path holds, and nothing beside it. A write to a part that terms can't name renames the innermost
    /// part around it.
    fn store(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        path: MovePathId,
        term: Option<&ExecutionCondition>,
    ) {
        let (root, named, parts) = self.parts(path);

        // A part that holds a borrow gets a name of its own, so a term never hides a borrow inside it.
        let follows = |term: &&ExecutionCondition| named == path && (parts.is_empty() || borrowed_path(term).is_none());

        let term = match term.filter(follows) {
            Some(term) => term.clone(),
            None => self.path_value(BodyValueName::Written(location, named), named),
        };

        let storage = state.storages[root.index()]
            .as_mut()
            .unwrap_or_else(|| panic!("write of {path:?} happens where the body reaches"));

        *storage = with_part(storage, &parts, term);
    }

    /// Returns the storage around a path, the innermost path around it that terms can name, which is the path itself
    /// when they can name it, and the parts that lead from the storage to that path.
    fn parts(&self, path: MovePathId) -> (MovePathId, MovePathId, Vec<StorageProjection>) {
        let paths = self.facts.move_paths();
        let mut route = vec![path];

        while let Some(parent) = paths.parent(*route.last().expect("the route starts with the path")) {
            route.push(parent);
        }

        let root = route.pop().expect("the route ends at a storage");
        let mut named = root;
        let mut parts = Vec::with_capacity(route.len());

        for path in route.into_iter().rev() {
            let Some(part) = paths.step(path).and_then(component) else {
                break;
            };

            parts.push(part);
            named = path;
        }

        (root, named, parts)
    }

    /// Returns the term of a move path where a block's predecessors leave it different terms.
    ///
    /// Where the terms differ only in parts that the body names, the rest keeps its term. Otherwise the whole gets a new
    /// name, and the parts on which both agree keep their terms.
    fn join_path(
        &self,
        block: MirBlockId,
        path: MovePathId,
        current: &ExecutionCondition,
        incoming: &ExecutionCondition,
    ) -> ExecutionCondition {
        let paths = self.facts.move_paths();
        let joined = self.path_value(BodyValueName::Joined(block, path), path);

        let (base, parts) = overlay(current);

        let (incoming_base, incoming_parts) = overlay(incoming);

        let children = paths
            .children(path)
            .iter()
            .filter_map(|child| Some((component(paths.step(*child)?)?, *child)))
            .collect::<BTreeMap<_, _>>();

        let parts = parts
            .iter()
            .chain(incoming_parts)
            .map(|(part, _)| *part)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|part| (part, part_of(current, part), part_of(incoming, part)))
            .collect::<Vec<_>>();

        let keeps_base = base == incoming_base
            && parts
                .iter()
                .all(|(part, current, incoming)| current == incoming || children.contains_key(part));

        let base = if keeps_base {
            base
        } else {
            &joined
        };

        let parts = parts.into_iter().filter_map(|(part, current, incoming)| {
            let term = if current == incoming {
                current
            } else if *base != joined {
                self.join_path(block, children[&part], &current, &incoming)
            } else {
                // The new name of the whole already says what the part is.
                return None;
            };

            (term != part_of(base, part)).then_some((part, term))
        });

        ExecutionCondition::constructed(base.clone(), parts.collect())
    }

    /// Renames everything that a write behind a reference, or other code that runs, may have changed. A borrow of a place
    /// stays one, because its term says nothing about what the place holds.
    fn rename_reachable(&self, state: &mut TermState, location: BodyLocation) {
        let paths = self.facts.move_paths();

        for storage in &self.escaped {
            self.store(state, location, paths.root(*storage), None);
        }

        for storage in &self.referring_storages {
            let root = paths.root(*storage);

            if borrowed_path(&self.read(state, root)).is_none() {
                self.store(state, location, root, None);
            }
        }

        for value in &self.referring_values {
            if let Some(term) = &mut state.values[slot(value.slot())]
                && borrowed_path(term).is_none()
            {
                *term = ExecutionCondition::unknown();
            }
        }
    }

    /// Returns what a contract says of an input with a term: what the input holds, or for a borrow, what the borrowed
    /// place holds in `state`.
    fn observed(&self, state: &TermState, mut term: ExecutionCondition) -> ExecutionCondition {
        while let Some(path) = borrowed_path(&term) {
            term = self.read(state, path);
        }

        term
    }

    fn apply_effects(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        stored: Option<&ExecutionCondition>,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        let mut writes = Vec::new();

        visit(&mut |storage, projections, effect| {
            if !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(_)) {
                let replaces = matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign);

                writes.push((storage, projections.to_vec(), replaces));
            }
        });

        let paths = self.facts.move_paths();

        for (storage, projections, replaces) in writes {
            let mut reached = Vec::new();

            // A write that may reach a path, such as another element of the same array, leaves it a value the body
            // doesn't know.
            if !paths.reach(storage, &projections, |path, reach| reached.push((path, reach))) {
                self.rename_reachable(state, location);

                continue;
            }

            // The term of an array already says what its element at a fixed position holds, so an exact write leaves
            // nothing to say about any element.
            if let Some((path, _)) = reached.iter().find(|(_, reach)| *reach == PathReach::Exactly) {
                self.store(state, location, *path, stored.filter(|_| replaces));

                continue;
            }

            for (path, _) in reached {
                self.store(state, location, path, None);
            }
        }
    }
}

impl ForwardAnalysis for TermAnalysis<'_> {
    type State = TermState;

    fn unreached(&self) -> Self::State {
        TermState {
            storages: vec![None; self.unit.storages().len()].into_boxed_slice(),
            values: vec![None; self.unit.values().len()].into_boxed_slice(),
        }
    }

    fn entry(&self) -> Self::State {
        let mut state = self.unreached();

        for (storage, _) in self.unit.storages_with_ids() {
            let path = self.facts.move_paths().root(storage);

            state.storages[path.index()] = Some(self.path_value(BodyValueName::Entry(path), path));
        }

        state
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        let location = BodyLocation::Operation(id);
        let result = operation.result().map(|result| self.result(state, operation, result));

        let stored = match operation.kind() {
            MirOperationKind::Store { value, .. } => Some(self.operand(state, value)),
            _ => None,
        };

        self.apply_effects(state, location, stored.as_ref(), |visit| {
            operation.kind().for_each_place_effect(visit)
        });

        if runs_other_code(operation.kind()) {
            self.rename_reachable(state, location);
        }

        if let (Some(value), Some(term)) = (operation.result(), result) {
            state.values[slot(value.slot())] = Some(term);
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, terminator: &MirTerminatorKind) {
        self.apply_effects(state, BodyLocation::Terminator(block), None, |visit| {
            terminator.for_each_place_effect(visit);
        });

        if matches!(
            terminator,
            MirTerminatorKind::Suspend { .. } | MirTerminatorKind::InlineAssembly(_)
        ) {
            self.rename_reachable(state, BodyLocation::Terminator(block));
        }
    }

    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>) {
        let arguments = successor
            .arguments()
            .iter()
            .map(|argument| self.operand(state, argument))
            .collect::<Vec<_>>();

        self.apply_effects(state, BodyLocation::Terminator(block), None, |visit| {
            successor.for_each_place_effect(visit);
        });

        let target = self
            .unit
            .block(successor.target())
            .unwrap_or_else(|| panic!("successor {:?} belongs to its body", successor.target()));

        for (parameter, term) in target.parameters().iter().zip(arguments) {
            state.values[slot(parameter.slot())] = Some(term);
        }
    }

    fn join(&self, state: &mut Self::State, block: MirBlockId, incoming: &Self::State) -> bool {
        let mut changed = false;

        for (index, (term, incoming)) in state.storages.iter_mut().zip(&incoming.storages).enumerate() {
            changed |= join_term(term, incoming.as_ref(), |term, incoming| {
                self.join_path(block, MovePathId::from_index(index), term, incoming)
            });
        }

        for (index, (term, incoming)) in state.values.iter_mut().zip(&incoming.values).enumerate() {
            let value = value_id(block.unit(), index);

            changed |= join_term(term, incoming.as_ref(), |_, _| self.opaque_value(value));
        }

        changed
    }
}

/// The terms of one body, solved once and replayed inside a block on demand.
pub struct BodyTerms<'body> {
    analysis: TermAnalysis<'body>,
    results: ForwardResults<TermState>,
}

impl<'body> BodyTerms<'body> {
    /// Solves the terms of one body. `carries_borrows` says whether a value of a type can contain a borrow.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        constants: &'body SemanticValueStore,
        carries_borrows: &dyn Fn(TypeId) -> bool,
    ) -> Self {
        let analysis = TermAnalysis::new(unit, facts, constants, carries_borrows);
        let results = solve_forward(unit, facts, &analysis);

        Self { analysis, results }
    }

    /// Returns the term of a value an operation other than arithmetic, a comparison or a borrow defines.
    pub fn value(&self, value: MirValueId) -> ExecutionCondition {
        self.analysis.opaque_value(value)
    }

    /// Returns the term of an operand when the body starts.
    pub fn operand_at_entry(&self, operand: &MirOperand) -> ExecutionCondition {
        self.analysis.operand(&self.analysis.entry(), operand)
    }

    /// Returns the term of an operand before the effects of a location.
    pub fn operand_at(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        self.state_at(location, |state| self.analysis.operand(state, operand))
    }

    /// Returns the move path that a raw pointer addresses before the effects of a location, when the body knows it.
    pub(super) fn addressed_at(&self, location: BodyLocation, pointer: &MirOperand) -> Option<MovePathId> {
        match self.operand_at(location, pointer).kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Address(path), _) => Some(*path),
            _ => None,
        }
    }

    /// Returns what a contract says of a call's argument when the call starts and when it completes. An argument that
    /// borrows a place stands for what the place holds at that time.
    pub(super) fn argument(
        &self,
        call: MirOperationId,
        operand: &MirOperand,
    ) -> (ExecutionCondition, ExecutionCondition) {
        let location = BodyLocation::Operation(call);
        let term = self.operand_at(location, operand);
        let before = self.state_at(location, |state| self.analysis.observed(state, term.clone()));

        if borrowed_path(&term).is_some() {
            let after = self.state_after(call, |state| self.analysis.observed(state, term));

            return (before, after);
        }

        // The call may change what another reference in the argument reaches.
        let after = if self.analysis.refers(operand) {
            ExecutionCondition::unknown()
        } else {
            before.clone()
        };

        (before, after)
    }

    fn state_at<T>(&self, location: BodyLocation, read: impl FnOnce(&TermState) -> T) -> T {
        let block = self.analysis.facts.block(location);
        let mut read = Some(read);
        let mut result = None;

        self.results.replay(&self.analysis, self.analysis.unit, block, |at, state| {
            if at == location
                && let Some(read) = read.take()
            {
                result = Some(read(state));
            }
        });

        result.unwrap_or_else(|| panic!("{location:?} lies in its block"))
    }

    fn state_after<T>(&self, operation: MirOperationId, read: impl FnOnce(&TermState) -> T) -> T {
        let block = self.analysis.facts.block(BodyLocation::Operation(operation));

        let next = self
            .analysis
            .unit
            .block(block)
            .unwrap_or_else(|| panic!("{block:?} belongs to its body"))
            .operations()
            .iter()
            .skip_while(|current| **current != operation)
            .nth(1);

        self.state_at(
            next.map_or(BodyLocation::Terminator(block), |next| BodyLocation::Operation(*next)),
            read,
        )
    }
}

/// Whether an operation runs code that may write to places of the body, or writes through a raw pointer itself.
fn runs_other_code(operation: &MirOperationKind) -> bool {
    match operation {
        // The runtime learns of a place only from an argument.
        MirOperationKind::Call(call) => {
            !matches!(call.target(), MirCallTarget::Runtime(_)) || !call.arguments().is_empty()
        }
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup { phase, .. } => *phase == MirCleanupPhase::LifecycleResolution,
        MirOperationKind::Memory(_)
        | MirOperationKind::Async(_)
        | MirOperationKind::Host(_)
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. }
        | MirOperationKind::Destroy { .. } => true,
        _ => false,
    }
}

/// Joins one term and returns whether it changed. `join` names what different terms meet as.
fn join_term(
    term: &mut Option<ExecutionCondition>,
    incoming: Option<&ExecutionCondition>,
    join: impl FnOnce(&ExecutionCondition, &ExecutionCondition) -> ExecutionCondition,
) -> bool {
    let joined = match (term.as_ref(), incoming) {
        (_, None) => return false,
        (None, Some(incoming)) => incoming.clone(),
        (Some(current), Some(incoming)) if current == incoming => return false,
        (Some(current), Some(incoming)) => join(current, incoming),
    };

    if term.as_ref() == Some(&joined) {
        return false;
    }

    *term = Some(joined);

    true
}

/// Splits a term into the value it starts from and the parts written since.
fn overlay(term: &ExecutionCondition) -> (&ExecutionCondition, &[(StorageProjection, ExecutionCondition)]) {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, parts) => (base, parts),
        _ => (term, &[]),
    }
}

/// Returns what a part of a term's value is.
fn part_of(term: &ExecutionCondition, part: StorageProjection) -> ExecutionCondition {
    // A contract can't name the target of an owned indirection, so only the terms of a body do.
    if part != StorageProjection::OwnedTarget {
        return term.clone().project(part);
    }

    let (base, parts) = overlay(term);

    match parts.iter().find(|(written, _)| *written == part) {
        Some((_, term)) => term.clone(),
        None if base.is_unknown() => ExecutionCondition::unknown(),
        None => ExecutionCondition::new(ExecutionConditionKind::Projection(part, Arc::new(base.clone()))),
    }
}

/// Returns a term with the part that `parts` leads to replaced.
fn with_part(
    term: &ExecutionCondition,
    parts: &[StorageProjection],
    replacement: ExecutionCondition,
) -> ExecutionCondition {
    let Some((part, rest)) = parts.split_first() else {
        return replacement;
    };

    let part_term = with_part(&part_of(term, *part), rest, replacement);

    ExecutionCondition::constructed(term.clone(), Arc::new([(*part, part_term)]))
}

/// Returns how a term names the part a step selects, or `None` when terms can't name it.
fn component(step: &PathStep) -> Option<StorageProjection> {
    let PathStep::Part(projection) = step else {
        return None;
    };

    Some(match projection {
        MirProjectionKind::Field(MirFieldReference::Struct(field)) => StorageProjection::ProductField(*field),
        MirProjectionKind::TupleField(ordinal) => StorageProjection::TupleElement(SymbolOrdinal::new(*ordinal)),
        MirProjectionKind::ElementFromStart(ordinal) => {
            StorageProjection::ElementFromStart(SymbolOrdinal::new(*ordinal))
        }
        MirProjectionKind::ActiveUnionPayloadField { variant, field } => {
            StorageProjection::ActiveUnionPayloadField { variant: *variant, field: *field }
        }
        MirProjectionKind::NullableValue => StorageProjection::NullableValue,
        MirProjectionKind::OwnedTarget => StorageProjection::OwnedTarget,
        MirProjectionKind::Field(MirFieldReference::UnionPayload(_))
        | MirProjectionKind::Variant(_)
        | MirProjectionKind::ActiveUnionPayloadElement { .. }
        | MirProjectionKind::OwnedStorage
        | MirProjectionKind::ElementFromEnd(_)
        | MirProjectionKind::Index(_)
        | MirProjectionKind::Slice { .. }
        | MirProjectionKind::Dereference => return None,
    })
}

/// Returns a constant as the solver reads it: a boolean as a truth value, anything else as a literal.
pub(super) fn constant_term(constants: &SemanticValueStore, value: ConstantValueId) -> ExecutionCondition {
    let value = constants.shared_constant_value_data(value);

    match value.kind() {
        ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
        _ => ExecutionCondition::new(ExecutionConditionKind::Literal(value)),
    }
}

/// Returns the move path that a term borrows, when the term is a borrow of one.
fn borrowed_path(term: &ExecutionCondition) -> Option<MovePathId> {
    match term.kind() {
        ExecutionConditionKind::BodyValue(BodyValueName::Borrow(path), _) => Some(*path),
        _ => None,
    }
}

fn value_id(unit: MirUnitId, index: usize) -> MirValueId {
    MirValueId::from_slot(unit, u32::try_from(index).expect("MIR value slots fit in u32"))
}

fn body_value(name: BodyValueName, ty: TypeId) -> ExecutionCondition {
    ExecutionCondition::new(ExecutionConditionKind::BodyValue(name, ty))
}

const fn binary(operator: MirBinaryOperator) -> Option<BoundOperator> {
    Some(match operator {
        MirBinaryOperator::Add => BoundOperator::Add,
        MirBinaryOperator::Subtract => BoundOperator::Subtract,
        MirBinaryOperator::Multiply => BoundOperator::Multiply,
        MirBinaryOperator::Exponentiate => BoundOperator::Exponentiate,
        MirBinaryOperator::Divide => BoundOperator::Divide,
        MirBinaryOperator::Remainder => BoundOperator::Remainder,
        MirBinaryOperator::Equal => BoundOperator::Equal,
        MirBinaryOperator::NotEqual => BoundOperator::NotEqual,
        MirBinaryOperator::LessThan => BoundOperator::Less,
        MirBinaryOperator::LessThanOrEqual => BoundOperator::LessEqual,
        MirBinaryOperator::GreaterThan => BoundOperator::Greater,
        MirBinaryOperator::GreaterThanOrEqual => BoundOperator::GreaterEqual,
        MirBinaryOperator::BitwiseAnd => BoundOperator::BitwiseAnd,
        MirBinaryOperator::BitwiseOr => BoundOperator::BitwiseOr,
        MirBinaryOperator::BitwiseXor => BoundOperator::BitwiseXor,
        MirBinaryOperator::ShiftLeft => BoundOperator::ShiftLeft,
        MirBinaryOperator::ShiftRight => BoundOperator::ShiftRight,
        MirBinaryOperator::RealExponentiate
        | MirBinaryOperator::ComplexMultiply
        | MirBinaryOperator::ComplexDivide
        | MirBinaryOperator::ComplexExponentiate => return None,
    })
}

const fn unary(operator: MirUnaryOperator) -> BoundOperator {
    match operator {
        MirUnaryOperator::Negate => BoundOperator::Subtract,
        MirUnaryOperator::Not => BoundOperator::LogicalNot,
        MirUnaryOperator::BitwiseNot => BoundOperator::BitwiseNot,
    }
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator;
    use bray_ir::{MirBinaryOperator, MirEdge, MirOperand, MirStorageKind, MirTerminatorKind};
    use bray_symbols::BorrowKind;

    use super::{BodyTerms, BodyValueName};
    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::test_support::{Body, RETURN, exact_path, goto};
    use crate::{ExecutionCondition, ExecutionConditionKind};

    #[test]
    fn a_write_at_a_run_time_index_forgets_the_element_at_each_fixed_position() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let index = body.storage(MirStorageKind::Parameter(1));
        let array = body.storage(MirStorageKind::Local);

        let (first, picked) = (body.element(&array, 0), body.index(&array, &index));

        let [entry, written] = [body.block(), body.block()];

        body.store(entry, &array, MirOperand::Copy(parameter.clone()));
        body.store(entry, &first, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(written));
        body.store(written, &picked, MirOperand::Copy(index));
        body.end(written, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);
        let stored = terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(parameter));

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(first.clone())),
            stored
        );

        // The write may have replaced the first element, so its old term no longer holds.
        assert_ne!(
            terms.operand_at(BodyLocation::Terminator(written), &MirOperand::Copy(first)),
            stored
        );

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(written), &MirOperand::Copy(picked)),
            ExecutionCondition::new(ExecutionConditionKind::Unknown)
        );
    }

    #[test]
    fn reads_of_an_unchanged_storage_share_one_term() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);

        let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

        let zero = body.constant(0);

        body.store(entry, &local, MirOperand::Copy(parameter));

        let positive = body.binary(
            entry,
            MirBinaryOperator::GreaterThan,
            MirOperand::Copy(local.clone()),
            zero.clone(),
        );

        body.end(
            entry,
            MirTerminatorKind::Branch {
                condition: MirOperand::Value(positive),
                then_edge: MirEdge::new(then, []),
                else_edge: MirEdge::new(otherwise, []),
            },
        );

        body.end(then, RETURN);
        body.end(otherwise, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);
        let read = terms.operand_at(BodyLocation::Terminator(then), &MirOperand::Copy(local));

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Value(positive)),
            ExecutionCondition::operation(
                BoundOperator::Greater,
                vec![
                    read,
                    terms.operand_at(BodyLocation::Terminator(entry), &zero)
                ]
            )
        );
    }

    #[test]
    fn a_store_gives_the_storage_the_stored_term_and_a_join_names_different_terms() {
        for same in [true, false] {
            let mut body = Body::new();

            let [first, second] = [
                body.storage(MirStorageKind::Parameter(0)),
                body.storage(MirStorageKind::Parameter(1)),
            ];

            let local = body.storage(MirStorageKind::Local);

            let [entry, left, right, join] = [body.block(), body.block(), body.block(), body.block()];

            body.end(
                entry,
                crate::body::test_support::branch(&first, MirEdge::new(left, []), MirEdge::new(right, [])),
            );

            body.store(left, &local, MirOperand::Copy(first.clone()));
            body.end(left, goto(join));

            body.store(
                right,
                &local,
                MirOperand::Copy(if same {
                    first.clone()
                } else {
                    second
                }),
            );

            body.end(right, goto(join));
            body.end(join, RETURN);

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);
            let joined = terms.operand_at(BodyLocation::Terminator(join), &MirOperand::Copy(local.clone()));

            let expected = if same {
                terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(first))
            } else {
                let path = exact_path(facts.move_paths(), &local);

                ExecutionCondition::new(ExecutionConditionKind::BodyValue(
                    BodyValueName::Joined(join, path),
                    facts.move_paths().ty(path),
                ))
            };

            assert_eq!(joined, expected);
        }
    }

    #[test]
    fn a_write_to_one_part_keeps_the_terms_of_the_others_and_shows_in_the_whole() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let other = body.storage(MirStorageKind::Parameter(1));
        let copy = body.storage(MirStorageKind::Local);

        let (first, second) = (body.part(&parameter, 0), body.part(&parameter, 1));

        let copied = body.part(&copy, 0);
        let entry = body.block();

        body.store(entry, &first, MirOperand::Copy(other.clone()));
        body.store(entry, &copy, MirOperand::Copy(parameter.clone()));
        body.store(entry, &copied, MirOperand::Copy(second.clone()));
        body.store(entry, &copied, MirOperand::Copy(first.clone()));
        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);

        let at_end =
            |place: &_| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(Clone::clone(place)));

        let at_entry = |place: &_| terms.operand_at_entry(&MirOperand::Copy(Clone::clone(place)));

        assert_eq!(at_end(&second), at_entry(&second));
        assert_eq!(at_end(&first), at_entry(&other));

        // The copy of the whole has the written part, and writing the same part there changes nothing.
        assert_eq!(at_end(&copied), at_entry(&other));
        assert_eq!(at_end(&copy), at_end(&parameter));
    }

    #[test]
    fn a_join_of_paths_that_write_one_part_keeps_the_terms_of_the_others() {
        // `then` writes the first part, also in a loop that ends where the paths meet.
        for looped in [false, true] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));
            let other = body.storage(MirStorageKind::Parameter(1));
            let sink = body.storage(MirStorageKind::Local);

            let (first, second) = (body.part(&parameter, 0), body.part(&parameter, 1));

            let [entry, then, join] = [body.block(), body.block(), body.block()];

            let to = |target| MirEdge::new(target, []);

            body.store(entry, &sink, MirOperand::Copy(second.clone()));

            if looped {
                body.end(entry, goto(join));
                body.end(join, crate::body::test_support::branch(&other, to(then), to(then)));
            } else {
                body.end(entry, crate::body::test_support::branch(&other, to(then), to(join)));
                body.end(join, RETURN);
            }

            body.store(then, &first, MirOperand::Copy(other.clone()));
            body.end(then, goto(join));

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);

            let at_join =
                |place: &_| terms.operand_at(BodyLocation::Terminator(join), &MirOperand::Copy(Clone::clone(place)));

            let at_entry = |place: &_| terms.operand_at_entry(&MirOperand::Copy(Clone::clone(place)));
            let path = exact_path(facts.move_paths(), &first);

            assert_eq!(at_join(&second), at_entry(&second));

            assert_eq!(
                at_join(&first),
                ExecutionCondition::new(ExecutionConditionKind::BodyValue(
                    BodyValueName::Joined(join, path),
                    facts.move_paths().ty(path),
                ))
            );
        }
    }

    #[test]
    fn a_write_behind_a_reference_renames_borrowed_storage_only() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [borrowed, kept, reference] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Mutable, &borrowed);

        body.store(entry, &reference, MirOperand::Value(borrow));
        body.store(entry, &body.deref(&reference), body.constant(1));
        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants, &|_| false);
        let at_end = |place| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(place));
        let original = at_end(parameter);

        assert_eq!(at_end(kept), original);

        assert_ne!(at_end(borrowed), original);
    }

    #[test]
    fn a_call_renames_what_may_hold_a_reference_and_keeps_the_rest() {
        for refers in [false, true] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));
            let entry = body.block();

            body.call(entry, []);
            body.end(entry, RETURN);

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let terms = BodyTerms::new(&unit, &facts, &constants, &|_| refers);
            let read = MirOperand::Copy(parameter);

            let kept = terms.operand_at(BodyLocation::Terminator(entry), &read) == terms.operand_at_entry(&read);

            assert_eq!(kept, !refers);
        }
    }
}
