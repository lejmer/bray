use std::rc::Rc;

use bray_bound_tree::StorageProjection;
use bray_ir::MirBlockId;
use bray_symbols::{PredicateDomain, TypeData};

use super::model::{Carrier, HeldValue, HeldValues, TrustedConditions};
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::dense::DenseIndex;
use crate::body::liveness::LivenessAnalysis;
use crate::body::parts::{overlay, part_of};
use crate::body::terms::{BodyTerms, Holder};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl Carrier {
    /// Returns the part of a value that the carrier is, when the value has the carrier whole and what the condition
    /// speaks of hasn't changed.
    pub(super) fn part_in(&self, holder: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
        let path = self.unchanged_in(holder)?;
        let held = follow(holder, &path);

        let is_whole = overlay(&held).0 == overlay(&self.value).0
            && !overlay(&held).1.iter().any(|(_, part)| part.contains_unknown());

        is_whole.then_some(path)
    }

    /// Returns the part of a value that the carrier is, when what the condition speaks of hasn't changed, whatever the
    /// other parts of the value hold.
    pub(super) fn unchanged_in(&self, holder: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
        let path = part_within(holder, &self.value)?;
        let held = follow(holder, &path);

        self.parts
            .iter()
            .all(|part| follow(&held, part) == follow(&self.value, part))
            .then_some(path)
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

    /// Whether one of these values is a carrier or contains it.
    pub(super) fn holds(&self, held: &[HeldValue], carrier: &Carrier) -> bool {
        held.iter().any(|held| {
            carrier
                .part_in(&held.value)
                .is_some_and(|path| held.is_whole || self.is_behind_reference(&held.value, &path))
        })
    }

    /// Whether every trusted part of a condition is one of the language's own predicates.
    pub(super) fn speaks_only_of_built_ins(&self, condition: &ExecutionCondition) -> bool {
        match condition.kind() {
            ExecutionConditionKind::Trusted(claimed) => match claimed.kind() {
                ExecutionConditionKind::Predicate(predicate, ..) => {
                    self.premises.groups.types().is_built_in(*predicate)
                }
                _ => false,
            },
            _ => condition.children().all(|child| self.speaks_only_of_built_ins(child)),
        }
    }

    /// Whether every trusted part of a condition is one of the language's own predicates about raw memory.
    pub(super) fn speaks_of_memory(&self, condition: &ExecutionCondition) -> bool {
        match condition.kind() {
            ExecutionConditionKind::Trusted(claimed) => match claimed.kind() {
                ExecutionConditionKind::Predicate(predicate, ..) => {
                    self.premises.groups.types().memory_predicate(*predicate).is_some()
                }
                _ => false,
            },
            _ => condition.children().all(|child| self.speaks_of_memory(child)),
        }
    }

    /// Returns the values that the body has at a point.
    pub(super) fn held_at(&self, location: BodyLocation) -> &[HeldValue] {
        let block = self.premises.facts.block(location);
        let operations = self.premises.block(block).operations();

        let previous = match location {
            BodyLocation::Operation(operation) => {
                let position = operations.iter().position(|id| *id == operation);

                position
                    .and_then(|position| position.checked_sub(1))
                    .map(|position| operations[position])
            }
            BodyLocation::Terminator(_) => operations.last().copied(),
        };

        let held = match previous {
            Some(operation) => self.held.after.get(&operation),
            None => self.held.at_start.get(&block),
        };

        held.map_or(&[], |held| held)
    }

    fn is_behind_reference(&self, value: &ExecutionCondition, path: &[StorageProjection]) -> bool {
        let is_reference = |value: &ExecutionCondition| {
            let ty = self.premises.groups.types().type_of(value);

            ty.is_some_and(|ty| matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. }))
        };

        (0..=path.len()).any(|length| is_reference(&follow(value, &path[..length])))
    }

    /// Finds the values that the body has at each of its points and that can be carriers.
    pub(super) fn find_held(&mut self, owners: &BodyTerms<'_>) {
        // What a type requires of a value holds only while the body has the value.
        if self.evidence.iter().all(|evidence| evidence.carriers.is_empty())
            && !self.premises.requires_of_values(PredicateDomain::Trusted)
        {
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

            let mut gone = Vec::new();

            owners.visit_gone_inputs(*block, |inputs| gone.push(inputs));

            let mut gone = gone.into_iter();
            let mut previous = None;
            let mut last = Rc::<[HeldValue]>::default();

            owners.visit_block(*block, |location, terms| {
                let live = live_before.pop().expect("both directions visit the same locations");
                let gone = gone.next().expect("every visit goes through the same locations");
                let mut values = Vec::new();

                terms.visit_held(|holder, ty, term| {
                    let ty = self.premises.constants.unborrowed_type(ty);

                    let is_whole = match holder {
                        Holder::Value(value) if !live.is_value_live(value) => return,
                        Holder::Value(_) | Holder::Storage => true,
                        Holder::Input(path) => !gone.contains(&path),
                    };

                    if !term.is_unknown() && !self.premises.trusted.copyable.contains(&ty) {
                        values.push(HeldValue { value: term.clone(), is_whole });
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
        self.release_consumed();
    }

    /// Frees what a call promises about a copyable part of a value that it consumed, such as a number, from that value.
    /// The promise speaks of the time after the call.
    fn release_consumed(&mut self) {
        let mut evidence = std::mem::take(&mut self.evidence);

        for (location, step) in &self.steps {
            let BodyLocation::Operation(operation) = location else {
                continue;
            };

            for id in &step.completed {
                evidence[id.index()].carriers.retain(|carrier| {
                    carrier.parts.iter().any(Vec::is_empty)
                        || self.held.after.get(operation).is_none_or(|held| self.holds(held, carrier))
                });
            }
        }

        self.evidence = evidence;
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
        if !self.is_named_at_start(&carrier.value, to) && self.holds(held, carrier) {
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
