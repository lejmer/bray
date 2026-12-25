use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::BoundOperator::{
    self as Operator, Add, Divide, Equal, LessEqual, LogicalAnd, LogicalOr, Multiply, NotEqual, Remainder, Subtract,
};
use bray_bound_tree::StorageProjection;
use bray_symbols::{ConstantValueData, ConstantValueKind, StructFieldSymbolId, SymbolId};
use num_bigint::BigInt;

use super::super::{ExecutionCondition as Condition, ExecutionConditionKind as K, ValueName};
use super::types::ScalarType;
use super::{Range, ValueTypes};
use crate::test_support::{error_type, nullable_type, tuple_type};

/// An integer from 0 to 4.
const SMALL: u32 = 0;
/// An integer from 0 to 1023.
const LARGE: u32 = 10;
const BOOLEAN: u32 = 20;
const REAL: u32 = 40;

fn value(slot: u32) -> Condition {
    Condition::new(K::Input(ValueName::slot(slot)))
}

fn integer(value: i64) -> Condition {
    literal(ConstantValueKind::Integer(crate::constant::from_big_integer(BigInt::from(
        value,
    ))))
}

fn literal(value: ConstantValueKind) -> Condition {
    Condition::new(K::Literal(Arc::new(ConstantValueData::new(error_type(), value))))
}

fn is(operator: Operator, left: &Condition, right: &Condition) -> Condition {
    Condition::operation(operator, vec![left.clone(), right.clone()])
}

fn or(conditions: impl IntoIterator<Item = Condition>) -> Condition {
    Condition::operation(LogicalOr, conditions.into_iter().collect())
}

fn types() -> Arc<ValueTypes> {
    let types = [
        error_type(),
        tuple_type([]),
        nullable_type(nullable_type(tuple_type([]))),
        nullable_type(tuple_type([])),
    ];

    Arc::new(ValueTypes {
        names: [SMALL, LARGE, BOOLEAN, REAL]
            .into_iter()
            .zip(types)
            .flat_map(|(first, ty)| (first..first + 10).map(move |slot| (ValueName::slot(slot), ty)))
            .collect(),
        scalars: types
            .into_iter()
            .zip([
                ScalarType::Integer(Range::new(BigInt::ZERO, BigInt::from(4))),
                ScalarType::Integer(Range::new(BigInt::ZERO, BigInt::from(1023))),
                ScalarType::Boolean,
                ScalarType::Floating,
            ])
            .collect(),
        parts: [((record_type(), record_field()), types[1])].into(),
        ..ValueTypes::default()
    })
}

/// A struct with one integer field from 0 to 1023.
fn record_type() -> bray_symbols::TypeId {
    tuple_type([error_type()])
}

fn record_field() -> StorageProjection {
    StorageProjection::ProductField(StructFieldSymbolId::from_symbol_id(SymbolId::new(920)))
}

/// Chooses the same conditions in every run.
struct Choices(u64);

impl Choices {
    fn next(&mut self, count: u64) -> u64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);

        (self.0 >> 33) % count
    }

    fn number(&mut self, depth: u32) -> Condition {
        match self.next(if depth == 0 {
            4
        } else {
            10
        }) {
            0 => integer(i64::try_from(self.next(5)).expect("the choice is small")),
            choice @ 1..4 => value(SMALL + u32::try_from(choice).expect("the choice is small") - 1),
            choice => {
                let operator = [Add, Add, Subtract, Multiply, Divide, Remainder]
                    [usize::try_from(choice - 4).expect("the choice is small")];

                let left = self.number(depth - 1);

                // Facts that divide by zero can't hold, which the solver may find out in one order and not in another.
                let right = if matches!(operator, Divide | Remainder) {
                    is(Add, &value(SMALL + 1), &integer(1))
                } else {
                    self.number(depth - 1)
                };

                is(operator, &left, &right)
            }
        }
    }

    fn condition(&mut self) -> Condition {
        match self.next(10) {
            0 | 1 => or([self.condition(), self.condition()]),
            2 => Condition::operation(LogicalAnd, vec![self.condition(), self.condition()]),
            3 | 4 => is(NotEqual, &self.number(2), &self.number(2)),
            _ => is(LessEqual, &self.number(2), &self.number(2)),
        }
    }
}

#[test]
fn the_order_of_facts_does_not_matter() {
    let mut choices = Choices(2);

    for _ in 0..500 {
        let facts = (0..4).map(|_| choices.condition()).collect::<BTreeSet<_>>();
        let goal = choices.condition();
        let forward = facts.iter().map(|fact| (fact.clone(), true)).collect::<Vec<_>>();
        let backward = forward.iter().rev().cloned().collect();

        let [forward, backward] = [forward, backward].map(|facts: Vec<_>| {
            let mut graph = super::graph::Graph::new(types(), Arc::default());

            graph.go_to(&facts);

            graph.decide(&goal)
        });

        assert_eq!(forward, backward, "{facts:?} {goal:?}");
    }
}

#[test]
fn equal_values_have_quotients_that_differ_by_the_steps_between_them() {
    let [before, after] = [value(LARGE), value(LARGE + 1)];

    let [whole, rest] = [value(LARGE + 2), value(LARGE + 3)];

    let two = integer(2);

    let facts = [
        is(LessEqual, &two, &before),
        is(Equal, &after, &is(Subtract, &before, &two)),
        is(Equal, &whole, &is(Divide, &before, &two)),
        is(Equal, &rest, &is(Divide, &after, &two)),
    ]
    .map(|fact| (fact, true));

    let mut graph = super::graph::Graph::new(types(), Arc::default());

    graph.go_to(&facts);

    let one_less = is(Subtract, &whole, &integer(1));

    assert_eq!(graph.decide(&is(Equal, &one_less, &rest)), Some(true));
    assert_eq!(graph.decide(&is(Equal, &whole, &rest)), Some(false));
}

#[test]
fn going_back_to_fewer_facts_forgets_the_others() {
    let mut choices = Choices(3);

    for _ in 0..500 {
        let facts = (0..5).map(|_| (choices.condition(), true)).collect::<Vec<_>>();
        let goals = [choices.condition(), choices.condition()];
        let mut used = super::graph::Graph::new(types(), Arc::default());

        for count in [1, 2, 3, 5, 4, 2, 5] {
            let mut new = super::graph::Graph::new(types(), Arc::default());

            for graph in [&mut used, &mut new] {
                graph.go_to(&facts[..count]);
            }

            for goal in &goals {
                assert_eq!(used.decide(goal), new.decide(goal), "{:?} {goal:?}", &facts[..count]);
            }
        }
    }
}

#[test]
fn a_run_of_operations_calculates_each_range_once() {
    const LENGTH: usize = 8;

    let cache = super::FactGroups::new(types());
    let mut facts = super::Facts::new([]);
    let mut result = value(SMALL);

    for slot in 1..=u32::try_from(LENGTH).expect("the run is short") {
        let sum = is(Add, &result, &value(SMALL + 1));

        result = value(LARGE + slot);

        assert_eq!(
            facts.decide(&is(LessEqual, &sum, &integer(4 * i64::from(slot) + 4)), &cache),
            Some(true)
        );

        facts.add(&(is(Operator::Equal, &result, &sum), true));
    }

    assert!(cache.calculated_ranges() <= 3 * LENGTH, "{}", cache.calculated_ranges());
}

#[test]
fn a_run_of_sums_compares_each_pair_a_few_times() {
    const LENGTH: usize = 32;

    let cache = super::FactGroups::new(types());
    let mut facts = super::Facts::new([]);
    let mut result = value(SMALL);

    for slot in 1..=u32::try_from(LENGTH).expect("the run is short") {
        let sum = is(Add, &result, &value(SMALL));

        result = value(LARGE + slot);

        assert_eq!(
            facts.decide(&is(LessEqual, &sum, &integer(4 * i64::from(slot) + 4)), &cache),
            Some(true)
        );

        facts.add(&(is(Operator::Equal, &result, &sum), true));
    }

    assert!(cache.compared_pairs() <= 6 * LENGTH * LENGTH, "{}", cache.compared_pairs());
}

#[test]
fn a_growing_chain_of_facts_is_learned_once() {
    const LENGTH: usize = 9;

    let cache = super::FactGroups::new(types());
    let mut facts = super::Facts::new([]);

    for slot in 1..u32::try_from(LENGTH).expect("the chain is short") {
        let link = is(LessEqual, &value(LARGE + slot - 1), &value(LARGE + slot));
        let start = is(LessEqual, &value(LARGE), &value(LARGE + slot));

        assert_eq!(facts.decide(&start, &cache), None);

        facts.add(&(link, true));

        assert_eq!(facts.decide(&start, &cache), Some(true));
    }

    assert_eq!(cache.learned_facts(), LENGTH - 1);
}
