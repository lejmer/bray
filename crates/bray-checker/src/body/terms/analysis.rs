use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirBlockId, MirCall, MirCallTarget, MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind,
    MirPlace, MirPlaceEffect, MirPredicateReference, MirProjection, MirProjectionKind, MirStorageId, MirSuccessor,
    MirTerminatorKind, MirUnit, MirUnitId, MirValueId,
};
use bray_symbols::{
    BorrowKind, ConstantTermId, ConstantValueId, ConstantValueKind, SemanticValueStore, TypeData, TypeId,
};

use super::reach::{Reach, changes, runs_other_code, stops_the_body};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::body::dense::DenseIndex;
use crate::body::facts::BodyFacts;
use crate::body::loans::BodyLoans;
use crate::body::operators::{binary_operator, unary_operator};
use crate::body::parts::{components, overlay, part_of, step_component, with_part};
use crate::body::paths::{MovePathId, PathReach};
use crate::execution_guarantees::decode_condition;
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

/// What a predicate helper evaluates, over the arguments of its call.
#[derive(Clone, Debug)]
pub struct PredicateCondition {
    /// The condition, over the inputs of its contract.
    pub condition: ConstantTermId,
    /// The position of the call's argument for each input of the contract, with the result of a postcondition last. The
    /// helper takes no argument for an input that the condition doesn't read.
    pub inputs: Arc<[Option<usize>]>,
}

/// The term of each storage and value at one point of a body. `None` marks a point no path reached yet.
///
/// The term of a storage also says what its parts hold, so a fact about a whole value and a fact about one of its parts
/// speak of the same value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermState {
    storages: Box<[Option<ExecutionCondition>]>,
    pub(super) values: Box<[Option<ExecutionCondition>]>,
}

/// Finds the term of each storage read and value, so facts about one read apply to every read of the same value.
///
/// A storage keeps the term of what was last stored in it, and a write to one part replaces only that part of the term.
/// A write the check doesn't follow gives the part a new opaque name, and so does a point where paths that hold
/// different terms meet. The term of a value that holds a reference stands for what the reference reaches too. Other
/// code and writes behind references change only what the loans that they get can reach.
pub struct TermAnalysis<'body> {
    pub(super) unit: &'body MirUnit,
    pub(super) facts: &'body BodyFacts,
    pub(super) constants: &'body SemanticValueStore,
    conditions: &'body dyn Fn(&MirPredicateReference) -> Option<PredicateCondition>,
    pub(super) body: &'body BodyLoans<'body>,
    /// Found when the solver first needs it, because most bodies need no terms.
    reach: OnceCell<Reach>,
}

impl<'body> TermAnalysis<'body> {
    /// Prepares the analysis of one body, given its loans. `conditions` says what a predicate evaluates, where a proof
    /// can read it.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        constants: &'body SemanticValueStore,
        body: &'body BodyLoans<'body>,
        conditions: &'body dyn Fn(&MirPredicateReference) -> Option<PredicateCondition>,
    ) -> Self {
        Self {
            unit,
            facts,
            constants,
            conditions,
            body,
            reach: OnceCell::new(),
        }
    }

    pub(super) fn reach(&self) -> &Reach {
        self.reach.get_or_init(|| Reach::new(self.unit, self.facts, self.body))
    }

    /// Returns the term of an operand in a state.
    pub fn operand(&self, state: &TermState, operand: &MirOperand) -> ExecutionCondition {
        match operand {
            MirOperand::Value(value) => state.values[slot(value.slot())]
                .clone()
                .unwrap_or_else(|| self.opaque_value(*value)),
            MirOperand::Constant { value, .. } => constant_term(self.constants, *value),
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                self.place(state, place).unwrap_or_else(ExecutionCondition::unknown)
            }
            MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {
                ExecutionCondition::new(ExecutionConditionKind::Unknown)
            }
        }
    }

    /// Returns what a place holds, when terms can name it. The term of a reference stands for what it reaches. The body
    /// need not name the place itself, as when a part of a value ends with the rest of it.
    fn place(&self, state: &TermState, place: &MirPlace) -> Option<ExecutionCondition> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(place.storage(), place.projections());

        let reference = projections
            .iter()
            .position(|projection| *projection.kind() == MirProjectionKind::Dereference)
            .unwrap_or(projections.len());

        let (inside, behind) = projections.split_at(reference);

        let held = self.part(state, paths.root(storage), &components(inside)?);

        let Some((dereference, behind)) = behind.split_first() else {
            return Some(held);
        };

        // A raw pointer says nothing about what it addresses.
        if !matches!(self.constants.type_data(dereference.source_type()), TypeData::Borrow { .. }) {
            return None;
        }

        let behind = components(behind)?;

        Some(
            behind
                .iter()
                .fold(self.observed(state, held), |term, part| part_of(&term, *part)),
        )
    }

    pub(super) fn opaque_value(&self, value: MirValueId) -> ExecutionCondition {
        body_value(BodyValueName::Value(value), self.value_type(value))
    }

    fn value_type(&self, value: MirValueId) -> TypeId {
        self.unit
            .value(value)
            .unwrap_or_else(|| panic!("{value:?} belongs to its body"))
            .ty()
    }

    pub(super) fn path_value(&self, name: BodyValueName, path: MovePathId) -> ExecutionCondition {
        body_value(name, self.facts.move_paths().ty(path))
    }

    fn result(&self, state: &TermState, operation: &MirOperation, result: MirValueId) -> ExecutionCondition {
        let term = match operation.kind() {
            MirOperationKind::Binary { operator, left, right } => binary_operator(*operator).map(|operator| {
                ExecutionCondition::operation(operator, vec![self.operand(state, left), self.operand(state, right)])
            }),
            MirOperationKind::Unary { operator, operand } => Some(ExecutionCondition::operation(
                unary_operator(*operator),
                vec![self.operand(state, operand)],
            )),
            MirOperationKind::Borrow { place, .. } => self.borrow(state, place, result),
            MirOperationKind::Memory(memory) => self.address(state, memory, result),
            MirOperationKind::Call(call) => self.predicate(state, call),
            _ => None,
        };

        term.unwrap_or_else(|| self.opaque_value(result))
    }

    /// Returns the term of a borrow of a place that terms can name. A raw pointer to the place isn't a borrow of it. The
    /// borrow of a place behind another reference reaches what that reference does.
    fn borrow(&self, state: &TermState, place: &MirPlace, result: MirValueId) -> Option<ExecutionCondition> {
        let ty = self.value_type(result);

        if !matches!(self.constants.type_data(ty), TypeData::Borrow { .. }) {
            return None;
        }

        match self.facts.move_paths().exact(place.storage(), place.projections()) {
            Some(path) => Some(body_value(BodyValueName::Borrow(path), ty)),
            None => self.place(state, place),
        }
    }

    /// Returns the condition that a predicate call evaluates, over what its arguments hold.
    fn predicate(&self, state: &TermState, call: &MirCall) -> Option<ExecutionCondition> {
        let MirCallTarget::Predicate(reference) = call.target() else {
            return None;
        };

        let predicate = (self.conditions)(reference)?;

        let arguments = call
            .arguments()
            .iter()
            .map(|argument| self.observed(state, self.operand(state, argument.value())))
            .collect::<Vec<_>>();

        let inputs = predicate
            .inputs
            .iter()
            .map(|position| position.map_or_else(ExecutionCondition::unknown, |position| arguments[position].clone()))
            .collect::<Vec<_>>();

        let condition = decode_condition(self.constants, predicate.condition, &inputs)
            .expect("a checked contract condition belongs to the body's semantic store");

        Some(condition)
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

    /// Whether code that gets an operand can change what a reference in it reaches.
    pub(super) fn refers(&self, operand: &MirOperand) -> bool {
        let ty = match operand {
            MirOperand::Value(value) => self.value_type(*value),
            operand => operand.explicit_type().expect("only a value keeps its type elsewhere"),
        };

        !matches!(self.constants.type_data(ty), TypeData::Borrow { kind: BorrowKind::Shared, .. })
            && self.body.loans.carries_borrows(ty)
    }

    /// Returns what a path holds: the part of its storage's term.
    pub(super) fn read(&self, state: &TermState, path: MovePathId) -> ExecutionCondition {
        let (root, named, parts) = self.parts(path);

        if named != path {
            return ExecutionCondition::unknown();
        }

        self.part(state, root, &parts)
    }

    /// Returns the part of a storage's term that `parts` leads to.
    pub(super) fn part(&self, state: &TermState, root: MovePathId, parts: &[StorageProjection]) -> ExecutionCondition {
        let term = state.storages[root.index()]
            .as_ref()
            .unwrap_or_else(|| panic!("read of {root:?} happens where the body reaches"));

        parts.iter().fold(term.clone(), |term, part| part_of(&term, *part))
    }

    /// Replaces the part of a storage's term that `parts` leads to.
    pub(super) fn replace(
        &self,
        state: &mut TermState,
        root: MovePathId,
        parts: &[StorageProjection],
        term: ExecutionCondition,
    ) {
        let storage = state.storages[root.index()]
            .as_mut()
            .unwrap_or_else(|| panic!("write of {root:?} happens where the body reaches"));

        *storage = with_part(storage, parts, term);
    }

    /// Replaces what a path holds, and nothing beside it. A write to a part that terms can't name renames the innermost
    /// part around it.
    pub(super) fn store(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        path: MovePathId,
        term: Option<&ExecutionCondition>,
    ) {
        let (root, named, parts) = self.parts(path);

        // A part that holds a borrow gets a name of its own, so a term never hides a borrow inside it. So does a value
        // that has none, because facts hold only of values with a name.
        let follows = |term: &&ExecutionCondition| {
            named == path && !term.is_unknown() && (parts.is_empty() || borrowed_path(term).is_none())
        };

        let term = match term.filter(follows) {
            Some(term) => term.clone(),
            None => self.path_value(BodyValueName::Written(location, named), named),
        };

        self.replace(state, root, &parts, term);
    }

    /// Returns the storage around a path, the innermost path around it that terms can name, which is the path itself
    /// when they can name it, and the parts that lead from the storage to that path.
    pub(super) fn parts(&self, path: MovePathId) -> (MovePathId, MovePathId, Vec<StorageProjection>) {
        let paths = self.facts.move_paths();
        let mut route = vec![path];

        while let Some(parent) = paths.parent(*route.last().expect("the route starts with the path")) {
            route.push(parent);
        }

        let root = route.pop().expect("the route ends at a storage");
        let mut named = root;
        let mut parts = Vec::with_capacity(route.len());

        for path in route.into_iter().rev() {
            let Some(part) = paths.step(path).and_then(step_component) else {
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
            .filter_map(|child| Some((step_component(paths.step(*child)?)?, *child)))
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

    /// Returns what a contract says of an input with a term: what the input holds, or for a borrow, what the borrowed
    /// place holds in `state`.
    pub(super) fn observed(&self, state: &TermState, mut term: ExecutionCondition) -> ExecutionCondition {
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
            if changes(effect) {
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
                self.rename_behind(state, location, storage, &projections);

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
            self.rename_reached(state, location);
        }

        if let (Some(value), Some(term)) = (operation.result(), result) {
            state.values[slot(value.slot())] = Some(term);
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, terminator: &MirTerminatorKind) {
        self.apply_effects(state, BodyLocation::Terminator(block), None, |visit| {
            terminator.for_each_place_effect(visit);
        });

        if stops_the_body(terminator) {
            self.rename_reached(state, BodyLocation::Terminator(block));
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
        // The only way into a block decides its state. An earlier state from there is out of date, not another path.
        if self.facts.has_one_entry(block) {
            let changed = state != incoming;

            state.clone_from(incoming);

            return changed;
        }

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

/// Returns a constant as the solver reads it: a boolean as a truth value, anything else as a literal.
pub(in crate::body) fn constant_term(constants: &SemanticValueStore, value: ConstantValueId) -> ExecutionCondition {
    let value = constants.shared_constant_value_data(value);

    match value.kind() {
        ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
        _ => ExecutionCondition::new(ExecutionConditionKind::Literal(value)),
    }
}

/// Returns the move path that a term borrows, when the term is a borrow of one.
pub(super) fn borrowed_path(term: &ExecutionCondition) -> Option<MovePathId> {
    match term.kind() {
        ExecutionConditionKind::BodyValue(BodyValueName::Borrow(path), _) => Some(*path),
        _ => None,
    }
}

pub(in crate::body) fn value_id(unit: MirUnitId, index: usize) -> MirValueId {
    MirValueId::from_slot(unit, u32::try_from(index).expect("MIR value slots fit in u32"))
}

fn body_value(name: BodyValueName, ty: TypeId) -> ExecutionCondition {
    ExecutionCondition::new(ExecutionConditionKind::BodyValue(name, ty))
}

pub(super) fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
