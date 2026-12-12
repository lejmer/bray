use bray_bound_tree::BoundOperator;
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlaceEffect,
    MirProjection, MirStorageId, MirStorageKind, MirSuccessor, MirTerminatorKind, MirUnaryOperator, MirUnit,
    MirValueId,
};
use bray_symbols::{SemanticValueStore, TypeId};

use super::dataflow::{BodyLocation, ForwardAnalysis, ForwardResults, solve_forward};
use super::dense::DenseIndex;
use super::facts::BodyFacts;
use super::paths::{MovePathId, PathReach};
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
}

/// The term of each move path and value at one point of a body. `None` marks a point no path reached yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermState {
    paths: Box<[Option<ExecutionCondition>]>,
    values: Box<[Option<ExecutionCondition>]>,
}

/// Finds the term of each storage read and value, so facts about one read apply to every read of the same value.
///
/// A move path keeps the term of what was last stored in it. A write the check doesn't follow gives the path a new
/// opaque name, and so does a point where paths that hold different terms meet. Storage that the body borrows, and
/// statics, can change through references and calls, so a write behind a reference or a call renames all of it.
pub struct TermAnalysis<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    constants: &'body SemanticValueStore,
    escaped: Box<[MirStorageId]>,
}

impl<'body> TermAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub fn new(unit: &'body MirUnit, facts: &'body BodyFacts, constants: &'body SemanticValueStore) -> Self {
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

        Self {
            unit,
            facts,
            constants,
            escaped: escaped.into_boxed_slice(),
        }
    }

    /// Returns the term of an operand in a state.
    pub fn operand(&self, state: &TermState, operand: &MirOperand) -> ExecutionCondition {
        match operand {
            MirOperand::Value(value) => state.values[slot(value.slot())]
                .clone()
                .unwrap_or_else(|| self.opaque_value(*value)),
            MirOperand::Constant { value, .. } => ExecutionCondition::new(ExecutionConditionKind::Literal(
                self.constants.shared_constant_value_data(*value),
            )),
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                match self.facts.move_paths().exact(place.storage(), place.projections()) {
                    Some(path) => state.paths[path.index()]
                        .clone()
                        .unwrap_or_else(|| panic!("read of {path:?} happens where the body reaches")),
                    None => ExecutionCondition::new(ExecutionConditionKind::Unknown),
                }
            }
            MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {
                ExecutionCondition::new(ExecutionConditionKind::Unknown)
            }
        }
    }

    fn opaque_value(&self, value: MirValueId) -> ExecutionCondition {
        let ty = self
            .unit
            .value(value)
            .unwrap_or_else(|| panic!("{value:?} belongs to its body"))
            .ty();

        body_value(BodyValueName::Value(value), ty)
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
            _ => None,
        };

        term.unwrap_or_else(|| self.opaque_value(result))
    }

    /// Gives a path `term` and renames everything around and inside it.
    fn store(&self, state: &mut TermState, location: BodyLocation, path: MovePathId, term: ExecutionCondition) {
        self.rename(state, location, path);

        state.paths[path.index()] = Some(term);
    }

    /// Renames a path, the paths inside it and the paths around it.
    fn rename(&self, state: &mut TermState, location: BodyLocation, path: MovePathId) {
        let paths = self.facts.move_paths();

        paths.for_each_in(path, |inside| {
            state.paths[inside.index()] = Some(self.path_value(BodyValueName::Written(location, inside), inside));
        });

        let mut around = paths.parent(path);

        while let Some(parent) = around {
            state.paths[parent.index()] = Some(self.path_value(BodyValueName::Written(location, parent), parent));
            around = paths.parent(parent);
        }
    }

    fn rename_escaped(&self, state: &mut TermState, location: BodyLocation) {
        for storage in &self.escaped {
            self.rename(state, location, self.facts.move_paths().root(*storage));
        }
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
                self.rename_escaped(state, location);

                continue;
            }

            for (path, reach) in reached {
                match (reach, stored.filter(|_| replaces)) {
                    (PathReach::Exactly, Some(term)) => self.store(state, location, path, term.clone()),
                    _ => self.rename(state, location, path),
                }
            }
        }
    }
}

impl ForwardAnalysis for TermAnalysis<'_> {
    type State = TermState;

    fn unreached(&self) -> Self::State {
        TermState {
            paths: vec![None; self.facts.move_paths().len()].into_boxed_slice(),
            values: vec![None; self.unit.values().len()].into_boxed_slice(),
        }
    }

    fn entry(&self) -> Self::State {
        let mut state = self.unreached();

        for (index, term) in state.paths.iter_mut().enumerate() {
            let path = MovePathId::from_index(index);

            *term = Some(self.path_value(BodyValueName::Entry(path), path));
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

        if matches!(operation.kind(), MirOperationKind::Call(_)) {
            self.rename_escaped(state, location);
        }

        if let (Some(value), Some(term)) = (operation.result(), result) {
            state.values[slot(value.slot())] = Some(term);
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, terminator: &MirTerminatorKind) {
        self.apply_effects(state, BodyLocation::Terminator(block), None, |visit| {
            terminator.for_each_place_effect(visit);
        });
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

        for (index, (term, incoming)) in state.paths.iter_mut().zip(&incoming.paths).enumerate() {
            let path = MovePathId::from_index(index);

            changed |= join_term(term, incoming.as_ref(), || {
                self.path_value(BodyValueName::Joined(block, path), path)
            });
        }

        for (index, (term, incoming)) in state.values.iter_mut().zip(&incoming.values).enumerate() {
            let value = MirValueId::from_slot(block.unit(), u32::try_from(index).expect("MIR value slots fit in u32"));

            changed |= join_term(term, incoming.as_ref(), || self.opaque_value(value));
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
    /// Solves the terms of one body.
    pub fn new(unit: &'body MirUnit, facts: &'body BodyFacts, constants: &'body SemanticValueStore) -> Self {
        let analysis = TermAnalysis::new(unit, facts, constants);
        let results = solve_forward(unit, facts, &analysis);

        Self { analysis, results }
    }

    /// Returns the term of a value an operation other than arithmetic or a comparison defines.
    pub fn value(&self, value: MirValueId) -> ExecutionCondition {
        self.analysis.opaque_value(value)
    }

    /// Returns the term of an operand read at a location.
    pub fn operand_at(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        let block = self.analysis.facts.block(location);

        let mut term = None;

        self.results.replay(&self.analysis, self.analysis.unit, block, |at, state| {
            if at == location {
                term = Some(self.analysis.operand(state, operand));
            }
        });

        term.unwrap_or_else(|| panic!("{location:?} lies in its block"))
    }
}

/// Joins one term and returns whether it changed. Different terms meet as the joined name.
fn join_term(
    term: &mut Option<ExecutionCondition>,
    incoming: Option<&ExecutionCondition>,
    joined: impl FnOnce() -> ExecutionCondition,
) -> bool {
    match (term.as_ref(), incoming) {
        (_, None) => false,
        (None, Some(incoming)) => {
            *term = Some(incoming.clone());

            true
        }
        (Some(current), Some(incoming)) if current == incoming => false,
        (Some(current), Some(_)) => {
            let joined = joined();

            if *current == joined {
                false
            } else {
                *term = Some(joined);

                true
            }
        }
    }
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
        let terms = BodyTerms::new(&unit, &facts, &constants);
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
        let terms = BodyTerms::new(&unit, &facts, &constants);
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
            let terms = BodyTerms::new(&unit, &facts, &constants);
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
        let terms = BodyTerms::new(&unit, &facts, &constants);
        let at_end = |place| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(place));
        let original = at_end(parameter);

        assert_eq!(at_end(kept), original);

        assert_ne!(at_end(borrowed), original);
    }
}
