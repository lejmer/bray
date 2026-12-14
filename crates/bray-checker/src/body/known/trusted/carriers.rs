use std::rc::Rc;

use bray_bound_tree::StorageProjection;
use bray_ir::MirBlockId;

use super::model::{Carrier, HeldValues, TrustedConditions};
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::liveness::LivenessAnalysis;
use crate::body::parts::{overlay, part_of};
use crate::body::terms::BodyTerms;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl Carrier {
    /// Returns the part of a value that the carrier is, when the value has the carrier whole and what the condition
    /// speaks of hasn't changed.
    pub(super) fn part_in(&self, holder: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
        let path = part_within(holder, &self.value)?;
        let held = follow(holder, &path);

        let is_whole = overlay(&held).0 == overlay(&self.value).0
            && !overlay(&held).1.iter().any(|(_, part)| part.contains_unknown());

        (is_whole && self.parts.iter().all(|part| follow(&held, part) == follow(&self.value, part))).then_some(path)
    }

    /// Whether one of the values that the body has is the carrier or contains it.
    pub(super) fn is_held(&self, held: &[ExecutionCondition]) -> bool {
        held.iter().any(|holder| self.part_in(holder).is_some())
    }

    /// Returns the carrier under the name that it has at another point of the body.
    pub(super) fn named(&self, name: &ExecutionCondition) -> Self {
        Self { value: name.clone(), parts: self.parts.clone() }
    }

    /// Adds the value that a part belongs to.
    fn add(value: ExecutionCondition, part: Vec<StorageProjection>, into: &mut Vec<Self>) {
        match into.iter_mut().find(|carrier| carrier.value == value) {
            Some(carrier) if carrier.parts.contains(&part) => {}
            Some(carrier) => carrier.parts.push(part),
            None => into.push(Self { value, parts: vec![part] }),
        }
    }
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
}

/// Returns the part of a value that a path leads to.
pub(super) fn follow(value: &ExecutionCondition, path: &[StorageProjection]) -> ExecutionCondition {
    path.iter().fold(value.clone(), |value, part| part_of(&value, *part))
}

impl TrustedConditions<'_, '_> {
    /// Adds the innermost value with one owner around each value that an argument of a trusted predicate is made of.
    pub(super) fn add_carriers(&self, argument: &ExecutionCondition, into: &mut Vec<Carrier>) {
        let mut value = argument;
        let mut path = Vec::new();

        loop {
            match value.kind() {
                // What a reference says about itself, such as the length of a slice, is a number that nobody owns.
                ExecutionConditionKind::Unknown | ExecutionConditionKind::Descriptor(..) => return,
                ExecutionConditionKind::BodyValue(..)
                | ExecutionConditionKind::Constructed(..)
                | ExecutionConditionKind::Tagged(..) => {
                    if self.is_copyable(value) {
                        return;
                    }

                    break;
                }
                ExecutionConditionKind::Projection(part, whole) => {
                    if !self.is_copyable(value) {
                        break;
                    }

                    path.push(*part);
                    value = whole;
                }
                _ => {
                    value.children().for_each(|child| self.add_carriers(child, into));

                    return;
                }
            }
        }

        path.reverse();

        Carrier::add(value.clone(), path, into);
    }

    /// Whether a value can have a copy. The term of a reference stands for what the reference reaches.
    fn is_copyable(&self, value: &ExecutionCondition) -> bool {
        let mut whole = value;

        while let ExecutionConditionKind::Constructed(base, _) | ExecutionConditionKind::Tagged(_, base) = whole.kind()
        {
            whole = base;
        }

        self.premises.groups.types().type_of(whole).is_some_and(|ty| {
            let ty = self.premises.constants.unborrowed_type(ty);

            self.premises.trusted.copyable.contains(&ty)
        })
    }

    /// Finds the values that the body has at each of its points and that can be carriers.
    pub(super) fn find_held(&mut self, owners: &BodyTerms<'_>) {
        if self.evidence.iter().all(|evidence| evidence.carriers.is_empty()) {
            return;
        }

        let ends_silently = |_| false;
        let liveness = LivenessAnalysis::new(self.premises.unit, owners.loans(), &ends_silently);
        let live = solve_backward(self.premises.unit, self.premises.facts, &liveness);
        let mut held = HeldValues::default();

        for block in self.premises.facts.order() {
            let mut live_before = Vec::new();

            live.replay(&liveness, self.premises.unit, self.premises.facts, *block, |_, live| {
                live_before.push(live.clone());
            });

            let mut previous = None;
            let mut last = Rc::<[ExecutionCondition]>::default();

            owners.visit_block(*block, |location, terms| {
                let live = live_before.pop().expect("both directions visit the same locations");
                let mut values = Vec::new();

                terms.visit_held(|value, ty, term| {
                    let ty = self.premises.constants.unborrowed_type(ty);

                    if !term.is_unknown()
                        && value.is_none_or(|value| live.is_value_live(value))
                        && !self.premises.trusted.copyable.contains(&ty)
                    {
                        values.push(term.clone());
                    }
                });

                // Most operations leave every owner as it is.
                if *last != *values {
                    last = values.into();
                }

                match previous {
                    Some(previous) => held.after.insert(previous, Rc::clone(&last)),
                    None => held.at_start.insert(*block, Rc::clone(&last)),
                };

                if let BodyLocation::Operation(operation) = location {
                    previous = Some(operation);
                }
            });
        }

        self.held = held;
    }

    /// Returns what a carrier is called after the edges from a block to another one, when the second block still has it.
    pub(super) fn carried_over(
        &self,
        carrier: &Carrier,
        from: MirBlockId,
        to: MirBlockId,
    ) -> Option<ExecutionCondition> {
        let held = self.held.at_start.get(&to)?;

        // A name that the second block gives belongs to a value from before the edge.
        if !self.is_named_at_start(&carrier.value, to) && carrier.is_held(held) {
            return Some(carrier.value.clone());
        }

        let mut edges = self
            .edges
            .get(&to)?
            .iter()
            .filter(|(block, _)| *block == from)
            .map(|(_, values)| values);

        let names = |values: &[(ExecutionCondition, ExecutionCondition)]| {
            values
                .iter()
                .filter(|(name, _)| matches!(name.kind(), ExecutionConditionKind::BodyOwner(..)))
                .filter_map(|(name, value)| {
                    let path = carrier.part_in(&value.without_owners())?;

                    Some(follow(&name.without_owners(), &path))
                })
                .collect::<Vec<_>>()
        };

        let first = names(edges.next()?);
        let others = edges.map(|values| names(values)).collect::<Vec<_>>();

        first.into_iter().find(|name| others.iter().all(|names| names.contains(name)))
    }
}
