//! The parts of terms, and what the body replaced in them.

use std::sync::Arc;

use bray_bound_tree::{BoundOperator, StorageProjection};

use super::{ExecutionCondition, ExecutionConditionKind, ValueTypes};

/// Splits a term into the value it starts from and the parts written since.
pub(crate) fn overlay(term: &ExecutionCondition) -> (&ExecutionCondition, &[(StorageProjection, ExecutionCondition)]) {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, parts) => (base, parts),
        _ => (term, &[]),
    }
}

/// Returns the value that a term starts from, before the body replaced parts of it or of the values that it lies in. A
/// part that the body replaced whole starts from what replaced it.
pub(crate) fn original(term: &ExecutionCondition) -> ExecutionCondition {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, _) => original(base),
        ExecutionConditionKind::Projection(part, value) => {
            match overlay(value).1.iter().find(|(written, _)| written == part) {
                Some((_, replaced)) => original(replaced),
                None => original(value).project(*part),
            }
        }
        _ => term.clone(),
    }
}

/// How a slice's term names its elements: by another slice that holds them. What a slice is, such as its length, stays
/// the same when its elements change.
pub(crate) const ELEMENTS: StorageProjection = StorageProjection::AnyElement;

/// Returns the term of a slice once its elements are those of another slice.
pub(crate) fn with_elements(slice: &ExecutionCondition, elements: ExecutionCondition) -> ExecutionCondition {
    ExecutionCondition::constructed(overlay(slice).0.clone(), Arc::new([(ELEMENTS, elements)]))
}

/// Returns what a part of a term's value is.
pub(crate) fn part_of(term: &ExecutionCondition, part: StorageProjection) -> ExecutionCondition {
    if part == ELEMENTS {
        let (_, parts) = overlay(term);

        return parts
            .iter()
            .find(|(written, _)| *written == part)
            .map_or(term, |(_, elements)| elements)
            .clone();
    }

    term.clone().project(part)
}

/// Returns the part of a value that another value is, whatever else has changed in either of them.
pub(crate) fn part_within(holder: &ExecutionCondition, value: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
    let (base, parts) = overlay(holder);

    if base == overlay(value).0 {
        return Some(Vec::new());
    }

    if let ExecutionConditionKind::Projection(part, whole) = value.kind()
        && let Some(mut path) = part_within(holder, whole)
    {
        path.push(*part);

        return Some(path);
    }

    let present = match base.kind() {
        ExecutionConditionKind::Present(held) => Some((StorageProjection::NullableValue, held.as_ref())),
        _ => None,
    };

    parts
        .iter()
        .map(|(part, held)| (*part, held))
        .chain(present)
        .find_map(|(part, held)| {
            let mut path = part_within(held, value)?;

            path.insert(0, part);

            Some(path)
        })
        .or_else(|| part_within(replaced_value(holder)?, value))
}

/// Returns the value that replaced the value inside a nullable, when the term is the value inside such a nullable.
fn replaced_value(term: &ExecutionCondition) -> Option<&ExecutionCondition> {
    let ExecutionConditionKind::Projection(StorageProjection::NullableValue, owner) = term.kind() else {
        return None;
    };

    overlay(owner)
        .1
        .iter()
        .find(|(part, _)| *part == StorageProjection::NullableValue)
        .map(|(_, held)| held)
}

/// Returns the part of a value that a path leads to.
pub(crate) fn follow(value: &ExecutionCondition, path: &[StorageProjection]) -> ExecutionCondition {
    path.iter().fold(value.clone(), |value, part| part_of(&value, *part))
}

/// A step from a value to a part of it.
#[derive(Clone, Debug)]
pub(crate) enum TermStep {
    Part(StorageProjection),
    /// The element of a sequence at an index.
    Element(ExecutionCondition),
}

impl TermStep {
    /// Returns what the step leads to in a term.
    pub(crate) fn of(&self, term: &ExecutionCondition) -> ExecutionCondition {
        match self {
            Self::Part(part) => part_of(term, *part),
            Self::Element(index) => term.clone().element(index.clone()),
        }
    }
}

/// Returns a term with the part that `parts` leads to replaced.
pub(crate) fn with_part(
    term: &ExecutionCondition,
    parts: &[StorageProjection],
    replacement: ExecutionCondition,
) -> ExecutionCondition {
    let steps = parts.iter().copied().map(TermStep::Part).collect::<Vec<_>>();

    with_step(term, &steps, replacement)
}

/// Returns a term with what `steps` lead to replaced. A write to one element of a term that names its elements by another
/// slice changes that slice, so an element at any index can be the new one.
pub(crate) fn with_step(
    term: &ExecutionCondition,
    steps: &[TermStep],
    replacement: ExecutionCondition,
) -> ExecutionCondition {
    let Some((step, rest)) = steps.split_first() else {
        return replacement;
    };

    let elements = || overlay(term).1.iter().find(|(written, _)| *written == ELEMENTS);

    let part = match step {
        TermStep::Part(StorageProjection::ElementFromStart(_)) if let Some((_, elements)) = elements() => {
            return with_elements(term, with_step(elements, steps, replacement));
        }
        TermStep::Part(ELEMENTS) => return with_elements(term, with_step(&step.of(term), rest, replacement)),
        TermStep::Element(index) => {
            let element = with_step(&step.of(term), rest, replacement);

            return with_elements(term, part_of(term, ELEMENTS).updated(index.clone(), element));
        }
        TermStep::Part(part) => *part,
    };

    let replaced = with_step(&step.of(term), rest, replacement);

    // The term of a nullable that holds a value is just that value.
    if let (ExecutionConditionKind::Present(_), StorageProjection::NullableValue) = (term.kind(), part) {
        return replaced.present();
    }

    ExecutionCondition::constructed(term.clone(), Arc::new([(part, replaced)]))
}

/// What a part of a sequence is, where the body changed elements of the sequence and the term doesn't say whether the
/// part lies in one of them.
pub(crate) struct ElementChoice {
    /// The step from the sequence to the element with the part.
    pub(crate) element: TermStep,
    /// The step to each changed element, with what the part is when it lies in that element.
    pub(crate) changed: Vec<(TermStep, ExecutionCondition)>,
    /// What the part is when it lies in none of them.
    pub(crate) other: ExecutionCondition,
}

impl ElementChoice {
    /// Returns what a term can be, or `None` when the term is no part of a changed sequence.
    pub(crate) fn of(term: &ExecutionCondition) -> Option<Self> {
        let mut steps = Vec::new();
        let mut term = term;

        loop {
            let (step, whole) = match term.kind() {
                ExecutionConditionKind::Projection(part, whole) => (TermStep::Part(*part), whole),
                ExecutionConditionKind::Element(whole, index) => (TermStep::Element(index.as_ref().clone()), whole),
                _ => return None,
            };

            term = whole;

            let inside = |element: &ExecutionCondition| {
                let steps: &[TermStep] = &steps;

                steps.iter().rev().fold(element.clone(), |term, step| step.of(&term))
            };

            let (original, changed) = match (term.kind(), &step) {
                (ExecutionConditionKind::Updated { sequence, index, element }, _) => {
                    (sequence, vec![(TermStep::Element(index.as_ref().clone()), inside(element))])
                }
                (ExecutionConditionKind::Constructed(base, elements), TermStep::Element(_)) => (
                    base,
                    elements
                        .iter()
                        .map(|(part, element)| (TermStep::Part(*part), inside(element)))
                        .collect(),
                ),
                _ => {
                    steps.push(step);

                    continue;
                }
            };

            return Some(Self {
                other: inside(&step.of(original)),
                element: step,
                changed,
            });
        }
    }

    /// Returns what `value` is by which of the changed elements it lies in, or `None` when a proof can't name an index.
    pub(crate) fn conditions(self, value: &ExecutionCondition, types: &ValueTypes) -> Option<Vec<ExecutionCondition>> {
        let or = |mut others: Vec<_>, same| {
            others.push(same);

            ExecutionCondition::operation(BoundOperator::LogicalOr, others)
        };

        let mut same = Vec::new();
        let mut found = Vec::new();

        for (changed, term) in self.changed {
            let is_same = same_element(&self.element, &changed, types)?;
            let is_other = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![is_same.clone()]);

            found.push(or(vec![is_other], ExecutionCondition::value_alias(value.clone(), term)));
            same.push(is_same);
        }

        found.push(or(same, ExecutionCondition::value_alias(value.clone(), self.other)));
        found.retain(|condition| !condition.contains_unknown());

        Some(found)
    }
}

/// Returns the condition that two steps lead to the same element of a sequence, when a proof can name it.
fn same_element(left: &TermStep, right: &TermStep, types: &ValueTypes) -> Option<ExecutionCondition> {
    let index = |step: &TermStep, other: &TermStep| match (step, other) {
        (TermStep::Element(index), _) => Some(index.clone()),
        (TermStep::Part(StorageProjection::ElementFromStart(position)), TermStep::Element(other)) => Some(
            ExecutionCondition::integer_literal(types.type_of(other)?, position.raw().into()),
        ),
        _ => None,
    };

    Some(ExecutionCondition::operation(
        BoundOperator::Equal,
        vec![index(left, right)?, index(right, left)?],
    ))
}
