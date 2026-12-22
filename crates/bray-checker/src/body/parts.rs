use std::sync::Arc;

use bray_bound_tree::{PatternProjection, StorageProjection};
use bray_ir::{MirFieldReference, MirProjectionKind};
use bray_symbols::{SemanticValueStore, SymbolOrdinal, TypeData, TypeId};

use super::paths::PathStep;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Splits a term into the value it starts from and the parts written since.
pub(super) fn overlay(term: &ExecutionCondition) -> (&ExecutionCondition, &[(StorageProjection, ExecutionCondition)]) {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, parts) => (base, parts),
        _ => (term, &[]),
    }
}

/// Returns the value that a term starts from, before the body replaced parts of it or of the values that it lies in. A
/// part that the body replaced whole starts from what replaced it.
pub(super) fn original(term: &ExecutionCondition) -> ExecutionCondition {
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
pub(super) const ELEMENTS: StorageProjection = StorageProjection::AnyElement;

/// Returns the term of a slice once its elements are those of another slice.
pub(super) fn with_elements(slice: &ExecutionCondition, elements: ExecutionCondition) -> ExecutionCondition {
    ExecutionCondition::constructed(overlay(slice).0.clone(), Arc::new([(ELEMENTS, elements)]))
}

/// Returns what a part of a term's value is.
pub(super) fn part_of(term: &ExecutionCondition, part: StorageProjection) -> ExecutionCondition {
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
pub(super) fn part_within(holder: &ExecutionCondition, value: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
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
pub(super) fn follow(value: &ExecutionCondition, path: &[StorageProjection]) -> ExecutionCondition {
    path.iter().fold(value.clone(), |value, part| part_of(&value, *part))
}

/// A step from a value to a part of it.
#[derive(Clone, Debug)]
pub(super) enum TermStep {
    Part(StorageProjection),
    /// The element of a sequence at an index.
    Element(ExecutionCondition),
}

impl TermStep {
    /// Returns what the step leads to in a term.
    pub(super) fn of(&self, term: &ExecutionCondition) -> ExecutionCondition {
        match self {
            Self::Part(part) => part_of(term, *part),
            Self::Element(index) => term.clone().element(index.clone()),
        }
    }
}

/// Returns a term with the part that `parts` leads to replaced.
pub(super) fn with_part(
    term: &ExecutionCondition,
    parts: &[StorageProjection],
    replacement: ExecutionCondition,
) -> ExecutionCondition {
    let steps = parts.iter().copied().map(TermStep::Part).collect::<Vec<_>>();

    with_step(term, &steps, replacement)
}

/// Returns a term with what `steps` lead to replaced. A write to one element of a term that names its elements by another
/// slice changes that slice, so an element at any index can be the new one.
pub(super) fn with_step(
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
pub(super) struct ElementChoice {
    /// The step from the sequence to the element with the part.
    pub(super) element: TermStep,
    /// The step to each changed element, with what the part is when it lies in that element.
    pub(super) changed: Vec<(TermStep, ExecutionCondition)>,
    /// What the part is when it lies in none of them.
    pub(super) other: ExecutionCondition,
}

impl ElementChoice {
    /// Returns what a term can be, or `None` when the term is no part of a changed sequence.
    pub(super) fn of(term: &ExecutionCondition) -> Option<Self> {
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
}

/// Returns how a term names the part a step selects, or `None` when terms can't name it.
pub(super) fn step_component(step: &PathStep) -> Option<StorageProjection> {
    match step {
        PathStep::Part(projection) => component(projection),
        PathStep::Elements => None,
    }
}

/// Returns how a term names the part that a step of a pattern selects in a subject of type `subject`, or `None` when
/// terms can't name it. An element counted from the end is named by its position from the start, which an array of
/// known length gives.
pub(super) fn pattern_component(
    projection: PatternProjection,
    subject: TypeId,
    values: &SemanticValueStore,
) -> Option<StorageProjection> {
    let PatternProjection::ElementFromEnd(ordinal) = projection else {
        return Some(projection.into());
    };

    let TypeData::Array { length, .. } = values.type_data(subject) else {
        return None;
    };

    let length = values.constant_term_integer(*length)?.to_u64()?;
    let position = length.checked_sub(u64::from(ordinal.raw()) + 1)?;

    Some(StorageProjection::ElementFromStart(SymbolOrdinal::new(
        u32::try_from(position).ok()?,
    )))
}

/// Returns the part that has the type of what a projection selects, or `None` when terms can't name what it selects.
pub(super) fn typed_component(projection: &MirProjectionKind) -> Option<StorageProjection> {
    match projection {
        MirProjectionKind::Index(_) => Some(ELEMENTS),
        projection => component(projection),
    }
}

/// Returns how a term names the part a projection selects, or `None` when terms can't name it, or when the part depends
/// on a value.
pub(super) fn component(projection: &MirProjectionKind) -> Option<StorageProjection> {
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
