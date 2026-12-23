use bray_ir::{MirImmediateValue, MirOperand, MirPlace, MirProjectionKind};
use bray_symbols::{ConstantValueData, ConstantValueKind, TypeData};

use super::analysis::{Reading, TermAnalysis, TermState};
use super::borrowing::Followed;
use super::names::{constant_term, slot};
use crate::body::parts::component;
use crate::execution_guarantees::decode_condition;
use crate::execution_guarantees::parts::part_of;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TermAnalysis<'_> {
    /// Returns the term of an operand in a state.
    pub fn operand(&self, state: &TermState, operand: &MirOperand) -> ExecutionCondition {
        match operand {
            MirOperand::Value(value) => {
                let term = state.values[slot(value.slot())]
                    .clone()
                    .unwrap_or_else(|| self.opaque_value(*value));

                let ty = self.unit.value(*value).expect("a value belongs to its body").ty();

                self.without_storage(ty, term)
            }
            MirOperand::Copy(place) => self
                .place(state, place)
                .map_or_else(ExecutionCondition::unknown, |term| self.copied(term, place.ty())),
            MirOperand::Move(place) => self.place(state, place).map_or_else(ExecutionCondition::unknown, |term| {
                self.moved_input(place, &term)
                    .unwrap_or_else(|| self.without_storage(place.ty(), term))
            }),
            _ if self.reading != Reading::Contents => ExecutionCondition::unknown(),
            constant => self.constant(constant),
        }
    }

    /// Returns what the value of an index is. An index says which element it is by what it contains, also where terms
    /// tell owners apart.
    pub(super) fn index(&self, state: &TermState, operand: &MirOperand) -> ExecutionCondition {
        match (self.reading, operand) {
            (Reading::Contents, _) => self.operand(state, operand),
            (_, MirOperand::Value(_) | MirOperand::Copy(_) | MirOperand::Move(_)) => {
                self.indices.get(operand).cloned().unwrap_or_else(ExecutionCondition::unknown)
            }
            (_, constant) => self.constant(constant),
        }
    }

    /// Returns the term of an operand that is a constant.
    fn constant(&self, operand: &MirOperand) -> ExecutionCondition {
        match operand {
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
            MirOperand::Value(_) | MirOperand::Copy(_) | MirOperand::Move(_) => panic!("{operand:?} is no constant"),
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

                        Some(held.element(self.index(state, index)))
                    }
                    MirProjectionKind::Slice { start, end } => {
                        let held = self.without_inner_borrows(state, held);
                        let bound = |bound: &Option<_>| bound.as_ref().map(|bound| self.index(state, bound));

                        Some(held.slice(bound(start), bound(end)))
                    }
                    projection => Some(part_of(&held, component(projection)?)),
                }
            })
    }
}
