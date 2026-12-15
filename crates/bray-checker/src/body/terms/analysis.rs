use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use bray_bound_tree::{BoundOperator, ConversionTarget, PatternOperation, StorageProjection};
use bray_ir::{
    MirBlockId, MirCall, MirCallTarget, MirCleanupPhase, MirEdge, MirImmediateValue, MirNullableQuery,
    MirNullableQueryKind, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect,
    MirPredicateReference, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind, MirSuccessor,
    MirTerminatorKind, MirUnit, MirUnitKey, MirValueId,
};
use bray_symbols::{ConstantTermId, ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData, TypeId};

use super::borrowing::Followed;
use super::names::{BodyValueName, absent, body_value, constant_term, slot, value_id};
use super::reach::{Reach, changes, stops_the_body};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::body::dense::DenseIndex;
use crate::body::facts::BodyFacts;
use crate::body::initialization::starts_initialized;
use crate::body::loans::{BodyLoans, is_behind_reference};
use crate::body::operators::{binary_operator, unary_operator};
use crate::body::parts::{
    component, element_of, overlay, part_of, pattern_component, step_component, with_elements, with_part,
};
use crate::body::paths::{MovePathId, PathReach};
use crate::execution_guarantees::{decode_condition, is_arithmetic};
use crate::{ExecutionCondition, ExecutionConditionKind};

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
    pub(super) storages: Box<[Option<ExecutionCondition>]>,
    pub(super) values: Box<[Option<ExecutionCondition>]>,
}

impl TermState {
    /// Returns the terms of the storages that the body has reached.
    pub(super) fn storages(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.storages.iter().flatten()
    }
}

/// What equal terms say about two values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reading {
    /// The values contain the same.
    Contents,
    /// They are one value with one owner. A copy is another value, and so is a constant each time the body uses it. A
    /// place that holds no value has the unknown term.
    Owners,
}

/// Finds the term of each storage read and value, so facts about one read apply to every read of the same value.
///
/// A storage keeps the term of what was last stored in it, and a write to one part replaces only that part of the term.
/// A write the check doesn't follow gives the part a new opaque name, and so does a point where paths that hold
/// different terms meet. The term of a value that holds a reference stands for what the reference reaches too. Other
/// code and writes behind references change only what the loans that they get can reach.
#[derive(Clone)]
pub struct TermAnalysis<'body> {
    reading: Reading,
    pub(super) unit: &'body MirUnit,
    pub(super) facts: &'body BodyFacts,
    pub(super) constants: &'body SemanticValueStore,
    conditions: &'body dyn Fn(&MirPredicateReference) -> Option<PredicateCondition>,
    pub(super) body: &'body BodyLoans<'body>,
    /// The storages that hold a reference through which the body borrows a place again.
    pub(super) reborrowed: Rc<HashSet<MovePathId>>,
    /// Found when the solver first needs it, because most bodies need no terms.
    reach: Rc<OnceCell<Reach>>,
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
        let reborrowed = unit
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::Borrow { place, .. } => {
                    Some(facts.move_paths().named(place.storage(), place.projections()))
                }
                _ => None,
            })
            .filter(|(_, projections)| is_behind_reference(projections))
            .map(|(storage, _)| facts.move_paths().root(storage))
            .collect();

        Self {
            reading: Reading::Contents,
            unit,
            facts,
            constants,
            conditions,
            body,
            reborrowed: Rc::new(reborrowed),
            reach: Rc::default(),
        }
    }

    /// Returns the analysis of the same body whose terms tell owners apart.
    pub(super) fn of_owners(&self) -> Self {
        Self { reading: Reading::Owners, ..self.clone() }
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
            MirOperand::Copy(place) => self
                .place(state, place)
                .map_or_else(ExecutionCondition::unknown, |term| self.copied(term, place.ty())),
            MirOperand::Move(place) => self.place(state, place).unwrap_or_else(ExecutionCondition::unknown),
            _ if self.reading == Reading::Owners => ExecutionCondition::unknown(),
            MirOperand::Constant { value, .. } => constant_term(self.constants, *value),
            MirOperand::Immediate { value: MirImmediateValue::Boolean(value), .. } => {
                ExecutionCondition::boolean(*value)
            }
            MirOperand::Immediate { value: MirImmediateValue::NullableAbsent, ty } => ExecutionCondition::new(
                ExecutionConditionKind::Literal(ConstantValueData::new(*ty, ConstantValueKind::NullableAbsent).into()),
            ),
            // A condition names a constant that depends on generic parameters in the same way.
            MirOperand::ConstantTerm { term, .. } => {
                decode_condition(self.constants, *term, &[]).expect("a checked constant belongs to this semantic store")
            }
            MirOperand::Immediate { .. } => ExecutionCondition::unknown(),
        }
    }

    /// Returns the term of a copy of a value. The copy of a reference or of a pointer to a place of the body still leads
    /// to the same place.
    fn copied(&self, term: ExecutionCondition, ty: TypeId) -> ExecutionCondition {
        let is_address = matches!(
            term.kind(),
            ExecutionConditionKind::BodyValue(BodyValueName::Address(_) | BodyValueName::ReborrowAddress(_), _)
        );

        if self.reading == Reading::Contents || is_address || self.holds_borrows_only(ty) {
            term
        } else {
            ExecutionCondition::unknown()
        }
    }

    /// Whether the values of a type are borrows, or nullables and tuples of them, so that only what they lead to has an
    /// owner.
    fn holds_borrows_only(&self, ty: TypeId) -> bool {
        match self.constants.type_data(ty) {
            TypeData::Borrow { .. } => true,
            TypeData::Nullable(held) => self.holds_borrows_only(*held),
            TypeData::Tuple(elements) => elements.iter().all(|element| self.holds_borrows_only(*element)),
            _ => false,
        }
    }

    /// Returns what a place holds, when terms can name it. The term of a reference stands for what it reaches. The body
    /// need not name the place itself, as when a part of a value ends with the rest of it.
    pub(super) fn place(&self, state: &TermState, place: &MirPlace) -> Option<ExecutionCondition> {
        self.place_through(state, place, &mut Followed::new())
    }

    pub(super) fn place_through(
        &self,
        state: &TermState,
        place: &MirPlace,
        followed: &mut Followed,
    ) -> Option<ExecutionCondition> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(place.storage(), place.projections());

        projections
            .iter()
            .try_fold(self.part(state, paths.root(storage), &[]), |held, projection| {
                match projection.kind() {
                    // A raw pointer says nothing about what it addresses.
                    MirProjectionKind::Dereference => {
                        matches!(self.constants.type_data(projection.source_type()), TypeData::Borrow { .. })
                            .then(|| self.follow(state, held, followed))
                    }
                    MirProjectionKind::Index(index) => {
                        let held = self.without_inner_borrows(state, held);

                        Some(element_of(&held, self.operand(state, index)))
                    }
                    projection => Some(part_of(&held, component(projection)?)),
                }
            })
    }

    pub(super) fn opaque_value(&self, value: MirValueId) -> ExecutionCondition {
        body_value(BodyValueName::Value(value), self.value_type(value))
    }

    pub(super) fn value_type(&self, value: MirValueId) -> TypeId {
        self.unit
            .value(value)
            .unwrap_or_else(|| panic!("{value:?} belongs to its body"))
            .ty()
    }

    pub(super) fn path_value(&self, name: BodyValueName, path: MovePathId) -> ExecutionCondition {
        body_value(name, self.facts.move_paths().ty(path))
    }

    fn result(
        &self,
        state: &TermState,
        id: MirOperationId,
        operation: &MirOperation,
        result: MirValueId,
    ) -> ExecutionCondition {
        let term = match operation.kind() {
            // A number that a running body calculates may not fit its type, so it has a name of its own.
            MirOperationKind::Binary { .. } | MirOperationKind::Unary { .. } if self.reading == Reading::Contents => {
                self.applied(state, operation)
                    .filter(|(operator, _)| !is_arithmetic(*operator) || calculates_exactly(self.unit))
                    .map(|(_, term)| term)
            }
            MirOperationKind::Convert { operand, conversion } => match conversion.target() {
                ConversionTarget::Identity | ConversionTarget::CallableContract => Some(self.operand(state, operand)),
                ConversionTarget::NullablePresent => Some(self.present(state, operand, result)),
                _ => None,
            },
            MirOperationKind::Construct(construction) => self.constructed(state, construction, result),
            MirOperationKind::Aggregate(aggregate) => self.aggregate(state, aggregate, result),
            MirOperationKind::Borrow { place, .. } => self.borrow(state, id, place, result),
            MirOperationKind::PatternProjection {
                subject,
                projection,
                operation: operation @ (PatternOperation::Observe | PatternOperation::Consume | PatternOperation::Copy),
            } if !self.is_borrow(subject) => pattern_component(*projection)
                .map(|part| part_of(&self.operand(state, subject), part))
                .map(|term| match operation {
                    PatternOperation::Copy => self.copied(term, self.value_type(result)),
                    _ => term,
                }),
            MirOperationKind::Memory(memory) => self.address(state, memory, result),
            MirOperationKind::Call(call) if self.reading == Reading::Contents => self.predicate(state, call),
            MirOperationKind::NullableQuery(query) if self.reading == Reading::Contents => {
                Some(self.nullable_state(state, query))
            }
            _ => None,
        };

        term.filter(|term| !term.is_unknown())
            .unwrap_or_else(|| self.opaque_value(result))
    }

    /// Returns whether a nullable value is present or absent, as a comparison of what it holds with `none`.
    fn nullable_state(&self, state: &TermState, query: &MirNullableQuery) -> ExecutionCondition {
        let held = self.observed(state, self.operand(state, query.operand()));

        let operator = match query.kind() {
            MirNullableQueryKind::IsAbsent => BoundOperator::Equal,
            MirNullableQueryKind::IsPresent => BoundOperator::NotEqual,
        };

        ExecutionCondition::operation(operator, vec![held, absent(self.constants, query.nullable_type())])
    }

    /// Returns the operator that an operation applies, and what it gives for what the operands hold, with exact integers.
    pub(super) fn applied(
        &self,
        state: &TermState,
        operation: &MirOperation,
    ) -> Option<(BoundOperator, ExecutionCondition)> {
        let (operator, operands) = match operation.kind() {
            MirOperationKind::Binary { operator, left, right } => (binary_operator(*operator)?, vec![left, right]),
            MirOperationKind::Unary { operator, operand } => (unary_operator(*operator), vec![operand]),
            _ => return None,
        };

        let operands = operands
            .into_iter()
            .map(|operand| self.without_inner_borrows(state, self.operand(state, operand)))
            .collect();

        Some((operator, ExecutionCondition::operation(operator, operands)))
    }

    /// Returns the condition that a predicate call evaluates, over what its arguments hold.
    fn predicate(&self, state: &TermState, call: &MirCall) -> Option<ExecutionCondition> {
        let MirCallTarget::Predicate(reference) = call.target() else {
            return None;
        };

        let predicate = (self.conditions)(reference)?;

        let mut arguments = call
            .arguments()
            .iter()
            .map(|argument| {
                (
                    call.input_position(argument),
                    self.observed(state, self.operand(state, argument.value())),
                )
            })
            .collect::<Vec<_>>();

        arguments.sort_by_key(|(position, _)| *position);

        let inputs = predicate
            .inputs
            .iter()
            .map(|position| position.map_or_else(ExecutionCondition::unknown, |position| arguments[position].1.clone()))
            .collect::<Vec<_>>();

        let condition = decode_condition(self.constants, predicate.condition, &inputs)
            .expect("a checked contract condition belongs to the body's semantic store");

        Some(condition)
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

        // A value without a name gets one, because facts hold only of values with a name.
        let term = term.filter(|_| named == path).and_then(|term| {
            if parts.is_empty() && self.reborrowed_root(term) != Some(root) {
                return (!term.is_unknown()).then(|| term.clone());
            }

            self.contents(state, term.clone())
        });

        let term = term.unwrap_or_else(|| self.path_value(BodyValueName::Written(location, named), named));

        self.settle(state, root);

        self.replace(state, root, &parts, term);
    }

    /// Leaves no value in a place. The body doesn't read the place before it stores another value there, so the term can
    /// stay, and it still says what the references in an input reach. Only for owners does a term say that there is a
    /// value, apart from those inputs.
    fn empty(&self, state: &mut TermState, path: MovePathId) {
        let (root, named, parts) = self.parts(path);

        if self.reading == Reading::Owners && named == path && !self.leads_outside(path) {
            self.settle(state, root);
            self.replace(state, root, &parts, ExecutionCondition::unknown());
        }
    }

    /// Whether a path is a whole input of the body with a reference in it, which leads to something of the caller.
    pub(super) fn leads_outside(&self, path: MovePathId) -> bool {
        let paths = self.facts.move_paths();

        // The whole storages are the first paths.
        let is_input = self.unit.storages().get(path.index()).is_some_and(|storage| {
            matches!(
                storage.kind(),
                MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_)
            )
        });

        is_input && self.body.loans.carries_borrows(paths.ty(path))
    }

    fn runs_other_code(&self, location: BodyLocation) -> bool {
        match location {
            BodyLocation::Operation(operation) => !self.reach().other_code(operation).is_nothing(),
            BodyLocation::Terminator(_) => false,
        }
    }

    /// Leaves no value in the storages whose scope ends in a block at a position that `is_at` accepts, given the position
    /// and the number of operations in the block. A scope that ends after the last one ends on the way out, because the
    /// terminator can still move a value out of it.
    fn end_scopes(&self, state: &mut TermState, block: MirBlockId, is_at: impl Fn(usize, &[MirOperationId]) -> bool) {
        let ends = self.unit.scope_ends(block);

        if self.reading == Reading::Contents || ends.is_empty() {
            return;
        }

        let operations = self
            .unit
            .block(block)
            .expect("a scope ends in a block of its body")
            .operations();

        for storage in ends
            .iter()
            .filter(|end| is_at(end.position(), operations))
            .flat_map(|end| end.storages())
        {
            let root = self.facts.move_paths().root(*storage);

            self.empty(state, root);
        }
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
    /// name, and the parts on which both agree keep their terms. A place that only some paths leave a value in gets a new
    /// name too, which names that value where there is one.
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

        // Two paths can leave a slice other elements, but they don't change its length.
        if base == incoming_base && self.reaches_slice(path) {
            return with_elements(base, joined);
        }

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

    /// Returns the operator whose result a block receives in a parameter, where the paths around its right operand meet.
    /// The branch on the left operand leads there with that operand, and it comes before the path of the right one.
    fn short_circuit(&self, block: MirBlockId, parameter: MirValueId) -> Option<BoundOperator> {
        let branch = self.unit.block(self.facts.immediate_dominator(block)?)?;

        let MirTerminatorKind::Branch { condition, then_edge, else_edge } = branch.terminator().kind() else {
            return None;
        };

        let decides = |edge: &MirEdge| edge.target() == block && edge.arguments() == std::slice::from_ref(condition);

        let operator = match (decides(then_edge), decides(else_edge)) {
            (true, false) => BoundOperator::LogicalOr,
            (false, true) => BoundOperator::LogicalAnd,
            _ => return None,
        };

        let receives = matches!(self.unit.block(block)?.parameters(), [only] if *only == parameter);

        (receives && self.facts.entry_count(block) == 2).then_some(operator)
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
                writes.push((storage, projections.to_vec(), effect));
            }
        });

        let paths = self.facts.move_paths();

        for (storage, projections, effect) in writes {
            let replaces = matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign);
            let mut reached = Vec::new();

            // A write that may reach a path, such as another element of the same array, leaves it a value the body
            // doesn't know.
            if !paths.reach(storage, &projections, |path, reach| reached.push((path, reach))) {
                self.write_behind(state, location, storage, &projections, stored.filter(|_| replaces));

                continue;
            }

            // The term of an array already says what its element at a fixed position holds, so an exact write leaves
            // nothing to say about any element.
            if let Some((path, _)) = reached.iter().find(|(_, reach)| *reach == PathReach::Exactly) {
                if matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End) {
                    // The code that ends an input may change what its references reach, which the caller still sees.
                    if effect == MirPlaceEffect::End
                        && self.leads_outside(self.parts(*path).0)
                        && self.runs_other_code(location)
                    {
                        self.store(state, location, *path, None);
                    } else {
                        self.empty(state, *path);
                    }
                } else {
                    self.store(state, location, *path, stored.filter(|_| replaces));
                }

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

        for (storage, data) in self.unit.storages_with_ids() {
            let path = self.facts.move_paths().root(storage);

            state.storages[path.index()] =
                Some(if self.reading == Reading::Contents || starts_initialized(data.kind()) {
                    self.path_value(BodyValueName::Entry(path), path)
                } else {
                    ExecutionCondition::unknown()
                });
        }

        state
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        let location = BodyLocation::Operation(id);
        let result = operation.result().map(|result| self.result(state, id, operation, result));

        let stored = match operation.kind() {
            MirOperationKind::Store { value, .. } => Some(self.operand(state, value)),
            _ => None,
        };

        let raw_write = self.raw_write(state, operation.kind());

        // Cancelling the tasks a value holds changes nothing that a term names, such as whether the value is `none`.
        let cancels = matches!(
            operation.kind(),
            MirOperationKind::Cleanup { phase: MirCleanupPhase::TaskCancellation, .. }
        );

        if !cancels {
            self.apply_effects(state, location, stored.as_ref(), |visit| {
                operation.kind().for_each_place_effect(visit)
            });
        }

        if self.reach().changes_exposed(id) {
            self.rename_reached(state, location);
        } else if !self.reach().other_code(id).is_nothing() {
            self.rename_borrowed(state, location);
        }

        if let Some((place, stored)) = raw_write {
            self.write_behind(state, location, place.storage(), place.projections(), Some(&stored));
        }

        if let (Some(value), Some(term)) = (operation.result(), result) {
            state.values[slot(value.slot())] = Some(term);
        }

        self.end_scopes(state, self.facts.block(location), |position, operations| {
            position < operations.len() && position > 0 && operations[position - 1] == id
        });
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

        self.end_scopes(state, block, |position, operations| position == operations.len());

        let target = self
            .unit
            .block(successor.target())
            .unwrap_or_else(|| panic!("successor {:?} belongs to its body", successor.target()));

        for (parameter, term) in target.parameters().iter().zip(arguments) {
            state.values[slot(parameter.slot())] = Some(term);
        }

        self.end_scopes(state, successor.target(), |position, operations| {
            position == 0 && !operations.is_empty()
        });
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

            changed |= join_term(term, incoming.as_ref(), |left, right| {
                self.short_circuit(block, value)
                    .map(|operator| ExecutionCondition::operation(operator, vec![left.clone(), right.clone()]))
                    .filter(|term| !term.contains_unknown())
                    .unwrap_or_else(|| self.opaque_value(value))
            });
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

/// Whether a unit calculates with exact integers, because it only runs in the compiler.
pub(in crate::body) fn calculates_exactly(unit: &MirUnit) -> bool {
    matches!(unit.key(), MirUnitKey::Bound(key) if !key.kind().uses_machine_arithmetic())
}
