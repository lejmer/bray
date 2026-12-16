use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::BoundOperator::{
    self as Operator, Add, BitwiseNot, Divide, Equal, Greater, GreaterEqual, Less, LessEqual, LogicalAnd, LogicalNot,
    LogicalOr, Multiply, NotEqual, Remainder, ShiftRight, Subtract,
};
use bray_bound_tree::StorageProjection;
use bray_symbols::{
    ConstantValueData, ConstantValueKind, PredicateSymbolId, RealConstantBits, StructFieldSymbolId, SymbolId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};
use num_bigint::BigInt;

use super::super::{
    ExecutionAssumptions, ExecutionCondition as Condition, ExecutionConditionKind as K, ExecutionProofCache, ValueName,
};
use super::types::ScalarType;
use super::{Range, ValueTypes};
use crate::body::BodyValueName;
use crate::test_support::{empty_substitution, error_type, nullable_type, tuple_type};

/// An integer from 0 to 4.
const SMALL: u32 = 0;
/// An integer from 0 to 1023.
const LARGE: u32 = 10;
const BOOLEAN: u32 = 20;
/// A value whose type the rules don't know, such as a string.
const OTHER: u32 = 30;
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

fn trusted(condition: Condition) -> Condition {
    Condition::new(K::Trusted(Arc::new(condition)))
}

fn is(operator: Operator, left: &Condition, right: &Condition) -> Condition {
    Condition::operation(operator, vec![left.clone(), right.clone()])
}

/// A predicate without a visible body.
fn holds_for(value: &Condition) -> Condition {
    let predicate = PredicateSymbolId::from_symbol_id(SymbolId::new(1));

    Condition::predicate(predicate.into(), empty_substitution(predicate.into()), vec![value.clone()])
}

fn not(condition: Condition) -> Condition {
    Condition::operation(LogicalNot, vec![condition])
}

fn or(conditions: impl IntoIterator<Item = Condition>) -> Condition {
    Condition::operation(LogicalOr, conditions.into_iter().collect())
}

fn types() -> Arc<ValueTypes> {
    let types = [
        error_type(),
        tuple_type([]),
        nullable_type(error_type()),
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

fn cache() -> ExecutionProofCache {
    ExecutionProofCache::new(types())
}

fn decide(facts: &[Condition], goal: &Condition) -> Option<bool> {
    let facts = facts.iter().map(|fact| (fact.clone(), true)).collect::<ExecutionAssumptions>();

    cache().ordinary_proof(&facts).decide(goal)
}

fn decide_trusted(trusted: &[Condition], ordinary: &[Condition], goal: &Condition) -> Option<bool> {
    let [trusted, ordinary] = [trusted, ordinary]
        .map(|facts| facts.iter().map(|fact| (fact.clone(), true)).collect::<ExecutionAssumptions>());

    cache().proof(&trusted, &ordinary).decide(goal)
}

#[test]
fn conditions_follow_from_and_or_and_not() {
    let [a, b, c] = [BOOLEAN, BOOLEAN + 1, BOOLEAN + 2].map(value);

    let both = Condition::operation(LogicalAnd, vec![a.clone(), b.clone()]);
    let either = or([a.clone(), b.clone()]);

    assert_eq!(decide(std::slice::from_ref(&both), &a), Some(true));
    assert_eq!(decide(&[not(both)], &a), None);
    assert_eq!(decide(std::slice::from_ref(&either), &a), None);
    assert_eq!(decide(&[either.clone(), not(a.clone())], &b), Some(true));
    assert_eq!(decide(&[not(either.clone())], &b), Some(false));

    assert_eq!(
        decide(std::slice::from_ref(&either), &or([c.clone(), either.clone()])),
        Some(true)
    );

    assert_eq!(
        decide(&[or([not(a.clone()), b.clone()]), or([not(b), c.clone()]), a], &c),
        Some(true)
    );
}

#[test]
fn long_chains_of_alternatives_have_no_limit() {
    let facts = (0..500)
        .map(|index| or([value(100 + index), not(value(101 + index))]))
        .chain([not(value(100))])
        .collect::<Vec<_>>();

    assert_eq!(decide(&facts, &value(600)), Some(false));
}

#[test]
fn equal_values_replace_each_other_unless_they_are_real_numbers() {
    let is_even = |value: &Condition| Condition::value_alias(value.clone(), Condition::result());

    for first in [SMALL, LARGE, BOOLEAN, OTHER] {
        let [a, b] = [first, first + 1].map(value);

        assert_eq!(decide(&[is(Equal, &a, &b), is_even(&a)], &is_even(&b)), Some(true));
    }

    let [a, b] = [REAL, REAL + 1].map(value);

    for equal in [
        is(Equal, &a, &b),
        Condition::floating_equality(Equal, vec![a.clone(), b.clone()]),
    ] {
        assert_eq!(decide(&[equal.clone(), is_even(&a)], &is_even(&b)), None);
        assert_eq!(decide(std::slice::from_ref(&equal), &is(LessEqual, &a, &b)), Some(true));
        assert_eq!(decide(&[equal], &is(Less, &a, &b)), Some(false));
    }

    assert_eq!(decide(&[], &is(Equal, &a, &a)), None);

    // A copy is the same value.
    let copied = Condition::value_alias(a.clone(), b.clone());

    assert_eq!(decide(&[copied, is_even(&a)], &is_even(&b)), Some(true));
}

#[test]
fn values_that_equal_the_same_constant_replace_each_other() {
    let text = |value: &str| literal(ConstantValueKind::String(value.into()));

    for (first, constant) in [
        (SMALL, integer(3)),
        (LARGE, integer(3)),
        (OTHER, text("x")),
        (BOOLEAN, Condition::boolean(true)),
    ] {
        let [a, b] = [first, first + 1].map(value);

        let [a_is_constant, b_is_constant] = [&a, &b].map(|value| is(Equal, value, &constant));

        assert_eq!(
            decide(&[a_is_constant.clone(), b_is_constant, holds_for(&a)], &holds_for(&b)),
            Some(true),
            "{constant:?}"
        );

        assert_eq!(
            decide(&[a_is_constant.clone(), holds_for(&a)], &holds_for(&constant)),
            Some(true),
            "{constant:?}"
        );

        assert_eq!(
            decide(&[a_is_constant, holds_for(&constant)], &holds_for(&a)),
            Some(true),
            "{constant:?}"
        );

        assert_eq!(decide(&[holds_for(&a)], &holds_for(&b)), None, "{constant:?}");
    }

    let [a, b, c] = [LARGE, LARGE + 1, LARGE + 2].map(value);

    let [flag, other] = [BOOLEAN, BOOLEAN + 1].map(value);

    let between = |value: &Condition| {
        [
            is(LessEqual, value, &integer(3)),
            is(GreaterEqual, value, &integer(3)),
        ]
    };

    let [quotient, other_quotient] = [&a, &b].map(|value| is(Divide, &c, value));

    for (facts, goal) in [
        (
            between(&a).into_iter().chain(between(&b)).chain([holds_for(&a)]).collect(),
            holds_for(&b),
        ),
        (vec![flag.clone(), other.clone(), holds_for(&flag)], holds_for(&other)),
        (
            vec![
                is(Equal, &quotient, &integer(7)),
                is(Equal, &a, &integer(3)),
                is(Equal, &b, &integer(3)),
            ],
            is(Equal, &other_quotient, &integer(7)),
        ),
    ] {
        assert_eq!(decide(&facts, &goal), Some(true), "{facts:?} {goal:?}");
    }
}

#[test]
fn a_union_has_only_one_variant() {
    let variant = |ordinal| value(OTHER).matches_variant(UnionVariantSymbolId::from_symbol_id(SymbolId::new(ordinal)));

    let (first, second, third) = (variant(900), variant(901), variant(902));

    assert_eq!(decide(std::slice::from_ref(&first), &second), Some(false));

    assert_eq!(
        decide(
            &[
                or([first.clone(), second.clone(), third.clone()]),
                not(first),
                not(second)
            ],
            &third
        ),
        Some(true)
    );
}

#[test]
fn equal_values_have_equal_parts() {
    let path = |ordinal| Condition::new(K::JoinPath(ordinal));
    let same = |value: &Condition| Condition::value_alias(self::value(OTHER), value.clone());
    let none = literal(ConstantValueKind::NullableAbsent);

    let payload = value(OTHER).project(StorageProjection::NullableValue);

    let present = Condition::constructed(
        value(LARGE).present(),
        [(StorageProjection::NullableValue, value(LARGE))].into(),
    );

    let joined = [
        or([path(1), path(2)]),
        or([not(path(1)), same(&none)]),
        or([not(path(2)), same(&present)]),
        is(Less, &value(LARGE), &integer(10)),
    ];

    let is_present = is(NotEqual, &value(OTHER), &none);
    let below = is(Less, &payload, &integer(10));

    assert_eq!(decide(&joined, &below), None);

    assert_eq!(
        decide(&[&joined[..], std::slice::from_ref(&is_present)].concat(), &below),
        Some(true)
    );

    assert_eq!(decide(&[same(&present)], &is_present), Some(true));

    let [first, second] = [900, 901].map(|id| UnionVariantSymbolId::from_symbol_id(SymbolId::new(id)));

    let part = |variant| StorageProjection::ActiveUnionPayloadField {
        variant,
        field: UnionPayloadFieldSymbolId::from_symbol_id(SymbolId::new(910)),
    };

    let with = |variant, contents| {
        Condition::constructed(
            Condition::new(K::Tagged(variant, Arc::new(value(OTHER + 1)))),
            [(part(variant), value(contents))].into(),
        )
    };

    let joined = [
        or([path(1), path(2)]),
        or([not(path(1)), same(&with(first, LARGE))]),
        or([not(path(2)), same(&with(second, LARGE + 1))]),
        is(Less, &value(LARGE), &integer(10)),
    ];

    let is_first = value(OTHER).matches_variant(first);
    let below = is(Less, &value(OTHER).project(part(first)), &integer(10));

    assert_eq!(decide(&joined, &below), None);

    assert_eq!(
        decide(&[&joined[..], std::slice::from_ref(&is_first)].concat(), &below),
        Some(true)
    );

    assert_eq!(decide(&[same(&with(second, LARGE))], &is_first), Some(false));
}

#[test]
fn real_numbers_are_not_always_ordered() {
    let [a, b, c] = [REAL, REAL + 1, REAL + 2].map(value);

    assert_eq!(
        decide(&[is(Less, &a, &b), is(LessEqual, &b, &c)], &is(Less, &a, &c)),
        Some(true)
    );

    assert_eq!(decide(&[is(LessEqual, &a, &b), is(LessEqual, &b, &c)], &is(Less, &a, &c)), None);
    assert_eq!(decide(&[is(Less, &a, &b)], &is(GreaterEqual, &a, &b)), Some(false));
    assert_eq!(decide(&[not(is(Greater, &a, &b))], &is(LessEqual, &a, &b)), None);
    assert_eq!(decide(&[], &is(LessEqual, &a, &a)), None);
    assert_eq!(decide(&[], &is(Less, &a, &a)), Some(false));

    let number = |value: f64| literal(ConstantValueKind::Real(RealConstantBits::Binary64(value.to_bits())));
    let below = |limit| is(Less, &a, &number(limit));

    assert_eq!(decide(&[below(1.0)], &below(2.0)), Some(true));
    assert_eq!(decide(&[below(2.0)], &below(1.0)), None);
    assert_eq!(decide(&[below(1.0)], &is(Less, &number(2.0), &a)), Some(false));

    assert_eq!(
        decide(&[is(LessEqual, &a, &number(-0.0))], &is(LessEqual, &a, &number(0.0))),
        Some(true)
    );

    assert_eq!(
        decide(&[is(LessEqual, &a, &number(0.0))], &is(LessEqual, &a, &number(-0.0))),
        Some(true)
    );

    assert_eq!(
        decide(
            &[
                below(-2.0),
                is(Less, &b, &number(-1.0)),
                is(Less, &c, &number(0.5))
            ],
            &below(1.0)
        ),
        Some(true)
    );

    assert_eq!(decide(&[below(-1.0)], &below(-2.0)), None);
    assert_eq!(decide(&[below(f64::NAN)], &below(1.0)), None);
}

#[test]
fn integer_comparisons_combine_in_chains() {
    let [a, b, c] = [LARGE, LARGE + 1, LARGE + 2].map(value);

    let plus = |value: &Condition, count| is(Add, value, &integer(count));

    for (facts, goal, expected) in [
        (
            vec![is(Less, &a, &b), is(LessEqual, &plus(&b, 2), &c)],
            is(LessEqual, &plus(&a, 3), &c),
            true,
        ),
        (vec![is(LessEqual, &a, &b), is(NotEqual, &a, &b)], is(Less, &a, &b), true),
        (vec![is(NotEqual, &a, &b)], is(Less, &a, &b), false),
        (vec![not(is(Greater, &a, &b))], is(LessEqual, &a, &b), true),
        (vec![], is(LessEqual, &a, &a), true),
        (vec![], is(GreaterEqual, &a, &integer(0)), true),
        (vec![is(Less, &a, &integer(1))], is(Equal, &a, &integer(0)), true),
        (
            vec![or([is(Equal, &a, &integer(1)), is(Equal, &a, &integer(2))])],
            is(Less, &a, &integer(10)),
            true,
        ),
    ] {
        assert_eq!(decide(&facts, &goal) == Some(true), expected, "{facts:?} {goal:?}");
    }
}

#[test]
fn arithmetic_goes_level_by_level() {
    let [a, b, c, x] = [LARGE, LARGE + 1, LARGE + 2, LARGE + 3].map(value);

    let [small_a, small_b, small_c] = [&a, &b, &c].map(|value| is(LessEqual, value, &integer(10)));

    let up_to = |value: &Condition, limit| is(LessEqual, value, &integer(limit));

    let (sum, difference) = (is(Add, &a, &b), is(Subtract, &a, &b));

    let product = is(Multiply, &a, &b);
    let halved = |value: &Condition| is(Divide, value, &integer(2));

    for (facts, goal, expected) in [
        // Chains and both sides.
        (
            vec![
                is(LessEqual, &b, &c),
                is(LessEqual, &c, &is(Subtract, &x, &a)),
            ],
            is(LessEqual, &sum, &x),
            true,
        ),
        (
            vec![is(LessEqual, &b, &is(Subtract, &x, &c)), is(Equal, &a, &c)],
            is(LessEqual, &sum, &x),
            true,
        ),
        (vec![], is(LessEqual, &difference, &a), true),
        (vec![], is(Equal, &is(Subtract, &sum, &b), &a), true),
        (vec![small_a.clone(), up_to(&b, 5)], up_to(&sum, 15), true),
        // Levels.
        (
            vec![small_a.clone(), small_b.clone(), small_c.clone()],
            up_to(&is(Multiply, &product, &c), 1000),
            true,
        ),
        (
            vec![small_a.clone(), small_b.clone(), small_c.clone()],
            up_to(&halved(&is(Multiply, &product, &c)), 500),
            true,
        ),
        (
            vec![is(Equal, &x, &product), small_a.clone(), small_b.clone()],
            up_to(&x, 100),
            true,
        ),
        (
            vec![
                is(Equal, &x, &product),
                small_a.clone(),
                small_b.clone(),
                small_c.clone(),
            ],
            up_to(&is(Multiply, &x, &c), 1000),
            true,
        ),
        (
            vec![
                is(Equal, &x, &product),
                small_a.clone(),
                small_b.clone(),
                small_c.clone(),
            ],
            up_to(&halved(&is(Multiply, &x, &c)), 500),
            false,
        ),
        // Products.
        (
            vec![
                is(LessEqual, &a, &is(Divide, &c, &b)),
                is(Less, &integer(0), &b),
            ],
            is(LessEqual, &product, &c),
            true,
        ),
        (
            vec![or([
                is(Equal, &b, &integer(0)),
                is(LessEqual, &a, &is(Divide, &c, &b)),
            ])],
            is(LessEqual, &product, &c),
            true,
        ),
        (
            vec![is(LessEqual, &product, &c), is(Less, &integer(0), &b)],
            is(LessEqual, &a, &is(Divide, &c, &b)),
            true,
        ),
        // Conditions that other rules establish.
        (
            vec![
                or([is(Less, &a, &integer(0)), small_a.clone()]),
                small_b.clone(),
            ],
            up_to(&product, 100),
            true,
        ),
        (
            vec![
                small_a,
                small_b,
                or([is(Less, &integer(100), &product), up_to(&c, 3)]),
            ],
            up_to(&is(Multiply, &c, &c), 9),
            true,
        ),
    ] {
        assert_eq!(decide(&facts, &goal) == Some(true), expected, "{facts:?} {goal:?}");
    }
}

#[test]
fn a_quotient_of_a_value_that_is_not_negative_is_at_most_the_value() {
    let [a, b] = [LARGE, LARGE + 1].map(value);

    let at_least = |least, value: &Condition| is(LessEqual, &integer(least), value);

    let (quotient, shifted) = (is(Divide, &a, &b), is(ShiftRight, &a, &b));

    let nested = is(Divide, &is(Divide, &a, &integer(10)), &integer(2));

    for (facts, goal, expected) in [
        (vec![at_least(1, &b)], is(LessEqual, &quotient, &a), true),
        (vec![], is(LessEqual, &quotient, &a), false),
        (vec![at_least(1, &a), at_least(2, &b)], is(Less, &quotient, &a), true),
        (vec![at_least(1, &a), at_least(1, &b)], is(Less, &quotient, &a), false),
        (vec![at_least(2, &b)], is(Less, &quotient, &a), false),
        (vec![], is(LessEqual, &shifted, &a), true),
        (vec![at_least(1, &a), at_least(1, &b)], is(Less, &shifted, &a), true),
        (vec![at_least(1, &a)], is(Less, &shifted, &a), false),
        (vec![at_least(1, &a)], is(Less, &nested, &a), true),
    ] {
        assert_eq!(decide(&facts, &goal) == Some(true), expected, "{facts:?} {goal:?}");
    }
}

#[test]
fn only_trusted_evidence_establishes_trusted_conditions() {
    let [guard, claim, other] = [BOOLEAN, BOOLEAN + 1, BOOLEAN + 2].map(value);

    let promise = or([not(guard.clone()), trusted(claim.clone())]);

    assert_eq!(
        decide_trusted(
            std::slice::from_ref(&promise),
            std::slice::from_ref(&guard),
            &trusted(claim.clone())
        ),
        Some(true)
    );

    assert_eq!(
        decide_trusted(std::slice::from_ref(&promise), std::slice::from_ref(&guard), &claim),
        Some(true)
    );

    assert_eq!(
        decide_trusted(std::slice::from_ref(&promise), &[], &trusted(claim.clone())),
        None
    );

    assert_eq!(
        decide_trusted(
            std::slice::from_ref(&promise),
            &[],
            &or([promise.clone(), trusted(other.clone())])
        ),
        Some(true)
    );

    assert_eq!(decide_trusted(&[], &[promise, guard.clone()], &trusted(claim.clone())), None);
    assert_eq!(decide_trusted(&[], std::slice::from_ref(&claim), &trusted(claim.clone())), None);
    assert_eq!(decide_trusted(&[], &[trusted(claim.clone())], &trusted(claim.clone())), None);

    // Equal values replace each other in a trusted condition, but its other parts still need trusted evidence.
    let [a, b] = [OTHER, OTHER + 1].map(value);

    let guarded =
        |guard: &Condition, value| trusted(Condition::operation(LogicalAnd, vec![guard.clone(), holds_for(value)]));

    let facts = [
        guard.clone(),
        other.clone(),
        holds_for(&guard),
        holds_for(&other),
        is(Equal, &a, &b),
    ];

    assert_eq!(
        decide_trusted(&[trusted(holds_for(&a))], &facts, &trusted(holds_for(&b))),
        Some(true)
    );

    assert_eq!(decide_trusted(&[guarded(&guard, &a)], &facts, &guarded(&guard, &b)), Some(true));
    assert_eq!(decide_trusted(&[guarded(&guard, &a)], &facts, &guarded(&other, &b)), None);

    // Other names for the guard also release the promise.
    let alias = Condition::value_alias(guard.clone(), other.clone());
    let promise = or([not(other), trusted(claim.clone())]);

    assert_eq!(
        decide_trusted(std::slice::from_ref(&promise), &[guard.clone(), alias], &trusted(claim.clone())),
        Some(true)
    );

    assert_eq!(
        decide_trusted(&[promise], std::slice::from_ref(&guard), &trusted(claim.clone())),
        None
    );

    // Evidence against a condition must be trusted too.
    let refused = not(Condition::operation(LogicalAnd, vec![guard.clone(), trusted(claim.clone())]));

    assert_eq!(
        decide_trusted(
            std::slice::from_ref(&refused),
            std::slice::from_ref(&guard),
            &trusted(claim.clone())
        ),
        Some(false)
    );

    assert_eq!(decide_trusted(&[], &[refused, guard], &trusted(claim)), None);
}

#[test]
fn a_promise_can_depend_on_several_guards() {
    let [first, second, claim] = [BOOLEAN, BOOLEAN + 1, BOOLEAN + 2].map(value);

    let guards = Condition::operation(LogicalAnd, vec![first.clone(), second.clone()]);
    let promise = or([not(guards), trusted(claim.clone())]);

    let required = or([
        not(first.clone()),
        or([not(second), trusted(claim.clone())]),
    ]);

    assert_eq!(decide_trusted(std::slice::from_ref(&promise), &[], &required), Some(true));
    assert_eq!(decide_trusted(&[promise], &[], &or([not(first), trusted(claim)])), None);
}

#[test]
fn a_copy_has_the_value_of_its_original() {
    let [original, capacity, count, owner] = [LARGE, LARGE + 1, LARGE + 2, OTHER].map(value);

    let copy = Condition::scalar_observation(owner, original.clone());
    let free = |used: &Condition| is(LessEqual, &count, &is(Subtract, &capacity, used));
    let fits = is(LessEqual, &is(Add, &copy, &count), &capacity);

    assert_eq!(
        decide(&[is(Less, &original, &integer(10))], &is(Less, &copy, &integer(10))),
        Some(true)
    );

    assert_eq!(decide(&[free(&original)], &fits), Some(true));
    assert_eq!(decide(&[free(&value(LARGE + 3))], &fits), None);
}

#[test]
fn the_complement_of_an_unsigned_integer_keeps_its_width() {
    let a = value(LARGE);

    let complement = Condition::operation(BitwiseNot, vec![a.clone()]);

    assert_eq!(decide(&[], &is(GreaterEqual, &complement, &integer(0))), Some(true));

    assert_eq!(
        decide(
            &[is(LessEqual, &a, &integer(1))],
            &is(GreaterEqual, &complement, &integer(1022))
        ),
        Some(true)
    );

    assert_eq!(
        decide(&[is(LessEqual, &a, &integer(1))], &is(Equal, &complement, &integer(1023))),
        None
    );
}

#[test]
fn contradictions_only_answer_with_the_facts_themselves() {
    let [a, b] = [SMALL, SMALL + 1].map(value);

    let facts = [is(Less, &a, &b), is(Less, &b, &a)];

    assert_eq!(decide(&facts, &facts[0]), Some(true));
    assert_eq!(decide(&facts, &is(Equal, &a, &b)), None);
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

                is(operator, &self.number(depth - 1), &self.number(depth - 1))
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

/// The result of the condition, or nothing when it divides by zero.
fn calculate(condition: &Condition, values: [i64; 3]) -> Option<i64> {
    match condition.kind() {
        K::Boolean(value) => Some(i64::from(*value)),
        K::Literal(value) => match value.kind() {
            ConstantValueKind::Integer(value) => i64::try_from(crate::constant::to_big_integer(value)).ok(),
            kind => unreachable!("the test only uses integers, found {kind:?}"),
        },
        K::Input(name) => (0..3)
            .find(|slot| *name == ValueName::slot(SMALL + slot))
            .map(|slot| values[usize::try_from(slot).expect("the slot is small")]),
        K::Operation(operator, operands) => {
            let operands = operands
                .iter()
                .map(|operand| calculate(operand, values))
                .collect::<Option<Vec<_>>>()?;

            Some(match (operator, operands.as_slice()) {
                (Add, [left, right]) => left + right,
                (Subtract, [left, right]) => left - right,
                (Multiply, [left, right]) => left * right,
                (Divide, [left, right]) => left.checked_div(*right)?,
                (Remainder, [left, right]) => left.checked_rem(*right)?,
                (LessEqual, [left, right]) => i64::from(left <= right),
                (Equal, [left, right]) => i64::from(left == right),
                (NotEqual, [left, right]) => i64::from(left != right),
                (LogicalNot, [value]) => 1 - value,
                (LogicalAnd, values) => i64::from(values.iter().all(|value| *value == 1)),
                (LogicalOr, values) => i64::from(values.contains(&1)),
                other => unreachable!("the test doesn't use {other:?}"),
            })
        }
        kind => unreachable!("the test doesn't use {kind:?}"),
    }
}

#[test]
fn every_proven_condition_holds_for_every_value() {
    let mut choices = Choices(1);
    let mut proven = 0;

    for _ in 0..4000 {
        let facts = (0..=choices.next(4)).map(|_| choices.condition()).collect::<Vec<_>>();
        let goal = choices.condition();

        let Some(answer) = decide(&facts, &goal) else {
            continue;
        };

        proven += 1;

        for values in (0..125).map(|index| [index / 25, index / 5 % 5, index % 5]) {
            if facts.iter().any(|fact| calculate(fact, values) != Some(1)) {
                continue;
            }

            if let Some(actual) = calculate(&goal, values) {
                assert_eq!(answer, actual == 1, "{facts:?} {goal:?} {values:?}");
            }
        }
    }

    assert!(proven > 400, "the random conditions prove too little: {proven}");
}

#[test]
fn the_order_of_facts_does_not_matter() {
    let mut choices = Choices(2);

    for _ in 0..500 {
        let facts = (0..4).map(|_| choices.condition()).collect::<BTreeSet<_>>();
        let goal = choices.condition();
        let forward = facts.iter().map(|fact| (fact.clone(), true)).collect::<Vec<_>>();
        let backward = forward.iter().rev().cloned().collect();

        let [forward, backward] =
            [forward, backward].map(|facts| super::graph::Graph::new(facts, types()).decide(&goal));

        assert_eq!(forward, backward, "{facts:?} {goal:?}");
    }
}

#[test]
fn which_of_two_equal_values_stands_for_both_does_not_change_what_follows() {
    let field = record_field();
    let record = |position| Condition::new(K::BodyValue(BodyValueName::Unused(position), record_type()));

    for [before, after] in [[1, 2], [2, 1]] {
        let facts = [
            Condition::value_alias(record(before), record(after)),
            Condition::value_alias(record(before).project(field), value(LARGE)),
            is(Less, &value(LARGE), &integer(3)),
            Condition::value_alias(value(LARGE + 1), is(Add, &record(after).project(field), &integer(1))),
        ];

        assert_eq!(
            decide(&facts, &is(Less, &value(LARGE + 1), &integer(5))),
            Some(true),
            "{before} before {after}"
        );
    }
}
